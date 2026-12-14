//! `crates/symbio-platform/src/kernel/vdfs` 纯接口契约的单元测试 —— 拆自拆分前单文件模块末尾的测试模块。
//!
//! 与实现**同级**分文件（约定：`X.rs` + `X.test.rs`）。

use super::path::vdfs_join_path;
use super::*;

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
    let mut n = VdfsNode::file("agent", "智能体", VdfsAccess::READ_WRITE);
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

    let dir = VdfsNode::dir("agent", "智能体", VdfsAccess::LIST_WRITE_TRAVERSE).with_new_type(
        Some(AdrNewType::new("agent", "智能体").with_description("新建智能体")),
    );
    let v = serde_json::to_value(&dir).unwrap();
    assert_eq!(v["new_type"]["ext"], serde_json::json!("agent"));
    assert_eq!(v["new_type"]["title"], serde_json::json!("智能体"));
    assert_eq!(
        v["new_type"]["description"],
        serde_json::json!("新建智能体")
    );
    // 不可新建 = 显式 `None`，序列化后与缺省同形
    let none = VdfsNode::dir("x", "x", VdfsAccess::LIST).with_new_type(None);
    assert!(serde_json::to_value(&none)
        .unwrap()
        .get("new_type")
        .is_none());

    let back: VdfsNode = serde_json::from_value(v).unwrap();
    assert_eq!(
        back.new_type.as_ref().map(|t| t.ext.as_str()),
        Some("agent")
    );
}

/// 新建类型是**纯呈现定义**：只描述落成后的节点，不承载任何落盘路径。
///
/// 「导入」不是核心 trait 的入口（`source` / `import` 两个字段都不在本结构），
/// 它被移出核心
/// trait、变成详情页的一条动作后，本结构应当只剩
/// 「草稿长什么样」这一件事——本用例把这条边界钉在**线上形状**上：序列化出来的
/// 键集合必须恰好是呈现字段，多一个都说明有非呈现的东西漏回来了。
#[test]
fn new_type_is_pure_presentation() {
    let t = AdrNewType::new("skill", "技能")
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

    let back: AdrNewType = serde_json::from_value(v).unwrap();
    assert_eq!(back.node_ext.as_deref(), Some(VDFS_EXT_FORM));
    assert_eq!(back.schema.unwrap()["binding"], serde_json::json!("skill"));
}

/// 宿主方言的呈现描述经 `schema` 透传，VDFS 不解释其内容
#[test]
fn schema_is_opaque_passthrough() {
    let n = VdfsNode::file("agent", "智能体", VdfsAccess::READ_WRITE)
        .with_ext("form")
        .with_schema(serde_json::json!({ "binding": "config" }));
    let v = serde_json::to_value(&n).unwrap();
    assert_eq!(v["schema"]["binding"], serde_json::json!("config"));
    // 场景扩展字段 flatten 到顶层
    let n = n.with_attribute("config_type", serde_json::json!("agent"));
    let v = serde_json::to_value(&n).unwrap();
    assert_eq!(v["config_type"], serde_json::json!("agent"));
}

/// `schema.contract` 与呈现定义共用一个 `schema` 键：写入契约不得抹掉已有字段。
#[test]
fn schema_contract_preserves_presentation_and_reads_back() {
    let n = VdfsNode::file("x", "X", VdfsAccess::READ)
        .with_schema(serde_json::json!({ "binding": "config" }))
        .with_schema_contract(serde_json::json!({ "own": { "type": "object" } }));
    assert_eq!(n.schema.as_ref().unwrap()["binding"], "config");
    assert_eq!(
        n.schema_contract().unwrap()["own"]["type"],
        serde_json::json!("object")
    );

    // 没有 schema 或 schema 不是对象时，新建一个对象承载契约
    let bare = VdfsNode::file("x", "X", VdfsAccess::READ)
        .with_schema_contract(serde_json::json!({ "body": { "type": "text" } }));
    assert_eq!(bare.schema_contract().unwrap()["body"]["type"], "text");
    let replaced = VdfsNode::file("y", "Y", VdfsAccess::READ)
        .with_schema(serde_json::json!("opaque"))
        .with_schema_contract(serde_json::json!({ "own": { "type": "object" } }));
    assert!(replaced.schema_contract().is_some());

    // 未声明 / null 都不算契约
    let none = VdfsNode::file("z", "Z", VdfsAccess::READ);
    assert!(none.schema_contract().is_none());
    let null = none.with_schema(serde_json::json!({ "contract": null }));
    assert!(null.schema_contract().is_none());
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
    // 完整地址由发布方在发布时给出，事件本身不知道自己挂在哪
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
        // 方案前缀里的冒号是方案分隔，不是 NTFS 流名
        "xs://agent/PLUGIN.yml",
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
    // 方案前缀的根（`xs://`）：根名之后直接是相对路径
    assert!(vdfs_path_within("xs://agent", "xs://"));
    assert!(vdfs_path_within("XS://agent", "xs://"));
    assert!(vdfs_path_within("xs://agent/s1", "xs://agent"));
    assert!(!vdfs_path_within("xs://agentx", "xs://agent"));
    assert!(!vdfs_path_within("xs://agent", "xs://other"));
}

#[test]
fn path_normalization_preserves_anchor_and_parent_intent() {
    assert_eq!(vdfs_normalize_path(r"src\.\lib\main.rs"), "src/lib/main.rs");
    assert_eq!(vdfs_normalize_path("/docs//README.md"), "/docs/README.md");
    assert_eq!(vdfs_normalize_path(r"C:\Users\a\..\b"), "c:/Users/a/../b");
    assert_eq!(vdfs_normalize_path(r"\\server\share\x"), "//server/share/x");
    assert_eq!(vdfs_normalize_path(r"\\?\C:\docs\x"), "c:/docs/x");
    assert_eq!(vdfs_normalize_path("a/../b"), "a/../b");
    // 方案前缀是锚点：`//` 不折叠，方案之后的斜杠只是分隔符。
    assert_eq!(vdfs_normalize_path(" xs:// "), "xs://");
    assert_eq!(vdfs_normalize_path("XS://Agent/A"), "xs://Agent/A");
    assert_eq!(
        vdfs_normalize_path(" xs:// / gateway // PLUGIN.yml "),
        "xs://gateway/PLUGIN.yml"
    );
    // 单字母方案不认（`C://foo` 是盘符路径）
    assert_eq!(vdfs_normalize_path("C://docs//x"), "c:/docs/x");
    // 非法方案名按普通路径处理，不获得方案锚点。
    assert_eq!(vdfs_normalize_path("1://agent"), "1:/agent");
}

#[test]
fn joined_paths_share_the_normalization_grammar() {
    assert_eq!(vdfs_join_path("XS://", "Agent/A"), "xs://Agent/A");
    assert_eq!(vdfs_join_path("xs://agent/", "/abc/"), "xs://agent/abc");
    assert_eq!(vdfs_join_path("C://docs", "a.md"), "c:/docs/a.md");
    assert_eq!(vdfs_join_path("1://", "agent"), "1:/agent");
    assert_eq!(vdfs_join_path("/docs/", "a.md"), "/docs/a.md");
    assert_eq!(vdfs_join_path("//srv/share", "a.md"), "//srv/share/a.md");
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
    // 方案形态的地址不接工作目录
    assert_eq!(
        vdfs_resolve_path("xs://agent/a", "/workspace"),
        "xs://agent/a"
    );
    assert_eq!(
        vdfs_resolve_path("a/../b", "/workspace"),
        "/workspace/a/../b"
    );
}
