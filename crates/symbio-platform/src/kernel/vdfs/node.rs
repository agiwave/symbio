//! 节点与条目：VdfsNode 自述、VdfsItem（地址 + 节点）与 AdrNewType（新建类型）。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::access::VdfsAccess;
use super::words::{VDFS_KIND_DIR, VDFS_KIND_FILE, VDFS_STATUS_ACTIVE};

/// 节点自述上的图标键（保留名）：**一个节点只有一个图标键**，值就是图标字符串。
///
/// 清单里的 `plugin_icon` 是 `PLUGIN.yml` 的字段名，不是节点键；`PluginMeta.icon`
/// 投影到挂载点节点时落在这里（见 `packages/ui/src/registry/adrCards.ts::cardIconOf`）。
pub const NODE_KEY_ICON: &str = "icon";

/// 场景语义键：节点在 [`VdfsNode::kind`] 之外**自报的那一类东西**。
///
/// `kind` 收敛成**机制形态位**（只认 [`VDFS_KIND_DIR`] / [`VDFS_KIND_FILE`]）之后，
/// 「这是转写段」「这是收件箱」「这是子智能体清单」这类**场景**语义就没有地方住了
/// ——它们不是机制要判的东西，但消费者（前端段发现、心跳认领）确实要认。
///
/// 于是它们一律挂在这里：一个键、一个字符串值，线上经 [`VdfsNode::attributes`]
/// 的 `flatten` 落在节点顶层（消费方读到的字段名不变，变的只是「值从哪来」）。
///
/// ## 为什么不归 `ext`
///
/// `ext` 是**详情渲染器键**（`agent` / `form` / `message` / `dir` …一整套），
/// 场景语义塞进去会与渲染器分派撞车：同一个词既被当「怎么画」又被当「这是什么」。
/// 两者是两件事，因此各有一个键。
pub const NODE_KEY_SEG: &str = "seg";

// ==================== 可接受的新建类型 ====================

/// 目录**可接受的新建元素类型**——「新建」入口的类型。
///
/// 一个目录（含 provider 根）**至多**声明一种自己能新建的元素类型
/// （[`VdfsNode::new_type`] 是 `Option`）：
///
/// - `Some` → 显示添加入口；
/// - `None` → 不显示添加入口（该目录由系统管理）。
///
/// ## 为什么是「一种」而不是一张清单
///
/// 一个目录接受的是**一类**东西：`agent` 目录只收智能体、`model` 目录只收模型。
/// `skill` / `mcp` 各登记两项，但那是**同一个
/// 资源类型的两种入口形态**（表单新建 / 整包导入），不是两种类型：落成后它们
/// 是同一形状的节点、走同一个渲染器。把「入口形态」混进「类型清单」的代价是
/// 消费端必须先去重再判定，而任何「按类型」的判定（如 `vdfsScheme` 靠
/// `ext = agent` 认挂载点）都要遍历清单才能表达「是不是这种类型」。
///
/// 现在只留**类型**这一层：本结构描述「这类东西落成后长什么样」，由 provider
/// 自持。**导入不是类型的一种**，它是详情页上的一条动作
/// （`vdfs.import`），与 `vdfs.export` / `delete` 同级——
///
/// ## 两条独立的键：`ext` 与 `node_ext`
///
/// `ext` 是**呈现扩展名**——地址末段可能带的后缀，provider 用
/// `entry::id_of` 一族按它剥出条目 id（`<根>/model/openai-1.model` → `openai-1`）。
/// 它**不**决定详情怎么渲染：配置型资源（`model` / `mcp` / `skill`）落成后统一是
/// `ext = form`，呈现扩展名只留在地址里。
///
/// `node_ext` 才是**新元素落成后的 [`VdfsNode::ext`]**（详情渲染器键）。
/// 缺省 = 用 `ext`——智能体这类「呈现扩展名就是渲染器键」的资源不必声明。
///
/// 两个键分开声明，是为了让使用方在**还没创建**时就能渲染出该类型的详情页
/// （草稿节点：无 id、无名字，但渲染器与 `schema` 与落成后完全一致）。
///
/// ## 创建语义仍归 provider
///
/// 「新建」在机制上就是一次 vdfs write 动作（`create: true`）。本结构
/// 只声明**草稿长什么样**；具体写什么、怎么校验，由 provider 在 `write` 中自持。
/// 需要「先选个本地包再落盘」这类**额外操作**时，那是详情页的动作
/// （`vdfs.import`），不是本结构的字段。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AdrNewType {
    /// 新元素**呈现扩展名**（地址末段后缀，`id_of` 按它剥 id；**不是**渲染器键）
    pub ext: String,
    /// 展示标题（如「智能体」「模型」）
    pub title: String,
    /// 语义说明（缺省不显示）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 图标名（使用方纯 UI 映射）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// 新元素落成后的 [`VdfsNode::ext`]（**详情渲染器键**）；缺省 = 与 `ext` 相同
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_ext: Option<String>,
    /// 新元素的呈现描述（与 [`VdfsNode::schema`] 同义）。
    ///
    /// 由 provider 下发——草稿详情页据此渲染出与落成后**同一张**表单。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Value>,
    /// **点新建即落成**：不打开草稿页，直接把空载荷 `create` 到当前目录，
    /// 名字 / 标题等由 provider 自己定，随后选中落成的那一项。
    ///
    /// 给「没有要先问的东西」的类型用（群聊：没有配置，标题自动生成，之后可随时
    /// 重命名）。缺省 `false` = 先开草稿页——那是绝大多数类型的行为，也是「新建」
    /// 这件事在机制上的默认形态。
    ///
    /// ⚠️ 与 [`Self::schema`] 是**两件事**，不能互相推断：
    /// - 有 `schema` 但 `direct` ⇒ 落成后详情按该定义渲染，只是新建时不问；
    /// - 没有 `schema` 且不 `direct` ⇒ 草稿页由工作区渲染器自己铺（智能体是这一类：
    ///   它的草稿就是一张空的对话面）。
    ///
    /// 前端据此分派：`direct` ⇒ 直接建；否则进入草稿态。同时它也是「空目录自动
    /// 备好一张草稿」的排除条件——自动新建一个真资源不是引导，是替用户做决定。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct: bool,
}

impl AdrNewType {
    /// 仅 ext + title 的最小构造
    pub fn new(ext: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            ext: ext.into(),
            title: title.into(),
            description: None,
            icon: None,
            node_ext: None,
            schema: None,
            direct: false,
        }
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// 新元素落成后的呈现扩展名（详情渲染器键）——与 `ext` 不同的资源必填
    pub fn with_node_ext(mut self, node_ext: impl Into<String>) -> Self {
        self.node_ext = Some(node_ext.into());
        self
    }

    /// 新元素的呈现描述（草稿详情页据此渲染出与落成后同一张详情）
    pub fn with_schema(mut self, schema: Value) -> Self {
        self.schema = Some(schema);
        self
    }

    /// 点新建即落成（不打开草稿页），见 [`Self::direct`]
    pub fn with_direct(mut self) -> Self {
        self.direct = true;
        self
    }

    /// 同 [`Self::with_schema`]，但接受可缺省值（`None` = 不挂定义）——
    /// 供「定义需运行期汇流、缓存值可能尚未就绪」的构造点使用
    pub fn with_schema_opt(mut self, schema: Option<Value>) -> Self {
        self.schema = schema;
        self
    }
}

// ==================== 节点契约 ====================

/// 一条引用的目标：契约正文住在一个可 `vdfs_read` 的地址里。
///
/// `bytes` 不是装饰：模型据此判断「读它要付多少上下文」，没有这个数它只能在
/// 「不读」与「全读」之间二选一。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaRef {
    /// 契约正文的 VDFS 地址（`vdfs_read` 直接可用）
    #[serde(rename = "$ref")]
    pub at: String,
    /// 正文字节数（未知时不填）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<usize>,
}

/// 契约的一面：**内联**，或指向一份可读的契约文档。
///
/// ## 为什么允许引用
///
/// 契约会随每次读节点重复进入模型上下文；高频写入点（任务清单）每次写
/// 之前都要看一眼契约，内联就等于把同一段字节反复付费，还会稀释模型对当前任务
/// 的注意力。引用把「契约**存在**」与「契约**内容**」拆开：节点上只留一个地址，
/// 模型真要用的时候再一次 `vdfs_read` 取全文。
///
/// 引用另有内联换不到的好处：**地址恒指最新**。内联是副本，provider 改了字段而
/// 模型手里还是上一轮的旧副本——这类缺陷取决于对话长度，极难复现。
///
/// ## 线格式与判别
///
/// - 内联：该面直接是一个 JSON Schema 对象；
/// - 引用：`{"$ref": "<地址>", "bytes": <正文字节数>}`。
///
/// 判别只有一条：**对象且含字符串 `$ref` 键 ⇒ 引用**。这不是新方言——JSON Schema
/// 的 `$ref` 本来就是「去那个地址取定义」，顶层 `$ref` 在合法 schema 里同义，
/// 因此即使误判也不改变语义。
///
/// ## 谁决定内联还是引用
///
/// **provider**，不是机制。理由是它最懂自己的契约有多大、地址稳不稳定；机制若按
/// 字节阈值自动转换，就必须知道「那份契约的稳定地址」，等于把 provider 的树形
/// 布局收归机制。
///
/// 机制也**不做超阈值截断**：残缺的 schema 会让模型按一半规则写对一半，比不给
/// 契约更危险。这条由门禁审计（内联超限且无引用 ⇒ 红）接住，不在运行时降级。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ContractFace {
    /// 引用（**必须排在前面**：`$ref` 对象也是合法 `Value`，先试引用才不会误判）
    Ref(SchemaRef),
    /// 内联契约（小的 schema 直接带在节点上）
    Inline(Value),
}

impl ContractFace {
    /// 内联一面契约
    pub fn inline(schema: Value) -> Self {
        Self::Inline(schema)
    }

    /// 引用一面契约（地址 + 正文字节数）
    pub fn reference(at: impl Into<String>, bytes: impl Into<Option<usize>>) -> Self {
        Self::Ref(SchemaRef {
            at: at.into(),
            bytes: bytes.into(),
        })
    }
}

/// 节点契约：**节点自身 schema 的三个投影**。
///
/// | 面 | 在节点 schema 里的位置 | 回答的问题 | 能力位 |
/// |---|---|---|---|
/// | [`Self::own`] | 根（`properties.kind` / `properties.ext` / …） | 这个节点**自身**允许有哪些属性 | 无（恒可读） |
/// | [`Self::body`] | `properties.body` | 正文长什么样 | `r` / `w` |
/// | [`Self::children`] | `properties.children.items` | 子节点长什么样 | `l` |
///
/// ## 三面是同一份 schema 的三个投影，不是每个节点带三份 schema
///
/// `body` 与 `children` 在逻辑上都是 `own` 的属性（「这个节点有一条正文」
/// 「这个节点有一批子节点」）。分面声明而**不**嵌套成一份完整 JSON Schema，
/// 理由三条：
///
/// 1. **公共字段不重复**：`name` / `access` / `size` / `updated_at` / `status`
///    由 [`VdfsNode`] 类型固定、所有节点同形；写进每个节点的契约只是把同一份
///    schema 复制 N 遍，而 `list` 是最热路径。
/// 2. **消费者与时机不同**：`list` 只要 `children` 的面名，`read` 只要 `body`，
///    `write` 要 `own` + `body`——合并成一份，每处都得解析整棵 schema 才能取到
///    自己那一格。
/// 3. **`$ref` 的粒度会丢**：分面才能只把 `children` 引用出去、`body` 内联。
///
/// 因此 `own` 面只声明**差异**：这个 provider 接受什么 `kind`、什么 `ext`、
/// 有没有额外可写属性。机制的公共面（`name` / `access` / `size` / …）不进契约。
///
/// ## 契约从属于能力，不是能力的来源
///
/// 声明 `children` 的节点本应可列、声明 `body` 的节点本应可读写——但**反过来不
/// 成立**：`VdfsAccess` 是权限门，契约是门牌。只读目录有 `children` 而无 `w`；
/// 盲写目录（收件箱）有 `body` 而无 `l`。因此机制不从契约推断访问位，只允许
/// 审计判「声明了契约却没有对应访问位」这种自相矛盾。
///
/// ## `body` 挂在目录上，不挂在文件上
///
/// 语义是「**本目录内的叶子**按这个形状写」，文件节点不重复携带——这是唯一能
/// 避开「万文件目录 × 每项一份 schema」的形状。
///
/// ## `own` 面不重复 [`VdfsNode`] 的公共字段
///
/// 它描述的是**写入时调用方能填的自身属性**（`kind` / `ext` / `title` /
/// `description`，见 [`NodeAttrs`]），不是节点读回来时的完整形状。把
/// `name` / `access` / `size` 也写进 `own` 等于让 provider 复述机制——那部分
/// 形状由 [`VdfsNode`] 一处定义。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodeContract {
    /// 自身面：节点可写属性的约束（`write` 的说明；`kind` 的 enum 住在这里）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<ContractFace>,
    /// 正文面：本目录内叶子的正文结构（`read` / `write` 的说明）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<ContractFace>,
    /// 子节点面：本目录接受哪些子节点（`list` 的说明）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children: Option<ContractFace>,
}

impl NodeContract {
    /// 空契约（三面都不声明）——一般不用，构造器按面累加更常见
    pub fn new() -> Self {
        Self::default()
    }

    /// 自身面（节点可写属性的约束）
    pub fn with_own(mut self, face: ContractFace) -> Self {
        self.own = Some(face);
        self
    }

    /// 正文面
    pub fn with_body(mut self, face: ContractFace) -> Self {
        self.body = Some(face);
        self
    }

    /// 子节点面
    pub fn with_children(mut self, face: ContractFace) -> Self {
        self.children = Some(face);
        self
    }

    /// 声明了哪几面（`["own", "body", "children"]`，按固定顺序）。
    ///
    /// 列表层用它做**廉价回显**：只报「有这个面」，不内联契约正文——把最贵的
    /// 东西放在最热的路径上是上下文浪费的主因。
    pub fn faces(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.own.is_some() {
            out.push("own");
        }
        if self.body.is_some() {
            out.push("body");
        }
        if self.children.is_some() {
            out.push("children");
        }
        out
    }

    /// 是否三面都空（空契约不该挂到节点上）
    pub fn is_empty(&self) -> bool {
        self.own.is_none() && self.body.is_none() && self.children.is_none()
    }
}

// ==================== 节点的可写属性 ====================

/// 节点自身的**可写属性**——契约 `own` 面的载荷形状。
///
/// 写入载荷 [`VdfsContent::attrs`](super::VdfsContent::attrs) 是一个普通 JSON
/// 对象（这样契约能用 JSON Schema 描述它），本类型是它的**解析结果**：provider
/// 拿强类型用，不必各自从 `Value` 里挑键、各自补缺省。
///
/// ## 为什么 `Value` 进来、强类型出去
///
/// `kind` **不是机制的特殊字段**，它是 `own` 面的一个普通属性
/// （`enum: ["file", "dir"]`）。若在 Rust 里给它一个专属字段，机制就又硬编码了
/// 一次「节点有 kind」——而契约本该是唯一出处。反过来全用 `Value`，每个 provider
/// 都要写一遍取键与缺省，那是把同一段解析复制十几份。
///
/// 所以：**契约侧是 `Value`（可被 schema 描述），代码侧是强类型（好用）**，
/// 解析只写这一处。
///
/// ## 未知键忽略
///
/// 契约可以比机制宽——provider 可以在 `own` 面里声明自己的可写属性。机制不认识
/// 它们，因此不拦；拦它等于要求机制认识每个 provider 的私有属性，而 provider
/// 本来就该在自己的 `write` 里校验。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeAttrs {
    /// 节点类型：`file`（缺省）/ `dir`。机制只认这两个值
    /// （场景语义归 [`VdfsNode::ext`]，不在这里）。
    pub kind: Option<String>,
    /// 呈现扩展名（详情渲染器键）
    pub ext: Option<String>,
    /// 展示标题
    pub title: Option<String>,
    /// 语义描述
    pub description: Option<String>,
}

impl NodeAttrs {
    /// 从写入载荷的 `attrs` 解析（`None` / 非对象 ⇒ 全缺省）。
    pub fn from_value(v: Option<&Value>) -> Self {
        let Some(obj) = v.and_then(Value::as_object) else {
            return Self::default();
        };
        let field = |k: &str| obj.get(k).and_then(Value::as_str).map(str::to_string);
        Self {
            kind: field("kind"),
            ext: field("ext"),
            title: field("title"),
            description: field("description"),
        }
    }

    /// 是否要求建成目录（机制唯一认的建目录判据）。
    pub fn is_dir(&self) -> bool {
        self.kind.as_deref() == Some(VDFS_KIND_DIR)
    }

    /// 是否一个属性都没声明（纯正文写入）。
    pub fn is_empty(&self) -> bool {
        self.kind.is_none()
            && self.ext.is_none()
            && self.title.is_none()
            && self.description.is_none()
    }
}

// ==================== 节点 ====================

/// 虚拟文件系统节点（文件或目录）——**一份自述，不含地址**。
///
/// 目录与文件共用同一结构：由 [`VdfsAccess`] 的 `l`（可列）与 `r`（可读）区分形态。
/// [`VdfsNode::kind`] 是它的**词面投影**（只认 `dir` / `file`），同样不参与判定；
/// 「这是哪一类东西」是场景语义，挂 [`NODE_KEY_SEG`]（见 [`VdfsNode::seg`]）。
///
/// ## 为什么这里没有 `path`
///
/// 地址是**某一份列表**给这个节点的定位，不是节点自己的属性——同一个节点可以在
/// 不同列表里以不同地址出现。实证：设置页的一项指向插件自己那份配置文档
/// （`crate::sdk::capability::configurable::capability_entry_of` 给它的地址是 `<目录名>/PLUGIN.yml`，落在**另一个挂载点**里），
/// 而同一份文档在自己的目录里就叫 `PLUGIN.yml`。若把 `path` 放进节点，这两个
/// 列表就必须各造一个节点副本，且「谁填的」无从判定。
///
/// 于是地址落在**条目**上（[`VdfsItem`]：地址 + 节点），由分发层按
/// `<父地址>/<name>` 回填，provider 只在「地址不是这个形状」时才自己填。
///
/// `capability_entry_of`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VdfsNode {
    /// 唯一标识：父节点内的路径段
    pub name: String,
    /// 展示标题（给人 / 给 LLM 看）
    #[serde(default)]
    pub title: String,
    /// 语义描述
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// **机制形态位**：只认 [`VDFS_KIND_DIR`] / [`VDFS_KIND_FILE`] 两个词。
    ///
    /// 「这是哪一类东西」（转写段 / 收件箱 / 子智能体清单…）是**场景语义**，
    /// 挂 [`NODE_KEY_SEG`]，不住在这里——混进来的代价是消费端分不清一个字面值
    /// 该不该当形态判据，而形态判据本来只看 [`VdfsAccess`]。
    #[serde(default = "default_kind")]
    pub kind: String,
    /// 运行状态（`active` / `working` / `disabled` / `error` / `unknown`）
    #[serde(default = "default_status")]
    pub status: String,
    /// 访问位（`r` / `w` / `l` / `t`）
    pub access: VdfsAccess,
    /// 扩展名 —— **宿主选择详情呈现方式的键**。
    /// 缺省由 `name` 的字面扩展名推导（`config.json` → `json`）；
    /// provider 可显式覆盖（如设置分区的 `form`、智能体工作区的 `agent`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    /// 字节数（文件）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// 最后更新时间（**Unix 时间戳，秒或毫秒都可**）
    ///
    /// 机制不规定精度：物理层用秒（文件系统 `mtime`），智能体层用毫秒
    /// （`agent/update` 的时间戳口径）。消费者按量级判别
    /// （`ts < 1e12` 视为秒），前端 `relativeTime()` 即此规则。
    /// 这里不做归一——归一需要精度信息，而字段只有一个整数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
    /// 直接子节点数量（目录）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children: Option<u32>,
    /// 内容是否为二进制（文件）
    #[serde(default)]
    pub binary: bool,
    /// **隐藏属性**：是否在父目录的列表里隐藏（文件 / 目录通用）
    ///
    /// 与文件系统的隐藏属性同义，是**机制级的节点属性**——任何节点都可以带，
    /// 与它是不是目录、属于哪个场景无关（provider 的根也不过是一个目录节点）。
    ///
    /// 语义边界只有两条：
    /// - **列表里不出现**：父目录 `list` 的结果不含它（目录的 `children` 计数同理）；
    /// - **可达性不受影响**：按路径 `stat` / `read` / `write` / 子树操作一概照常，
    ///   因此「隐藏」既不是权限，也不是卸载。
    ///
    /// 典型用法：没有用户资源、只有一份配置文档的目录不必出现在导航列表里。
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// **是否可删除**：机制级默认动作「删除」的判据。
    ///
    /// 可写节点默认可删（与 `w` 位的历史语义一致），因此绝大多数 provider
    /// 不必声明。**单例资源**（个人资料、系统配置这类删了也没有意义、`Delete`
    /// 恒被 provider 拒绝的节点）由 provider 关掉它——否则访问层会给一个
    /// 点下去必然失败的入口，用户只会觉得「这个产品坏了」。
    ///
    /// 语义边界：只影响**机制补的那一个**删除动作（访问层 `inject_actions`）；
    /// provider 若在自己的详情定义里显式声明了 `vdfs.delete`，那是它的判断，机制不撤。
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub deletable: bool,
    /// 自描述呈现描述（**宿主方言，VDFS 只透传**）。
    ///
    /// 约定：当 `ext` 命中某个需要结构描述（如表单）的渲染器时，渲染器所需数据
    /// 由 provider 放在这里；不关心呈现的消费者忽略即可。VDFS 不解释其内容，
    /// 因此接入方可以自由定义（JSON Schema、宿主自有表单定义……皆可）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Value>,
    /// 本目录清单的**检索入口声明**（使用方是否给出筛选框）。
    ///
    /// 三级取值，语义各不相同：
    ///
    /// - `None`（缺省）：**不表态**。列表分发按条目数决定（
    ///   `crates/symbio-plugin-vdfs/src/actions.rs::VDFS_LIST_SEARCH_MIN_ITEMS`）——「几条东西的目录
    ///   不需要搜索框」这件事由服务端统一判，使用方不各自设阈值；
    /// - `Some(true)`：provider 明确要求启用（它比机制更懂这份清单：条目可能很少
    ///   但每个名字都很长 / 挨得很近）；
    /// - `Some(false)`：provider 明确要求不启用（如目录内容由固定几类构成，
    ///   检索没有意义）。
    ///
    /// ## 为什么是「声明」而不是「能力位」
    ///
    /// 它不是访问位：检索是**呈现层**的选择（在前端已加载的那一页里做投影），
    /// 与 [`VdfsAccess`] 的 `r` / `w` / `l` / `t`（访问层能不能做某件事）不同一层。
    /// 也不等同于访问层的全库检索（由调用层组合 `vdfs.read` + 过滤实现）。
    ///
    /// ## 为什么在**节点**上而不在列表响应上
    ///
    /// 列表响应里的目录节点本来就是「你此刻看到的这个目录视图」的自述
    /// （分发层同一处把 `title` / `ext` 补齐），使用方已经在读它的
    /// `new_type`——多一个字段就是多一行判据，不必再多一份
    /// 「响应级配置」让消费端另外记一个引用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<bool>,
    /// 本目录可接受的**新建元素类型**（「新建」入口的唯一依据）。
    ///
    /// `None`（缺省）= 不可新建；`Some` → 使用方显示添加入口。
    /// 仅目录节点有意义；文件节点恒为 `None`。纯呈现元数据，VDFS 不解释其创建语义。
    ///
    /// ⚠️ 它是**至多一种**（见 [`AdrNewType`]）：一个目录接受的是**一类**东西。
    /// 同一个类型的多种落盘路径（表单填 / 整包导入）不是两种类型，后者是详情页
    /// 上的一条动作（`vdfs.import`），不在这里堆成一张清单。
    ///
    /// `Box` 不是随手加的：`AdrNewType` 带四个 `Option<String>` + `schema`
    /// （≈150 字节），而 `VdfsNode` 是**全系统数量最多**的类型
    /// （每条消息 / 每个文件 / 每个目录都是它）。这个字段只有**挂载点目录**才有，
    /// 内联进结构体等于给每个消息节点白背那 150 字节——`Option<Box<_>>` 是 8 字节。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_type: Option<Box<AdrNewType>>,
    /// 节点契约：节点自身 schema 的三个投影（见 [`NodeContract`]）。
    ///
    /// 与 [`Self::schema`] 的分工不能混：
    /// - `schema` 是**呈现定义**（宿主方言，给渲染器看，VDFS 只透传）；
    /// - 本字段是**机制契约**（给消费者看，含模型）——它回答「能往里放什么、
    ///   写进去该长什么样」，因此参与 `list` / `read` / `write` 的语义说明。
    ///
    /// 两者不互相推断：一个资源可以有表单而没有数据契约（智能体选项定义就是），
    /// 也可以有数据契约而没有表单（任务清单目录）。
    ///
    /// `Box` 的理由同 [`Self::new_type`]：本字段只有目录节点才有，而 `VdfsNode`
    /// 是全系统数量最多的类型，内联等于让每个消息节点白背两个 `Option`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<Box<NodeContract>>,
    /// 场景扩展字段（flatten 到节点顶层；含 [`NODE_KEY_SEG`] 与 [`NODE_KEY_ICON`]）
    ///
    /// 机制**不解释**这些键的内容，只透传；因此加一种场景语义不必改内核。
    #[serde(flatten)]
    pub attributes: serde_json::Map<String, Value>,
}

fn default_kind() -> String {
    VDFS_KIND_FILE.to_string()
}

fn default_status() -> String {
    VDFS_STATUS_ACTIVE.to_string()
}

/// serde 辅助：`deletable` 缺省为 `true`（可删是默认形态）
fn default_true() -> bool {
    true
}

impl Default for VdfsNode {
    fn default() -> Self {
        Self {
            name: String::new(),
            title: String::new(),
            description: None,
            kind: default_kind(),
            status: default_status(),
            access: VdfsAccess::NONE,
            ext: None,
            size: None,
            updated_at: None,
            children: None,
            binary: false,
            hidden: false,
            deletable: true,
            schema: None,
            search: None,
            new_type: None,
            contract: None,
            attributes: serde_json::Map::new(),
        }
    }
}

impl VdfsNode {
    /// 目录节点（`l`，可按需 `w` / `t`）
    pub fn dir(name: impl Into<String>, title: impl Into<String>, access: VdfsAccess) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            kind: VDFS_KIND_DIR.to_string(),
            access,
            ..Default::default()
        }
    }

    /// 文件节点（`r`，可按需 `w`）
    pub fn file(name: impl Into<String>, title: impl Into<String>, access: VdfsAccess) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            kind: VDFS_KIND_FILE.to_string(),
            access,
            ..Default::default()
        }
    }

    /// 显式指定呈现扩展名（覆盖 `name` 推导）
    pub fn with_ext(mut self, ext: impl Into<String>) -> Self {
        self.ext = Some(ext.into());
        self
    }

    /// 附带呈现描述（宿主方言，VDFS 透传）
    pub fn with_schema(mut self, schema: Value) -> Self {
        self.schema = Some(schema);
        self
    }

    /// 声明本目录可接受的**新建元素类型**（至多一种；`None` = 不可新建）
    ///
    /// 装箱在**这里**完成，调用方不必知道字段是 `Box`（理由见字段文档）。
    pub fn with_new_type(mut self, new_type: Option<AdrNewType>) -> Self {
        self.new_type = new_type.map(Box::new);
        self
    }

    /// 声明本节点的**契约**（子节点面 / 正文面，见 [`NodeContract`]）。
    ///
    /// 装箱在这里完成，调用方不必知道字段是 `Box`。空契约按「不挂」处理——
    /// 一个两面都空的 `contract` 只会让消费者多做一次无意义的判断。
    pub fn with_contract(mut self, contract: Option<NodeContract>) -> Self {
        self.contract = contract.filter(|c| !c.is_empty()).map(Box::new);
        self
    }

    pub fn with_status(mut self, status: impl Into<String>) -> Self {
        self.status = status.into();
        self
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// 写入一个场景扩展字段
    pub fn with_attribute(mut self, key: impl Into<String>, value: Value) -> Self {
        self.attributes.insert(key.into(), value);
        self
    }

    /// 声明本节点的图标（SVG 图元内容，不是图标名）
    ///
    /// 图标的**唯一 owner 是后端节点**：插件在 `PluginMeta.icon` 自报挂载点图标，
    /// provider 在这里为挂载点之下的子区段 / 树节点自报各自的图元。前端只做
    /// 剪枝与渲染，不再持有任何「名字 → 图」字典（见 `vdfsIcons.ts`）。
    /// 值与 `PluginMeta.icon` 走同一条白名单（前端再剪枝一次）。
    pub fn with_icon(mut self, svg_primitives: impl Into<String>) -> Self {
        self.attributes.insert(
            NODE_KEY_ICON.to_string(),
            Value::String(svg_primitives.into()),
        );
        self
    }

    /// 声明本节点的**场景语义**（「这是转写段」「这是收件箱」这类；见 [`NODE_KEY_SEG`]）
    ///
    /// 与 [`VdfsNode::kind`] 的分工是硬的：`kind` 只答**形态**（`file` / `dir`），
    /// 本方法答**是哪一类东西**。机制不读这个键——读它的是消费方
    /// （前端段发现、心跳认领），因此加一种场景不必改内核。
    pub fn with_seg(mut self, seg: impl Into<String>) -> Self {
        self.attributes
            .insert(NODE_KEY_SEG.to_string(), Value::String(seg.into()));
        self
    }

    /// 本节点自报的场景语义（未声明 ⇒ `None`）
    pub fn seg(&self) -> Option<&str> {
        self.attributes.get(NODE_KEY_SEG)?.as_str()
    }

    /// 声明本节点**不可删除**（单例资源：删了也没有意义）
    ///
    /// 只影响机制补的那一个删除动作（见 [`VdfsNode::deletable`]）：访问层不再
    /// 给可写节点补「删除」，前端便不会摆出一个点下去必然失败的按钮。
    pub fn undeletable(mut self) -> Self {
        self.deletable = false;
        self
    }

    /// 是否为目录形态（**机制判定只看访问位**，不看 [`VdfsNode::kind`]）
    pub fn is_dir(&self) -> bool {
        self.access.list
    }
    /// 生效的呈现扩展名：显式 `ext` 优先，否则由 `name` 的字面扩展名推导
    pub fn effective_ext(&self) -> Option<String> {
        self.ext
            .clone()
            .filter(|e| !e.trim().is_empty())
            .or_else(|| vdfs_derive_ext(&self.name))
    }
}

/// 由名字推导扩展名（`prompts/a.md` → `md`；无扩展名 → `None`）
pub fn vdfs_derive_ext(name: &str) -> Option<String> {
    let base = name.rsplit('/').next().unwrap_or(name);
    let (stem, ext) = base.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

// ==================== 列表条目 ====================

/// 列表条目 = **地址 + 节点**。
///
/// 这是列表响应里元素的形状（`vdfs.read`），
/// 也是「地址为什么不在 [`VdfsNode`] 里」的答案：地址属于**这一次列举**，不属于
/// 节点——同一个节点可以在不同列表里以不同地址出现（见 [`VdfsNode`] 的文档）。
///
/// ## 线格式：与「带 path 的节点」逐字节相同
///
/// `node` 是 `#[serde(flatten)]` 的，因此线上形状仍是 `{path, name, title, …}`——
/// 这一层拆分**不改变任何既有消费者读到的 JSON**。
///
/// ## 谁填 `path`
///
/// - **默认**：provider 不填，分发层按 `<父地址>/<name>` 回填（[`VdfsNode::name`]
///   就是父节点内的路径段，所以这条推导总是成立）；
/// - **例外**：地址不是那个形状时由 provider 自己填——设置页的条目指向插件自己
///   那份配置文档（`<目录名>/PLUGIN.yml`，落在另一个挂载点里），这是当前唯一的
///   实例，也是本字段必须存在（而不能由消费者自己拼）的理由。
///
/// 「留空」不等于「没有地址」：它表示「按推导填」，填这件事由分发层负责，provider
/// 不需要知道自己在树里的位置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VdfsItem {
    /// 条目地址（展示口径）；空 = 由分发层按 `<父地址>/<name>` 回填
    #[serde(default)]
    pub path: String,
    /// 节点自述（扁平展开到本条目上）
    #[serde(flatten)]
    pub node: VdfsNode,
}

impl VdfsItem {
    /// 一个还没有地址的条目（绝大多数 provider 用这个——地址由分发层推导）
    pub fn new(node: VdfsNode) -> Self {
        Self {
            path: String::new(),
            node,
        }
    }

    /// 显式给出地址（地址不是 `<父地址>/<name>` 时用）
    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = path.into();
        self
    }
}

impl From<VdfsNode> for VdfsItem {
    fn from(node: VdfsNode) -> Self {
        Self::new(node)
    }
}

/// serde 辅助：`false` 不序列化（保持线上形状与「缺省即 false」的字段兼容）
///
/// 用于 [`VdfsNode::hidden`] 与 `VdfsContent::create` 这类**绝大多数情况为
/// false** 的布尔位——省掉它们能让既有消费者的 JSON 形状一字不变。
pub(super) fn is_false(b: &bool) -> bool {
    !*b
}

/// serde 辅助：`true` 不序列化（缺省即 `true` 的字段保持线上形状不变）
pub(super) fn is_true(b: &bool) -> bool {
    *b
}
