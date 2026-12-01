//! `crates/symbio-platform/src/kernel/vdfs` 纯接口契约的单元测试 —— 拆自拆分前单文件模块末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::*;
use async_trait::async_trait;
use std::sync::Arc;

#[test]
fn access_flags_roundtrip() {
    let a = VdfsAccess {
        read: true,
        write: false,
        list: true,
        traverse: true,
    };
    assert_eq!(a.flags(), "rlt");
    assert_eq!(VdfsAccess::parse("rlt"), a);
    assert_eq!(VdfsAccess::parse("tlrx"), a);
    assert_eq!(VdfsAccess::NONE.flags(), "");
    assert!(VdfsAccess::NONE.is_none());
}

#[test]
fn access_serde_is_compact_string() {
    let n = VdfsNode::file("a.md", "A", VdfsAccess::READ_WRITE);
    let v = serde_json::to_value(&n).unwrap();
    assert_eq!(v["access"], serde_json::json!("rw"));
    let back: VdfsNode = serde_json::from_value(v).unwrap();
    assert_eq!(back.access, VdfsAccess::READ_WRITE);
}

#[test]
fn contains_and_constructors() {
    assert!(VdfsAccess::READ_WRITE.contains(VdfsAccess::READ));
    assert!(!VdfsAccess::READ.contains(VdfsAccess::READ_WRITE));
    assert_eq!(VdfsAccess::dir(false, true).flags(), "lt");
    assert_eq!(VdfsAccess::dir(true, true).flags(), "wlt");
    assert_eq!(
        VdfsAccess::dir(true, true),
        VdfsAccess::LIST_WRITE_TRAVERSE,
        "常量与构造器同源"
    );
    assert_eq!(VdfsAccess::file(false).flags(), "r");
}

#[test]
fn derive_ext_from_name() {
    assert_eq!(vdfs_derive_ext("config.json").as_deref(), Some("json"));
    assert_eq!(vdfs_derive_ext("prompts/a.MD").as_deref(), Some("md"));
    assert_eq!(vdfs_derive_ext("noext"), None);
    assert_eq!(vdfs_derive_ext(".env"), None);
    assert_eq!(vdfs_derive_ext("a."), None);
}

#[test]
fn effective_ext_prefers_explicit() {
    let mut n = VdfsNode::file("session", "会话", VdfsAccess::READ_WRITE);
    assert_eq!(n.effective_ext(), None);
    n.ext = Some("form".into());
    assert_eq!(n.effective_ext().as_deref(), Some("form"));

    let n = VdfsNode::file("note.md", "笔记", VdfsAccess::READ);
    assert_eq!(n.effective_ext().as_deref(), Some("md"));
}

#[test]
fn node_is_dir_by_access_not_kind() {
    assert!(VdfsNode::dir("prompts", "提示词", VdfsAccess::LIST_TRAVERSE).is_dir());
    assert!(!VdfsNode::file("a.md", "a", VdfsAccess::READ).is_dir());
}

/// `deletable`：**默认可删**，只有单例资源显式关掉；线上形状仅在 `false` 时多一位。
///
/// 这两条决定了两件事：既有 provider 的 JSON 一字不变（缺省不序列化），
/// 而「关掉」这个意图能穿过任何一次 serde 往返（它有值，就不会被丢掉）。
#[test]
fn deletable_defaults_to_true_and_survives_roundtrip() {
    let plain = VdfsNode::file("a.md", "a", VdfsAccess::READ_WRITE);
    assert!(plain.deletable, "缺省必须可删（既有语义不变）");
    assert!(
        serde_json::to_value(&plain)
            .unwrap()
            .get("deletable")
            .is_none(),
        "缺省不得序列化"
    );
    // 老消费者发来的形状（没有这一位）→ 仍是可删
    let loose: VdfsNode =
        serde_json::from_value(serde_json::json!({ "name": "a", "access": "rw" })).unwrap();
    assert!(loose.deletable);

    let singleton = VdfsNode::file("me", "资料", VdfsAccess::READ_WRITE).undeletable();
    assert!(!singleton.deletable);
    let v = serde_json::to_value(&singleton).unwrap();
    assert_eq!(v["deletable"], serde_json::json!(false));
    let back: VdfsNode = serde_json::from_value(v).unwrap();
    assert!(!back.deletable, "「不可删」必须穿过 serde 往返");
}

/// 可接受的新建类型：**至多一种**、目录节点携带、文件节点无、缺省不序列化
#[test]
fn new_type_is_single_dir_scoped_and_omitted_when_absent() {
    let file = VdfsNode::file("a.md", "a", VdfsAccess::READ);
    assert!(file.new_type.is_none());
    assert!(
        serde_json::to_value(&file)
            .unwrap()
            .get("new_type")
            .is_none(),
        "缺省不得序列化（不污染文件节点）"
    );

    let dir = VdfsNode::dir("session", "会话", VdfsAccess::LIST_WRITE_TRAVERSE).with_new_type(
        Some(VdfsNewType::new("session", "会话").with_description("新建会话")),
    );
    let v = serde_json::to_value(&dir).unwrap();
    assert_eq!(v["new_type"]["ext"], serde_json::json!("session"));
    assert_eq!(v["new_type"]["title"], serde_json::json!("会话"));
    assert_eq!(v["new_type"]["description"], serde_json::json!("新建会话"));
    // 不可新建 = 显式 `None`，序列化后与缺省同形
    let none = VdfsNode::dir("x", "x", VdfsAccess::LIST).with_new_type(None);
    assert!(serde_json::to_value(&none)
        .unwrap()
        .get("new_type")
        .is_none());

    let back: VdfsNode = serde_json::from_value(v).unwrap();
    assert_eq!(
        back.new_type.as_ref().map(|t| t.ext.as_str()),
        Some("session")
    );
}

/// 新建类型是**纯呈现定义**：只描述落成后的节点，不承载任何落盘路径。
///
/// 「导入」不是核心 trait 的入口（`source` / `import` 两个字段都不在本结构），
/// 它被移出核心
/// trait、变成详情页的一条动作（[`VDFS_ACTION_IMPORT`]）后，本结构应当只剩
/// 「草稿长什么样」这一件事——本用例把这条边界钉在**线上形状**上：序列化出来的
/// 键集合必须恰好是呈现字段，多一个都说明有非呈现的东西漏回来了。
#[test]
fn new_type_is_pure_presentation() {
    let t = VdfsNewType::new("skill", "技能")
        .with_description("新建技能")
        .with_node_ext(VDFS_EXT_FORM)
        .with_schema(serde_json::json!({ "binding": "skill" }));
    let v = serde_json::to_value(&t).unwrap();
    // 排序后比对：`serde_json` 默认的 map 是键序无关的（BTreeMap），断言不该
    // 依赖它——这里要比的是**键集合**，不是声明顺序。
    let mut keys: Vec<String> = v
        .as_object()
        .expect("结构体必须序列化为对象")
        .keys()
        .map(|k| k.to_string())
        .collect();
    keys.sort();
    let mut expected: Vec<String> = ["ext", "title", "description", "node_ext", "schema"]
        .iter()
        .map(|k| k.to_string())
        .collect();
    expected.sort();
    assert_eq!(keys, expected, "新建类型只允许承载呈现字段");

    // 落盘路径不在这里：导入是动作，动作词与新建类型分属两处
    assert_eq!(VDFS_ACTION_IMPORT, "import");

    let back: VdfsNewType = serde_json::from_value(v).unwrap();
    assert_eq!(back.node_ext.as_deref(), Some(VDFS_EXT_FORM));
    assert_eq!(back.schema.unwrap()["binding"], serde_json::json!("skill"));
}

/// 宿主方言的呈现描述经 `schema` 透传，VDFS 不解释其内容
#[test]
fn schema_is_opaque_passthrough() {
    let n = VdfsNode::file("session", "会话", VdfsAccess::READ_WRITE)
        .with_ext("form")
        .with_schema(serde_json::json!({ "binding": "config" }));
    let v = serde_json::to_value(&n).unwrap();
    assert_eq!(v["schema"]["binding"], serde_json::json!("config"));
    // 场景扩展字段 flatten 到顶层
    let n = n.with_attribute("config_type", serde_json::json!("session"));
    let v = serde_json::to_value(&n).unwrap();
    assert_eq!(v["config_type"], serde_json::json!("session"));
}

#[test]
fn validation_error_shape() {
    let e = VdfsValidationError::new("保存被拒绝").with_field("port", "必须在 1-65535");
    assert!(e.has_fields());
    // 载荷可序列化：宿主据此把它编码进 PluginError 文本/数据
    let json = serde_json::to_value(&e).expect("校验载荷必须可序列化");
    assert_eq!(json["message"], serde_json::json!("保存被拒绝"));
    assert_eq!(json["fields"][0]["field"], serde_json::json!("port"));
    assert_eq!(
        json["fields"][0]["message"],
        serde_json::json!("必须在 1-65535")
    );

    // VdfsError 自身只负责携带载荷，错误码由宿主层映射
    let err = VdfsError::Invalid(e);
    assert_eq!(err.code(), "VALIDATION_ERROR");
    assert!(!err.is_not_implemented());
}

#[test]
fn error_codes_and_helpers() {
    assert_eq!(VdfsError::NotImplemented.code(), "NOT_IMPLEMENTED");
    assert!(VdfsError::NotImplemented.is_not_implemented());
    assert_eq!(VdfsError::not_found("a").code(), "NOT_FOUND");
    assert_eq!(VdfsError::invalid("x").code(), "VALIDATION_ERROR");
    assert_eq!(VdfsError::Forbidden("x".into()).code(), "FORBIDDEN");
    assert_eq!(VdfsError::Conflict("x".into()).code(), "CONFLICT");
    assert_eq!(VdfsError::internal("x").code(), "INTERNAL_ERROR");
}

#[test]
fn change_constructors_are_mount_free() {
    // provider 只报子树内相对路径，不含挂载名
    let c = VdfsChange::bare("sub/x.md");
    assert_eq!(c.path, "sub/x.md");
    assert!(c.data.is_none(), "bare = 无载荷");
    // 补挂载前缀由使用方做，事件本身不知道自己挂在哪
    assert_eq!(
        c.map_paths(|p| format!("session/{p}")).path,
        "session/sub/x.md"
    );
    // with_data：载荷是生产者按自己的词汇序列化的业务数据
    let d = VdfsChange::with_data(
        "sub/x.md",
        serde_json::json!({ "id": "m1", "delta": "片段" }),
    );
    assert_eq!(d.data.as_ref().unwrap()["delta"], "片段");
}

/// 信封**没有操作枚举**；线上形状恰好 `path`（无载荷）或 `path` + `data`。
///
/// 这条断言锁两个具体的失败模式：
///
/// 1. **枚举复活**——`change` 取值（`created` / `updated` / `deleted`）曾被
///    消费端当分派键；语义全在 `data` 的字段上，`change` 字段若回来
///    而没有生产性生产者，就是又一次「无生产者也要留着」。
/// 2. **载荷在不需要时被序列化出去**——`data` 是 `Option` +
///    `skip_serializing_if`，所以绝大多数变更（资源信号）的线上形状仍是
///    逐字不变的单键 `path`。
#[test]
fn change_envelope_has_no_operation_enum_and_data_is_opt_in() {
    fn keys(v: &serde_json::Value) -> Vec<&str> {
        let mut k: Vec<&str> = v
            .as_object()
            .expect("变更事件序列化成对象")
            .keys()
            .map(String::as_str)
            .collect();
        k.sort_unstable();
        k
    }

    let bare = serde_json::to_value(VdfsChange::bare("a")).unwrap();
    assert_eq!(keys(&bare), ["path"], "无载荷时形状必须恰好是 path");
    assert!(bare.get("change").is_none(), "操作枚举已退役，不得复活");

    let with =
        serde_json::to_value(VdfsChange::with_data("a", serde_json::json!({"id": "m1"}))).unwrap();
    assert_eq!(keys(&with), ["data", "path"]);
    assert_eq!(with["data"]["id"], "m1");
}

/// `map_paths` 是路径翻译的**唯一入口**——使用方补前缀不必逐字段重建。
#[test]
fn map_paths_is_the_single_translation_point() {
    let c = VdfsChange::bare("abc/message/m1").map_paths(|p| format!("session/{p}"));
    assert_eq!(c.path, "session/abc/message/m1");
    assert!(c.data.is_none());
    // `data` 是**载荷**不是路径，翻译必须原样带过——逐字段重建会把它丢掉
    let d = VdfsChange::with_data(
        "abc/message/m1",
        serde_json::json!({ "id": "m1", "delta": "片段" }),
    )
    .map_paths(|p| format!("session/{p}"));
    assert_eq!(d.path, "session/abc/message/m1");
    assert_eq!(d.data.as_ref().unwrap()["delta"], "片段");
}

/// `..` 判定按**路径段**，与分隔符无关。
#[test]
fn parent_segment_is_separator_agnostic() {
    assert!(vdfs_has_parent_segment("../etc/passwd"));
    assert!(vdfs_has_parent_segment(".."));
    assert!(vdfs_has_parent_segment("a/../b"));
    // `..` 收尾：按前缀实现的旧判定会放过
    assert!(vdfs_has_parent_segment("a/.."));
    // Windows 分隔符：按 `../../` 前缀实现的旧判定会放过
    assert!(vdfs_has_parent_segment(r"src\..\..\..\Windows"));
    assert!(vdfs_has_parent_segment(r"..\etc"));
    assert!(vdfs_has_parent_segment("a/ .. /b"));
    // 含 `..` 但不是独立段 → 合法
    assert!(!vdfs_has_parent_segment("a/..b/c"));
    assert!(!vdfs_has_parent_segment("src/main.rs"));
}

#[test]
fn alternate_data_stream_detection_preserves_only_the_drive_colon() {
    for path in [
        "gateway/PLUGIN.yml::$DATA",
        r"C:\gateway\PLUGIN.yml:secret",
        "C:relative.txt",
        r"\\server\share\PLUGIN.yml:secret",
    ] {
        assert!(
            vdfs_has_alternate_data_stream(path),
            "流别名必须拒绝：{path}"
        );
    }
    for path in [
        "C:/docs/readme.txt",
        r"\\?\C:\docs\readme.txt",
        r"\\server\share\readme.txt",
        "docs/readme.txt",
    ] {
        assert!(
            !vdfs_has_alternate_data_stream(path),
            "普通路径不得误伤：{path}"
        );
    }
}

/// 前缀判定按**路径段**——`/etcfoo` 不在 `/etc` 之内。
#[test]
fn path_within_respects_segment_boundary() {
    assert!(vdfs_path_within("/etc", "/etc"));
    assert!(vdfs_path_within("/etc/passwd", "/etc"));
    assert!(vdfs_path_within(r"C:\Users\a\.ssh\id", r"C:\Users\a\.ssh"));
    // 裸 starts_with 会误伤这两个
    assert!(!vdfs_path_within("/etcfoo", "/etc"));
    assert!(!vdfs_path_within("/etc2/x", "/etc"));
    assert!(!vdfs_path_within("/usr/local", "/etc"));
    // 前缀尾部多余的斜杠不影响判定
    assert!(vdfs_path_within("/etc/passwd", "/etc/"));
    assert!(!vdfs_path_within("/anything", ""));
}

#[test]
fn path_normalization_preserves_anchor_and_parent_intent() {
    assert_eq!(vdfs_normalize_path(r"src\.\lib\main.rs"), "src/lib/main.rs");
    assert_eq!(vdfs_normalize_path("/docs//README.md"), "/docs/README.md");
    assert_eq!(vdfs_normalize_path(r"C:\Users\a\..\b"), "c:/Users/a/../b");
    assert_eq!(vdfs_normalize_path(r"\\server\share\x"), "//server/share/x");
    assert_eq!(vdfs_normalize_path(r"\\?\C:\docs\x"), "c:/docs/x");
    assert_eq!(vdfs_normalize_path("a/../b"), "a/../b");
    let root = [".", "vdfs", "v2"].concat();
    assert_eq!(
        vdfs_normalize_path(&format!(" {root} / gateway / PLUGIN.yml ")),
        format!("{root}/gateway/PLUGIN.yml")
    );
}

#[test]
fn path_resolution_uses_workdir_without_absolutizing_drive_relative_paths() {
    assert_eq!(
        vdfs_resolve_path(r"src\main.rs", r"C:\work\repo"),
        "c:/work/repo/src/main.rs"
    );
    assert_eq!(
        vdfs_resolve_path("/etc/passwd", "/workspace"),
        "/etc/passwd"
    );
    assert_eq!(vdfs_resolve_path(r"D:\docs\a", "/workspace"), "d:/docs/a");
    assert_eq!(
        vdfs_resolve_path(r"\\srv\share\a", "/workspace"),
        "//srv/share/a"
    );
    assert_eq!(vdfs_resolve_path("C:secret", "/workspace"), "c:secret");
    assert_eq!(
        vdfs_resolve_path("a/../b", "/workspace"),
        "/workspace/a/../b"
    );
}

#[test]
fn context_downcast_and_require() {
    let ctx = VdfsContext::new(7u32);
    assert_eq!(ctx.host::<u32>(), Some(&7));
    assert!(ctx.host::<u64>().is_none());
    assert!(ctx.require::<u32>().is_ok());
    let err = ctx.require::<String>().unwrap_err();
    assert_eq!(err.code(), "INTERNAL_ERROR");

    // 无宿主状态的默认上下文
    let empty = VdfsContext::empty();
    assert!(empty.host::<u32>().is_none());
}

/// 唯一接口的最小契约：**path 是独立参数**（分发先按 path、再按操作），
/// 载荷里**不含任何地址字段**。
///
/// `Move` 已下线（理由见
/// `VdfsRequest` 的「没有 `Move`」一节），`VdfsRequest::map_paths` 随之删除——
/// **载荷里再也没有地址字段**，于是这条不变式收缩成「变体集合 == 对外操作面」，
/// 用 `Debug` 名钉住：加一个变体就是改一次对外能力，必须是有意的（协议操作表、
/// LLM 工具清单、前端都要跟着动）。
#[test]
fn request_variant_set_is_the_operation_surface() {
    let sink: VdfsChangeSink = Arc::new(|_| {});
    let reqs = [
        VdfsRequest::List {},
        VdfsRequest::Stat,
        VdfsRequest::Read,
        VdfsRequest::Write {
            content: VdfsContent::text("x"),
        },
        VdfsRequest::Delete { recursive: false },
        VdfsRequest::Mkdir,
        VdfsRequest::Action {
            action: "test".into(),
            payload: None,
        },
        VdfsRequest::Watch { sink },
        VdfsRequest::Unwatch,
    ];
    let names: Vec<String> = reqs.iter().map(|r| format!("{r:?}")).collect();
    assert_eq!(
        names,
        ["List", "Stat", "Read", "Write", "Delete", "Mkdir", "Action", "Watch", "Unwatch",],
        "操作面变化必须是有意的（无 Move：移动由外层组合，不在本层）"
    );
}

/// 「什么都不支持」的 provider：每个变体都显式 `NotImplemented`
/// （match 臂编译期穷尽——新增变体而不处理，编译器立刻指出每一个实现体）。
#[tokio::test]
async fn unsupported_ops_report_not_implemented() {
    struct P;

    #[async_trait]
    impl VdfsProvider for P {
        async fn dispatch(
            &self,
            _ctx: &VdfsContext,
            _path: &str,
            _req: VdfsRequest,
        ) -> VdfsResult<VdfsResponse> {
            Err(VdfsError::NotImplemented)
        }
    }

    let ctx = VdfsContext::empty();
    let sink: VdfsChangeSink = Arc::new(|_| {});
    let reqs = [
        VdfsRequest::List {},
        VdfsRequest::Stat,
        VdfsRequest::Read,
        VdfsRequest::Write {
            content: VdfsContent::text("x"),
        },
        VdfsRequest::Delete { recursive: true },
        VdfsRequest::Mkdir,
        VdfsRequest::Action {
            action: "test".into(),
            payload: None,
        },
        VdfsRequest::Watch { sink: sink.clone() },
        VdfsRequest::Unwatch,
    ];
    for req in reqs {
        assert!(
            P.dispatch(&ctx, "a", req)
                .await
                .unwrap_err()
                .is_not_implemented(),
            "未支持的变体应报 NotImplemented"
        );
    }
}
