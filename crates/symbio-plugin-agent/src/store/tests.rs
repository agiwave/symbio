//! 智能体存储测试 —— 顶层平级 + 子智能体嵌套路由 + 会话 CRUD / 迁移 / 事实源。
//!
//! 落盘是唯一驻留，因此不再有「不落盘型逐条同构」这一类断言。

use super::*;
use serde_json::json;
use tempfile::TempDir;

fn agent_with(id: &str, parent: Option<&str>) -> Agent {
    let mut s = Agent::new(id);
    if let Some(p) = parent {
        s.metadata["parent_agent_adr"] = json!(crate::identity::agent_adr(p));
    }
    s.updated_at = 1000;
    s
}

async fn save(store: &AgentStore, s: &Agent) {
    store.save_agent(s).await.unwrap();
}

#[tokio::test]
async fn top_level_agents_stay_flat() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    save(&store, &agent_with("sess_aaa", None)).await;

    assert!(tmp.path().join("sess_aaa").join("agent.json").exists());
    let listed = store.list_agents_window(None, None).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "sess_aaa");
}

/// `load_agent_checked` 是存在性判据：命中给 `Some`、未命中给 `None`（而不是空
/// 会话），且**按 id 直取**——嵌套子智能体同样命中，无需先列全量清单再 `find`
#[tokio::test]
async fn load_agent_checked_distinguishes_missing_from_empty() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    save(&store, &agent_with("sess_parent", None)).await;
    save(&store, &agent_with("sess_child", Some("sess_parent"))).await;

    // 命中：顶层与嵌套子智能体都凭自身 id 直取
    for id in ["sess_parent", "sess_child"] {
        let got = store.load_agent_checked(id).await.unwrap();
        assert_eq!(got.map(|s| s.id), Some(id.to_string()), "{id} 应命中");
    }

    // 未命中：`None`——这正是 `load_agent`（返回空会话）无法给出的区分
    assert!(store
        .load_agent_checked("sess_none")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        store.load_agent("sess_none").await.unwrap().id,
        "sess_none",
        "同一份存储上 load_agent 仍按「未命中 = 空会话」回答"
    );
}

#[tokio::test]
async fn sub_agent_routes_into_parent_dir() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    save(&store, &agent_with("sess_parent", None)).await;
    save(&store, &agent_with("sess_child", Some("sess_parent"))).await;

    // 嵌套目录布局：<parent>/agents/<child>/agent.json
    assert!(tmp
        .path()
        .join("sess_parent")
        .join("agents")
        .join("sess_child")
        .join("agent.json")
        .exists());

    // 子智能体不出现在顶层清单
    let listed = store.list_agents_window(None, None).await.unwrap();
    assert_eq!(listed.len(), 1);

    // 子智能体清单：仅父目录内的嵌套会话
    let subs = store.list_sub_agents("sess_parent").await.unwrap();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].id, "sess_child");
    assert!(store
        .list_sub_agents("sess_noparent")
        .await
        .unwrap()
        .is_empty());

    // 子智能体可凭自身 id 寻址（load / agent_dir / 删除）
    let loaded = store.load_agent("sess_child").await.unwrap();
    assert_eq!(loaded.id, "sess_child");
    assert_eq!(
        store.agent_dir("sess_child").unwrap(),
        tmp.path()
            .join("sess_parent")
            .join("agents")
            .join("sess_child")
    );
    store.delete_agent("sess_child").await.unwrap();
    assert!(store
        .list_sub_agents("sess_parent")
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn invalid_parent_adr_is_rejected_instead_of_becoming_top_level() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    let mut child = agent_with("orphan", None);
    child.metadata["parent_agent_adr"] = json!("not-an-agent-address");

    let error = store.save_agent(&child).await.unwrap_err();
    assert!(error.to_string().contains("无法识别父会话地址"));
    assert!(!tmp.path().join("orphan").exists());
}

#[tokio::test]
async fn nested_descendants_follow_the_actual_parent_and_cascade_on_delete() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    save(&store, &agent_with("root", None)).await;
    save(&store, &agent_with("child", Some("root"))).await;
    let broken = tmp.path().join("root/agents/child/agents/broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("agent.json"), b"{broken").unwrap();
    save(&store, &agent_with("grandchild", Some("child"))).await;

    let child_dir = tmp.path().join("root/agents/child");
    assert_eq!(
        store.agent_dir("grandchild").unwrap(),
        child_dir.join("agents/grandchild")
    );
    assert_eq!(
        store.list_sub_agents("child").await.unwrap()[0].id,
        "grandchild"
    );
    assert!(store
        .load_agent_checked("grandchild")
        .await
        .unwrap()
        .is_some());

    store.delete_agent("child").await.unwrap();
    assert!(store
        .load_agent_checked("grandchild")
        .await
        .unwrap()
        .is_none());
}

/// 召回只扫**平级**会话：
/// 嵌套子智能体（`<根>/<父>/agents/<子>/`）的事实源**不进**顶层召回快照。
/// 这是召回读方（`recall_snapshots`）的范围裁决，不是漏扫——改范围先改裁决。
#[test]
fn recall_snapshots_scans_one_level_deliberately() {
    use symbio_platform::kernel::event::{Entity, Event, Verb};
    use symbio_platform::kernel::store::Store as _;

    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    let seed = |dir: &std::path::Path, id: &str, text: &str| {
        std::fs::create_dir_all(dir).unwrap();
        let wal = EventWalStore::open(dir.join(paths::V2_WAL_FILE)).unwrap();
        wal.append(
            Event::pending(
                id,
                symbio_plugin_api::events::EVENT_MEMORY_ENCODED,
                Entity::Memory,
                Verb::Opened,
                "user",
            )
            .with_ts(1000)
            // 记忆事件是 I2 的声明类事件：没有上游就没有可撤销的溯源（写侧闸门）。
            .with_produced_by(0)
            .with_payload(json!({
                "content": text,
                "tag": "经验",
                "generation": 0u32,
                "vis_scope": "shared",
            })),
        )
        .unwrap();
    };
    seed(&tmp.path().join("s-a"), "a1", "A 自己的记忆");
    seed(&tmp.path().join("s-b"), "b1", "B 的共享经验");
    seed(
        &tmp.path().join("s-p").join("agents").join("s-c"),
        "c1",
        "子会话在委派里记下的",
    );

    let snaps = store.recall_snapshots("s-a");
    assert_eq!(snaps.len(), 2, "平级两份事实源（A / B）");
    let contents: Vec<&str> = snaps
        .iter()
        .flat_map(|s| s.events.iter())
        .filter_map(|e| e.payload.get("content").and_then(|v| v.as_str()))
        .collect();
    assert!(
        contents.contains(&"B 的共享经验"),
        "平级会话照常进扫描（实际: {contents:?}）"
    );
    assert!(
        !contents.contains(&"子会话在委派里记下的"),
        "嵌套子会话不进顶层召回（刻意范围；实际: {contents:?}）"
    );
    assert!(snaps.iter().any(|s| s.own), "调用方自己那份 own=true");
}

#[tokio::test]
async fn deleting_parent_cascades_sub_agents() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    save(&store, &agent_with("sess_parent", None)).await;
    save(&store, &agent_with("sess_child1", Some("sess_parent"))).await;
    save(&store, &agent_with("sess_child2", Some("sess_parent"))).await;

    store.delete_agent("sess_parent").await.unwrap();
    assert!(store
        .list_agents_window(None, None)
        .await
        .unwrap()
        .is_empty());
    assert!(store
        .list_sub_agents("sess_parent")
        .await
        .unwrap()
        .is_empty());
}

/// 截断自愈：并发写交错留下的「短 JSON + 旧内容残留」必须还能读出首个完整会话
///
/// 这是**用户历史**的容错路径。
#[tokio::test]
async fn truncated_agent_json_self_heals() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    save(&store, &agent_with("sess_heal", None)).await;

    let path = file_for(tmp.path(), "sess_heal");
    let good = std::fs::read_to_string(&path).unwrap();
    // 造一份「完整 JSON 之后又粘了半个对象」的坏文件（trailing characters 形态）
    std::fs::write(&path, format!("{good}{{\"id\":\"residue\"")).unwrap();

    let healed = store.load_agent("sess_heal").await.unwrap();
    assert_eq!(healed.id, "sess_heal", "首个完整对象应被读出");

    // 彻底坏掉（首个对象都不完整）时才是解析失败，不能静默当成空会话
    std::fs::write(&path, "{\"id\":\"sess_heal\",\"messages\":[{").unwrap();
    assert!(matches!(
        store.load_agent("sess_heal").await.unwrap_err(),
        PluginError::ParseError(_)
    ));
}

/// 原子写的收尾：成功路径上不得留下 `.tmp`（否则残留会随每次保存累积）
#[tokio::test]
async fn save_leaves_no_temp_file_behind() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    save(&store, &agent_with("sess_atomic", None)).await;
    save(&store, &agent_with("sess_atomic", None)).await;

    let dir = dir_for(tmp.path(), "sess_atomic");
    assert!(dir.join(AGENT_FILE).is_file());
    let leftovers: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "rename 后临时文件不该存在");
}

// ==================== 元数据 / 消息分文件（清单性能） ====================
//
// 这一组断言钉住的是「列一次清单的成本与会话聊了多久无关」：清单只读
// `agent.json`，`messages.json` 只有真的要取转写时才读。

/// 造一条用户文本消息（标题 / 摘要推导的输入）
fn text_msg(role_is_user: bool, text: &str) -> ChatNode {
    use symbio_platform::kernel::chat::chat_node::MessageContent;
    use symbio_platform::kernel::chat::principal::Principal;
    ChatNode {
        id: format!("m{}", text.len()),
        principal: Some(Principal::from_adr(if role_is_user {
            symbio_plugin_api::PRINCIPAL_USER
        } else {
            symbio_plugin_api::PRINCIPAL_MAIN
        })),
        content: Some(MessageContent::Text(text.into())),
        ..Default::default()
    }
}

/// 用户格事件（载荷带节点 id；与 `rebuild.test.rs::user_event` 同形——那边是投影
/// 判据、这边是存储判据，两处构造一致才能判到同一件事）
fn user_event(
    eid: &str,
    node_id: &str,
    text: &str,
    _turn: u64,
) -> symbio_platform::kernel::event::Event {
    use symbio_platform::kernel::event::{Entity, Event, Verb};
    use symbio_plugin_api::events::EVENT_USER_MESSAGE;
    Event::pending(eid, EVENT_USER_MESSAGE, Entity::Scope, Verb::Opened, "user")
        .with_ts(1_000)
        .with_payload(serde_json::json!({ "text": text, "tier": "full", "id": node_id }))
}

fn agent_with_messages(id: &str, updated_at: i64) -> Agent {
    let mut s = Agent::new(id);
    s.messages = vec![
        text_msg(true, "帮我看看这个仓库的结构"),
        text_msg(false, "好的，我先看一下目录。"),
    ];
    s.updated_at = updated_at;
    s
}

/// 保存只写元数据：消息正文不归 store 写（——`v2-events.wal` 是唯一
/// 事实源，正文由事实路径入格；`messages.json` 停写，v1 遗留文件不再有写方）
#[tokio::test]
async fn save_writes_metadata_only() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    save(&store, &agent_with_messages("sess_split", 1000)).await;

    let dir = dir_for(tmp.path(), "sess_split");
    assert!(dir.join(AGENT_FILE).is_file());
    assert!(
        !dir.join(MESSAGES_FILE_NAME).exists(),
        "save 不得再写 messages.json——正文的事实都在 WAL 里"
    );

    let meta_text = std::fs::read_to_string(dir.join(AGENT_FILE)).unwrap();
    assert!(
        !meta_text.contains("\"messages\""),
        "元数据里不该内联消息：{meta_text}"
    );

    // 没有事实（WAL 不在）⇒ 读回空消息：store 层不再持久化正文，这是新契约
    let loaded = store.load_agent("sess_split").await.unwrap();
    assert!(loaded.messages.is_empty());
}

///  真源判据：有 WAL 时 `messages.json` **缺失 / 写坏**都不影响读出完整
/// 历史——读侧不依赖缓存文件，且**不读**那份坏缓存（坏缓存必须被无视，而不是
/// 「恰好没坏所以没暴露」）。这是 t43 存储手术判断的 Rust 归属。
#[tokio::test]
async fn wal_is_the_source_messages_json_is_ignored() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());

    // 事实入格走生产同一条 append 路（事件 → `<会话目录>/v2-events.wal`）
    let dir = dir_for(tmp.path(), "sess_truth");
    std::fs::create_dir_all(&dir).unwrap();
    {
        let wal = crate::store::EventWalStore::open(dir.join(crate::paths::V2_WAL_FILE)).unwrap();
        use symbio_platform::kernel::store::Store as _;
        wal.append(user_event("e1", "n1", "第一问", 1)).unwrap();
        wal.append(user_event("e2", "n2", "第二问", 2)).unwrap();
    }
    save(&store, &agent_with("sess_truth", None)).await;
    assert!(
        !dir.join(MESSAGES_FILE_NAME).exists(),
        "save 不得写缓存文件"
    );

    // ① 缓存缺席 ⇒ 历史从 WAL 完整重建
    let loaded = store.load_agent("sess_truth").await.unwrap();
    assert_eq!(loaded.messages.len(), 2, "WAL 重建应给出两条消息");
    assert_eq!(loaded.messages[0].id, "n1");
    assert_eq!(loaded.messages[1].id, "n2");

    // ② 缓存写坏 ⇒ 仍读 WAL（真源优先的甄别判据：坏缓存被无视）
    std::fs::write(
        dir.join(MESSAGES_FILE_NAME),
        r#"{"messages":[{"id":"evil","role":"user","content":"毒"}]}"#,
    )
    .unwrap();
    let loaded = store.load_agent("sess_truth").await.unwrap();
    assert_eq!(loaded.messages.len(), 2, "坏缓存不得改变历史");
    assert!(
        loaded.messages.iter().all(|m| m.id != "evil"),
        "坏缓存的内容不得被读进来"
    );
}

///  回落判据：WAL 不在时回落 `messages.json`——v1 遗留会话的事实从未
/// 入格，那个文件是它们历史的唯一记录，回落读法必须还在
#[tokio::test]
async fn legacy_messages_json_reads_back_when_no_wal() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());

    let dir = dir_for(tmp.path(), "sess_v1");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(AGENT_FILE),
        r#"{"id":"sess_v1","created_at":1,"updated_at":2,"metadata":{}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join(MESSAGES_FILE_NAME),
        r#"{"messages":[{"id":"m1","role":"user","content":"遗留的话"},{"id":"m2","role":"assistant","content":"收到"}]}"#,
    )
    .unwrap();

    let loaded = store.load_agent("sess_v1").await.unwrap();
    assert_eq!(loaded.messages.len(), 2, "v1 遗留会话的历史必须仍读得回来");
}

/// 清单只读元数据：**消息文件坏了也不影响列清单**（这是拆分的核心收益）
#[tokio::test]
async fn list_agents_does_not_touch_messages() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    save(&store, &agent_with_messages("sess_ok", 1000)).await;

    // 把消息文件写成垃圾：清单仍然列得出来
    std::fs::write(
        dir_for(tmp.path(), "sess_ok").join(MESSAGES_FILE_NAME),
        "{ not json",
    )
    .unwrap();

    let listed = store.list_agents_window(None, None).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "sess_ok");
    // 投影还在（保存时算好的），因此清单不受影响
    assert_eq!(listed[0].message_count, 2);
}

/// 保存时算好投影：标题 / 条数 / 摘要 / 标签都不必读消息就能拿到
#[tokio::test]
async fn save_persists_the_list_projection() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    let mut s = agent_with_messages("sess_proj", 1000);
    s.metadata["workdir"] = json!("/tmp/proj/demo");
    save(&store, &s).await;

    let listed = store.list_agents_window(None, None).await.unwrap();
    assert_eq!(listed.len(), 1);
    let p = &listed[0];
    // 标题 = 智能体式名字（绑定名 + 会话短码），消息内容由摘要承担
    assert_eq!(p.title, "智能体 · sess_p");
    assert_eq!(p.message_count, 2);
    assert_eq!(p.summary.as_deref(), Some("好的，我先看一下目录。"));
    assert_eq!(p.meta_tags, vec!["demo".to_string(), "2 条".to_string()]);
    assert!(
        p.has_first_exchange,
        "相邻的 rootless user → assistant 文本构成一轮完整对话"
    );
}

#[tokio::test]
async fn missing_first_exchange_projection_is_rebuilt_from_wal() {
    use symbio_platform::kernel::event::{Entity, Event, Verb};
    use symbio_platform::kernel::store::Store as _;
    use symbio_plugin_api::events::EVENT_CHAT_ASSISTANT_FINAL;

    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    let dir = dir_for(tmp.path(), "sess_wal");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(AGENT_FILE),
        r#"{"id":"sess_wal","title":"真实对话","created_at":1,"updated_at":2,"metadata":{},"message_count":2,"summary":"旧摘要","meta_tags":[],"context":null}"#,
    )
    .unwrap();
    {
        let wal = EventWalStore::open(dir.join(crate::paths::V2_WAL_FILE)).unwrap();
        wal.append(user_event("e1", "u1", "你好", 1)).unwrap();
        wal.append(
            Event::pending(
                "e2",
                EVENT_CHAT_ASSISTANT_FINAL,
                Entity::Scope,
                Verb::Closed,
                symbio_plugin_api::PRINCIPAL_MAIN,
            )
            .with_ts(2_000)
            .with_produced_by(1)
            .with_payload(json!({
                "text": "你好，我在。",
                "root_id": "u1",
                "text_id": "u1-text",
                "status": "completed",
            })),
        )
        .unwrap();
    }

    let listed = store.list_agents_window(None, None).await.unwrap();
    assert!(
        listed[0].has_first_exchange,
        "缺字段必须回放 WAL，不能当成 false"
    );

    store.migrate_split_messages().await.unwrap();
    let persisted: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join(AGENT_FILE)).unwrap()).unwrap();
    assert_eq!(persisted["has_first_exchange"], json!(true));
}

#[tokio::test]
async fn projection_only_migration_without_readable_messages_preserves_old_meta() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    let dir = dir_for(tmp.path(), "sess_unreadable");
    std::fs::create_dir_all(&dir).unwrap();
    // WAL 路径不可读；messages.json 已存在但内容损坏；agent.json 也没有内联消息。
    std::fs::create_dir_all(dir.join(crate::paths::V2_WAL_FILE)).unwrap();
    std::fs::write(dir.join(MESSAGES_FILE_NAME), "{ not json").unwrap();
    let original = r#"{"id":"sess_unreadable","title":"旧投影","created_at":1,"updated_at":2,"metadata":{"workdir":"/tmp/legacy","custom":"keep"},"message_count":2,"summary":"旧摘要","meta_tags":["legacy","2 条"],"context":{"request_tokens":64}}"#;
    std::fs::write(dir.join(AGENT_FILE), original).unwrap();

    store.migrate_split_messages().await.unwrap();

    // 旧投影字段逐项保留，只补一个地址格（就地迁移，幂等）。
    let migrated = format!(
        r#"{{"id":"sess_unreadable","title":"旧投影","created_at":1,"updated_at":2,"metadata":{{"custom":"keep","workdir":"/tmp/legacy"}},"message_count":2,"summary":"旧摘要","meta_tags":["legacy","2 条"],"context":{{"request_tokens":64}},"has_first_exchange":null,"agent_adr":"{}"}}"#,
        crate::identity::agent_adr("sess_unreadable")
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(AGENT_FILE)).unwrap(),
        migrated,
        "没有消息来源时必须保留旧投影，不能拿空消息重算"
    );
    let persisted: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join(AGENT_FILE)).unwrap()).unwrap();
    assert_eq!(
        persisted["metadata"],
        json!({ "workdir": "/tmp/legacy", "custom": "keep" })
    );
    assert_eq!(persisted["message_count"], json!(2));
    assert_eq!(persisted["summary"], json!("旧摘要"));
    assert_eq!(
        persisted["agent_adr"],
        json!(crate::identity::agent_adr("sess_unreadable"))
    );
}

/// **存量文件**（消息内联、没有投影字段）照样可读，且清单给的是友好名，
/// 不是 id —— 这条专门钉住「列表退化成一串短 guid」那次回归。
#[tokio::test]
async fn legacy_inline_agent_keeps_a_friendly_title() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());

    // 手写一个旧布局文件：消息内联，**没有** title / message_count / summary / meta_tags
    let dir = dir_for(tmp.path(), "sess_legacy");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(AGENT_FILE),
        r#"{"id":"sess_legacy","messages":[{"id":"m1","role":"user","content":"老会话的标题"},{"id":"m2","role":"assistant","content":"收到"}],"created_at":1,"updated_at":2,"metadata":{}}"#,
    )
    .unwrap();

    let listed = store.list_agents_window(None, None).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0].title, "智能体 · sess_l",
        "投影缺失时仍要就地补算；现在补出的是智能体式名字，不是一串裸 id"
    );
    assert_ne!(listed[0].title, listed[0].id);
    assert_eq!(listed[0].message_count, 2);
    assert!(
        listed[0].has_first_exchange,
        "rootless legacy user → assistant 文本应判为已完成首轮对话"
    );

    // 消息也读得回来（旧布局没有 messages.json）
    let loaded = store.load_agent("sess_legacy").await.unwrap();
    assert_eq!(loaded.messages.len(), 2);
}

/// 迁移：旧布局 → 两文件，并补写投影；**幂等**（第二次跑不再改动）
#[tokio::test]
async fn migrate_splits_legacy_and_is_idempotent() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());

    let dir = dir_for(tmp.path(), "sess_mig");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(AGENT_FILE),
        r#"{"id":"sess_mig","messages":[{"id":"m1","role":"user","content":"迁移前的话"}],"created_at":1,"updated_at":2,"metadata":{}}"#,
    )
    .unwrap();

    store.migrate_split_messages().await.unwrap();
    assert!(dir.join(MESSAGES_FILE_NAME).is_file(), "消息应被拆出去");

    // 迁移后清单仍有友好名（智能体式，不是裸 id），且元数据里不再内联消息
    let listed = store.list_agents_window(None, None).await.unwrap();
    assert_eq!(listed[0].title, "智能体 · sess_m");
    let meta_text = std::fs::read_to_string(dir.join(AGENT_FILE)).unwrap();
    assert!(!meta_text.contains("\"messages\""));

    // 幂等：再跑一次不报错、内容不变
    store.migrate_split_messages().await.unwrap();
    let again = store.list_agents_window(None, None).await.unwrap();
    assert_eq!(again[0].title, "智能体 · sess_m");
    assert_eq!(again[0].message_count, 1);
}

/// 有界清单：`limit` 条 + `before` 游标（按 `updated_at` 降序之后往前翻）
#[tokio::test]
async fn agent_list_pages_before_cursor() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    for (id, t) in [("a", 3000), ("b", 2000), ("c", 1000)] {
        save(&store, &agent_with(id, None)).await;
        // agent_with 固定 updated_at=1000，这里改成期望值以排出顺序
        let mut s = store.load_agent(id).await.unwrap();
        s.updated_at = t;
        save(&store, &s).await;
    }

    let ids = |v: &[AgentSummary]| -> Vec<String> { v.iter().map(|s| s.id.clone()).collect() };

    let page1 = store.list_agents_window(Some(2), None).await.unwrap();
    assert_eq!(ids(&page1), vec!["a", "b"]);

    let page2 = store.list_agents_window(Some(2), Some("b")).await.unwrap();
    assert_eq!(ids(&page2), vec!["c"]);

    // 不传参数 = 全量（与 `list_agents` 同义）
    assert_eq!(
        ids(&store.list_agents_window(None, None).await.unwrap()),
        vec!["a", "b", "c"]
    );

    // 游标是最后一页 ⇒ 空页，自然收敛
    assert!(store
        .list_agents_window(Some(2), Some("c"))
        .await
        .unwrap()
        .is_empty());
}

/// id 里的分隔符 / `..` 不得让会话目录逃出存储根
///
/// 防护走宿主层 `safe_segment`（`paths::safe_id`）：只替换 `/ \ :` 不够，
/// `.` 与 `..` 会原样成为目录名。
#[tokio::test]
async fn hostile_ids_cannot_escape_the_storage_root() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());

    for id in ["../../escape", "..", ".", "a/../../b"] {
        save(&store, &agent_with(id, None)).await;
        let dir = store.agent_dir(id).unwrap().canonicalize().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        assert!(
            dir.starts_with(&root),
            "id `{id}` 落到了根外：{}",
            dir.display()
        );
        assert_eq!(
            store.load_agent(id).await.unwrap().id,
            id,
            "归一化只影响段名，不影响 id 本身"
        );
    }

    // 根下只多出归一化后的目录，没有任何名为 `..` / `.` 的条目
    assert!(!tmp.path().join("..").join("escape").exists());
}

/// 原子写的 tmp 名必须**每次唯一**——固定名会让并发保存交错写同一个 tmp，
/// 于是 rename 出来的可能是别人写的内容（rename 只保证不写坏，不保证写对人）。
#[test]
fn atomic_tmp_paths_are_unique_per_call() {
    let target = std::path::PathBuf::from("somewhere").join("messages.json");
    let a = tmp_path_for(&target);
    let b = tmp_path_for(&target);
    assert_ne!(a, b, "两次调用必须给出不同 tmp 名");
    let name = a.file_name().unwrap().to_string_lossy().to_string();
    assert!(
        name.starts_with("messages.json."),
        "应保留目标名前缀：{name}"
    );
    assert!(name.ends_with(".tmp"), "{name}");
    assert_eq!(
        a.parent(),
        target.parent(),
        "tmp 必须落在同目录（同盘才能 rename）"
    );
}

/// 同一会话的并发保存不得互相覆盖（「整份 load → 改 → 整份重写」的丢更新）
///
/// 判据载体是**元数据计数**（消息已不归 save 持久化，见 ）：锁仍然必须
/// 包住整段「读 → 改 → 写」，否则 20 次自增会丢。
#[tokio::test]
async fn concurrent_saves_of_one_agent_serialize_via_lock() {
    let tmp = TempDir::new().unwrap();
    let store = std::sync::Arc::new(AgentStore::new(tmp.path().to_path_buf()));

    let mut tasks = Vec::new();
    for _ in 0..20 {
        let store = store.clone();
        tasks.push(tokio::spawn(async move {
            // 临界区必须包住整段「读 → 改 → 写」；只锁 save 防不住丢更新
            let _guard = store.lock_writes("sess_conc").await;
            let mut s = store.load_agent("sess_conc").await.unwrap();
            let n = s.metadata["counter"].as_u64().unwrap_or(0) + 1;
            s.metadata["counter"] = json!(n);
            store.save_agent(&s).await.unwrap();
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }

    let got = store.load_agent("sess_conc").await.unwrap();
    assert_eq!(
        got.metadata["counter"],
        json!(20),
        "每次自增都必须留下（无锁时会丢更新）"
    );
}

// ──：事实源唯一端口（facts / snapshot） ─────────────────────────────

/// 同一会话的 `facts()` 返回**同一个**实例：进程内只有一个 `head`、一把写锁。
///
/// 两次各自 `open` 不会报错——第二把拿不到令牌会静默降级成只读实例，于是
/// 「读到的切片是旧的、写永远 NotTheWriter」，且看起来一切正常。缓存必须命中。
#[tokio::test]
async fn facts_hands_out_one_shared_instance_per_agent() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    save(&store, &agent_with("sess_facts", None)).await;

    let first = store
        .facts("sess_facts")
        .unwrap()
        .expect("持久会话有事实源");
    let second = store.facts("sess_facts").unwrap().expect("缓存命中");
    assert!(
        Arc::ptr_eq(&first, &second),
        "同一会话必须共享同一个事实源实例"
    );

    assert!(
        store.facts("sess_absent").unwrap().is_none(),
        "没有会话目录 ⇒ Ok(None)（临时 / 不存在，不是失败）"
    );
}

/// 只读面**不要求会话主体**：载体（`agent.json`）读不到的会话照常读快照。
///
///  的「拒绝回落主体」是**落账**的纪律（`@principal` 解析），不是读面的闸：
/// 在那里拒绝会把 `agent/stats` / `agent/changes` 一起判死——而它们根本不落账。
/// 用户看到的后果是「每打开一个旧会话就报一次内部错误」，读数是永远出不来。
#[test]
fn a_agent_without_metadata_still_reads_its_events() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    let dir = dir_for(tmp.path(), "sess_legacy");
    std::fs::create_dir_all(&dir).expect("旧会话目录");
    std::fs::write(dir.join("agent.json"), "{}").expect("先造载体");
    std::fs::remove_file(dir.join("agent.json")).expect("删掉元数据载体，模拟旧 / 损坏会话");

    assert!(
        store
            .read_events_opt("sess_legacy")
            .expect("载体读不到不是读失败")
            .is_some(),
        "目录在 ⇒ 只读快照照常回答（读面不需要主体）"
    );
}

/// **开轮写口的补落**：另一个进程寄存的消息变更，在令牌回到本进程后的第一个
/// 写窗口落进事实源（`AgentStore::drain_parked` 的生产调用点是会话开面的
/// `plugin.rs::fact_source`）。
///
/// 判据三样：变更进了事实源（号在落格时分配）、寄存件落一条删一条、寄存区清空。
/// 盘上格式是跨进程契约，故测试按字面写那份 JSON，不借私有构造。
#[tokio::test]
async fn drain_parked_lands_parked_edits_through_the_opening_window() {
    use symbio_platform::kernel::event::Seq;
    use symbio_platform::kernel::store::Store as _;

    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    let dir = dir_for(tmp.path(), "sess_parked");
    save(&store, &agent_with("sess_parked", None)).await;
    // 补落要有可解的溯源锚：先种一条事实（种子句柄离开块时释放写者令牌）。
    {
        let wal = EventWalStore::open(dir.join(paths::V2_WAL_FILE)).unwrap();
        wal.append(user_event("e1", "n1", "第一问", 1)).unwrap();
    }
    let pending = dir.join(paths::TRANSCRIPTS_SUBDIR).join("pending");
    std::fs::create_dir_all(&pending).unwrap();
    let parked = pending.join("0000000000001-0000001-000001.json");
    std::fs::write(
        &parked,
        json!({
            "kind": "message.edited",
            "verb": "Asserted",
            "id_prefix": "m-edit",
            "target": "n1",
            "payload": { "message": { "id": "n1", "content": { "text": "改过的话" } } }
        })
        .to_string(),
    )
    .unwrap();

    store.drain_parked("sess_parked").expect("开轮补落失败");

    let events = EventWalStore::open_readonly(dir.join(paths::V2_WAL_FILE))
        .unwrap()
        .range(Seq::new(0));
    let edit = events
        .iter()
        .find(|e| e.kind == "message.edited")
        .expect("寄存的编辑应补落进事实源");
    assert_eq!(
        edit.payload
            .get("message")
            .and_then(|m| m.get("id"))
            .and_then(|v| v.as_str()),
        Some("n1"),
        "补落改的正是寄存那条消息"
    );
    assert!(edit.seq.is_some(), "补落走 append：号在落格时分配");
    assert!(!parked.exists(), "落一条删一条");
    assert!(
        !pending.exists() || std::fs::read_dir(&pending).unwrap().next().is_none(),
        "寄存区应清空"
    );
}

/// 控制面读数口（`agent/stats` / `changes` / 智能体清单运行态）只取事件快照，
/// 不许 `open` 写句柄：那会抢在会话 worker 前面持有写者令牌，让开轮的
/// `user.message` 当场收到 `NotTheWriter`。
#[test]
fn control_plane_snapshot_does_not_steal_the_writer_lock() {
    use symbio_platform::kernel::event::Seq;
    use symbio_platform::kernel::store::Store as _;

    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    let dir = dir_for(tmp.path(), "sess_reader");
    std::fs::create_dir_all(&dir).unwrap();
    let writer = EventWalStore::open(dir.join(paths::V2_WAL_FILE)).unwrap();
    assert!(writer.is_writer());

    let events = store
        .read_events_opt("sess_reader")
        .expect("只读快照失败")
        .expect("会话目录在，应回答 Some");
    assert!(events.is_empty());

    writer
        .append(user_event("e1", "n1", "第一问", 1))
        .expect("控制面读数不能抢走写者令牌");
    assert_eq!(writer.range(Seq::new(0)).len(), 1);
}

/// 目录在、事实源**打不开** ⇒ `Err`，不是 `Ok(None)`。
///
/// 的判据：把「没有事实源」（会话目录不存在，豁免）与「事实源打不开」（真失败）
/// 压成同一种 None，会让主读切 WAL 之后的编辑静默丢失。复现手法：用**目录**占住
/// 锁文件路径——`EventWalStore::open` 第一步就是打开它，跨平台都会失败。
#[tokio::test]
async fn an_unopenable_fact_source_is_an_error_not_none() {
    let tmp = TempDir::new().unwrap();
    let store = AgentStore::new(tmp.path().to_path_buf());
    save(&store, &agent_with("sess_broken", None)).await;
    std::fs::create_dir_all(
        tmp.path()
            .join("sess_broken")
            .join(format!("{}.lock", paths::V2_WAL_FILE)),
    )
    .expect("占住锁文件路径");

    match store.facts("sess_broken") {
        Err(why) => assert!(why.contains("打不开"), "失败要带得出原因：{why}"),
        Ok(_) => panic!("事实源打不开必须是 Err，而不是「没有事实源」"),
    }
}

/// 退化用例：**故意去掉某个格的唯一读者** ⇒ 装载期红。
///
/// 缺口形状与 `ring.test.rs` 的「去掉唯一读者 ⇒ `OrphanFact`」同一份：
/// `artifact.added` 没有任何行读它。判据不是「环后来会拒收协议事实」，而是
/// **事实源根本打不开**——不许带病降到共享词汇面，让进程看起来起来了。
#[test]
fn seal_gaps_are_a_load_error_not_a_degraded_store() {
    use symbio_platform::kernel::decl::ring::Gap;

    let tmp = TempDir::new().unwrap();
    let wal = tmp.path().join(paths::V2_WAL_FILE);
    let gaps = vec![Gap::OrphanFact {
        fact: "artifact.added",
    }];
    let err = super::facts::open_fact_store(&wal, Err(gaps))
        .err()
        .expect("装载期缺口必须拒绝打开事实源，不能降级到共享词汇面");
    assert!(
        err.contains("声明表装载失败") && err.contains("artifact.added"),
        "错误要带得出缺口名：{err}"
    );
    assert!(!wal.exists(), "拒绝发生在打开之前：不留半个事实源");
}
