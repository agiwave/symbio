//! 节点动作的请求契约（`vdfs.action`）与 **provider 自持动词**的词表。
//!
//! 动作是**provider 自持的动词**（如 [`VDFS_ACTION_TEST`]「测试连接」），VDFS 只
//! 透传 `(地址, 动作标识, 载荷)`，**不解释语义**；未实现的动作返回
//! [`PluginError::NotFound`](crate::kernel::plugin::error::PluginError)，消费方据此
//! 不给出入口。地址不在这里——它是
//! [`Plugin::route`](crate::kernel::plugin::Plugin::route) 的 `path` 参数。
//!
//! 词表（[`VDFS_ACTION_TEST`] 等）住在契约层：它们是**线上字符串**，生产方
//! （前端动作入口、owner 插件的 detail 定义）与消费方（实现方插件的 route 动作臂）
//! 分处不同插件，各写一份拼写就会漂移——漂移的表现是用户点了按钮收到「动作不存在」。
//! 本模块是它们的**唯一住处**（迁自 `kernel::vdfs::words`：动作词表是插件间共享的
//! 词汇，不是内核机制读的语法）。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kernel::plugin::ActionRequest;

/// 对 `path` 节点执行**节点动作**（provider 自持的动词，VDFS 只透传）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsActionRequest {
    /// 动作标识（provider 自持；当前内置约定见本模块词表）
    pub action: String,
    /// 动作载荷（可选；宿主方言，VDFS 只透传）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

/// 动作标识：`vdfs.action`。
pub const ACTION_VDFS_ACTION: &str = "vdfs.action";

impl ActionRequest for VdfsActionRequest {
    const ACTION_KEY: &'static str = ACTION_VDFS_ACTION;
}

// ==================== 回包 ====================

/// 动作回包。`ok` / `message` 是**给用户看**的口径；`data` 是**机器读**的载荷，
/// 形状随动作而定（导出是 zip 的 `b64`、注册表是 `{"plugins": …}`、
/// 截断是被删条目的 id 列表）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsActionResult {
    /// 回的是哪个动作（与请求的 `action` 相同）。
    pub action: String,
    /// 动作是否成功。
    #[serde(default)]
    pub ok: bool,
    /// 给用户看的一句话结果（provider 用自己的语言说清楚发生了什么）。
    #[serde(default)]
    pub message: String,
    /// 机器读的载荷（形状随动作；无载荷动作为 `None`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

// ==================== 节点动作（约定） ====================

/// 节点动作标识：**连接测试**（`vdfs.action` 的 `action` 取值之一）。
///
/// 动作标识由 provider 自持，VDFS 只透传、不解释（与 `ext` 同构）。此处登记的
/// 是当前的内置约定：
///
/// - [`VDFS_ACTION_TEST`]「测试连接」——模型 / MCP 这类外部资源的连通性自检；
/// - [`VDFS_ACTION_EXPORT`]「导出」/ [`VDFS_ACTION_IMPORT`]「导入」——**一对逆向**
///   动作：导出把整目录资源打包成一个 zip 随
///   [`VdfsActionResult::data`](self::VdfsActionResult::data) 返回，
///   导入把这样一个 zip 的字节写进目标地址。两者都是 provider 自持的动词，
///   与写动作同走 `VdfsContent::b64` 二进制通道，区别只在「谁发起、对哪个地址」：
///   写是通用写入，导入是**本目录的一种操作**；
/// - [`VDFS_ACTION_TRUNCATE`] / [`VDFS_ACTION_CLEAR`]——列表类资源的**区间删除**：
///   前者删「该条及其之后」，后者清空整个列表。
///
/// ## 为什么「导入 / 导出」是动作而不是写 / 读
///
/// 它们是**整目录包**的搬运，不是某个节点内容的读写：导出的产物**不属于**被导出的
/// 目录（是它的快照），导入的输入也不属于目标目录（是别处的快照）。用读 / 写表达
/// 就得让「地址」同时承担「谁的内容」和「打包哪棵子树」两种含义；动作把这件事交给
/// provider 自己解释，VDFS 只透传。
///
/// 反过来说，**它们也不该在实现方上另立接口**：导入是一次「对某个地址做什么」的
/// 操作，与 [`VDFS_ACTION_TEST`] / [`VDFS_ACTION_EXPORT`] 同类——占的是详情页的
/// 一条动作，而不是核心 trait 的一个方法。
///
/// ## 为什么「截断 / 清空」是动作而不是删除
///
/// 删除的全局语义是「**这一个**节点没了」——它是**逐节点**的。拿它表达「删一个
/// 节点却删掉了它后面所有」会成为一条**没人能预期的默认行为**；而拿 `cascade: bool`
/// 之类的附加位区分，则让「是哪种删除」变成两个字段必须一起读。动作是 provider
/// 自持的动词，正好承载这类**集合操作**：VDFS 只透传，不解释。
///
/// ## 区间删除怎么通知消费端
///
/// **逐条**发移除帧——每条是「那个节点没了」的元数据（路径 + 状态，几十字节）。
/// 另一种形态是「列表目录整份重读」，但它会把**保留的**条目也重传一遍：对「删几条」
/// 这个动作，逐条通知是更便宜的。
///
/// 移除帧走 provider 自己的变更通道（与它的增 / 改变更同一条）：从机制看，被删的
/// 就是那一个条目——「删这一段」与「删这一个」在**单条**变更上完全同形，机制因此
/// 不需要认识「区间」这个概念。会话消息的落地形态见
/// `crates/symbio-plugin-agent/src/commands.rs::truncate_messages` / `clear_messages`（写语义域）。
///
/// 回执里的被删 id 列表（随 [`VdfsActionResult::data`](self::VdfsActionResult::data)）是**权威**列表：
/// 调用方据此幂等对齐本地视图，不依赖推送。
pub const VDFS_ACTION_TEST: &str = "test";
/// 节点动作标识：**导出**（打包下载；与 [`VDFS_ACTION_IMPORT`] 互为逆向）
pub const VDFS_ACTION_EXPORT: &str = "export";
/// 节点动作标识：**导入**（整包写入；与 [`VDFS_ACTION_EXPORT`] 互为逆向）。
///
/// 载荷是一个 zip 的字节（`VdfsContent::b64` 通道），provider 把它解释为
/// 「用这个包建出 / 覆盖本目录下的一份资源」——具体语义由 provider 自持。
/// 与写动作的区别见本模块「节点动作」一节的说明。
pub const VDFS_ACTION_IMPORT: &str = "import";
/// 节点动作标识：**截断**（列表资源：删除该条目**及其之后**的全部条目）。
///
/// 结果里带被删条目的 id 列表（随 `VdfsActionResult::data`）——消费方用它做
/// 幂等对齐：本地若因锚点缺失而删窄了，据权威列表补齐。
pub const VDFS_ACTION_TRUNCATE: &str = "truncate";
/// 节点动作标识：**清空**（列表资源：保留容器本身，清掉全部条目）
pub const VDFS_ACTION_CLEAR: &str = "clear";
/// 节点动作标识：**中止**（停止该节点正在进行的活动）。
///
/// 与「截断 / 清空」不同，它不是集合操作，而是**对一个进行中活动的控制**：
/// 会话的 `<aid>` 上它表示「中止正在跑的那一轮」。
///
/// ## 它作用的不是队列项
///
/// 有队列的资源（会话收件箱）上，「取消还没开始的」= 删那条队列项，
/// 「停止正在跑的」= 本动作。两者作用在两个不同的对象上，因此是两个动词，
/// 不合并成一个带开关的动词——合并之后「停了没有」取决于开关，机制就没法
/// 用地址回答「你停的是哪一个」。
pub const VDFS_ACTION_ABORT: &str = "abort";
/// 节点动作标识：**惰性重取骨架子树**（读操作，落在单条消息 `<aid>/message/<mid>` 上）。
///
/// 前端把一棵已完成的骨架折叠并**本地释放**其子节点后（`unloaded` 是纯前端标记，
/// 绝不写后端），需要展开时按 `mid` 向后端按需拉回那棵子树——本动作就是这条读出口。
/// 入参 `{ depth?: "1"|"all", since_seq?: i64 }`（缺省 `all`、不带 seq 过滤；
/// **非法值拒绝并报错码**，不静默按缺省处理），
/// 出参是子树节点的窄帧序列（随 [`VdfsActionResult::data`](self::VdfsActionResult::data)）。
///
/// 与 `truncate`/恢复同族：落点是**那条骨架消息自身**（「对这条消息做点什么」的
/// 地址就是它自己），只是它**只读**——不改存储，只回一段子树。
pub const VDFS_ACTION_EXPAND_SKELETON: &str = "expand_skeleton";

/// 节点动作标识：**切换到另一支候选答复**（写操作，落在当前那一支的 Turn 根上）。
///
/// 入参 `{ to: <同一组里另一支的根 id> }`（`meta.branch.candidates` 里的那一个——
/// 前端不认识组结构，它把后端交回来的 id 原样传回）。它落一条
/// `EVENT_SCOPE_BRANCH_SELECTED`，**不开轮**：这是它与恢复动词
/// （`retry_subtree` / `approve` / …）的分界——那些是「让这一轮接着走」，这一条只是
/// 「我刚读的是这一支」。
///
/// 落点仍是单条消息自身（与 `truncate` / 恢复同一个位置：「对这条消息做点什么」的
/// 地址就是它自己）。校验在写侧：`to` 必须是**这条消息所在分支组**的成员，否则
/// 报错误码——把一个外来 id 接进选择格，等于让任何人改写别人会话的当前视图。
pub const VDFS_ACTION_SWITCH_BRANCH: &str = "switch_branch";

/// 节点动作标识：**重试另一支**（写操作，落在那一支的轮锚——用户消息节点上）。
///
/// 入参无（`{}`）：动作自己从落点读出问题与旧支，不需要调用方再给一份内容。
/// 它落一条 `scope.branch{of, into}`（合并的目标事实：新旧两支并存、
/// 默认读新的一支）并由会话复开一轮，**不是**在这里重跑模型。
///
/// 与 [`VDFS_ACTION_SWITCH_BRANCH`] 是一对：那条只改读法、不开轮；这条开轮、
/// 不改任何既有节点。词形与 `ResumeAction` 的 snake_case 逐字相同（§4 的词表
/// 是一条，不另造名字）。
pub const VDFS_ACTION_RETRY_SUBTREE: &str = "retry_subtree";

/// 节点动作标识：**重试压缩**（写操作，落在失败的压缩节点上）。
///
/// 入参无（`{}`）。它落一条 `message.removed`（目标就是该节点），把失败产物从读面
/// 丢掉；压缩债源据此换一把带纪元的前缀指纹，不欠水位也重跑失败时那段切片。
/// 词形与 `ResumeAction` 的 snake_case 逐字相同（§4 的词表是一条）。
pub const VDFS_ACTION_RETRY_COMPACTION: &str = "retry_compaction";

// ==================== 插件容器的注册表动词 ====================
//
// 容器的根地址同时是两个视图的锚点：**资源树**（list 只给已挂载、且自己暴露了
// VDFS 的插件——那是「这里有哪些资源」）与**插件注册表**（`VDFS_ACTION_PLUGINS` 给
// 全部插件，含没有 VDFS 的与已停用的——那是「这个智能体由哪些插件组成」）。
//
// 两者刻意**不共用 list**：同一个地址在同一个操作上给两种答案，消费方就必须
// 先知道「我这次问的是哪个视图」才读得懂回包——那是把模式藏在参数里。注册表因此
// 是容器根的一个**自持动词**（动作的本来用途，见本模块「节点动作」一节）。

/// 节点动作标识：**列出插件注册表**（容器根的自持动词）。
///
/// 回包见 [`VdfsActionResult::data`](self::VdfsActionResult::data)：`{"plugins": [PluginEntry, …]}`。
pub const VDFS_ACTION_PLUGINS: &str = "plugins";
/// 节点动作标识：**启用**（把停用的插件恢复为已挂载）。
///
/// 作用于容器根下的**插件目录**（地址 = 插件名）。
pub const VDFS_ACTION_ENABLE: &str = "enable";
/// 节点动作标识：**停用**（插件连同配置与数据留在插件根，但不再挂载）。
///
/// 与 [`VDFS_ACTION_ENABLE`] 是一对：**都只作用于插件目录**，都不删除任何东西
/// （删除是删除动作的语义）。必需插件也允许停用——「不可删」不等于「不可关」。
pub const VDFS_ACTION_DISABLE: &str = "disable";

/// [`VDFS_ACTION_PLUGINS`] 回包 `data` 的字段名：`{"plugins": [PluginEntry, …]}`。
///
/// 与动作标识分开命名，是因为它们是**两件事**：动作标识是「问什么」，字段名是
/// 「答成什么形状」。消费方（插件管理插件）读的是后者，因此两者必须各自有名字——
/// 拿动作名当字段名用，改名时就会把回包形状一起改掉。
pub const VDFS_PLUGINS_FIELD: &str = "plugins";

/// [`VDFS_ACTION_ENABLE`] / [`VDFS_ACTION_DISABLE`] 载荷里的字段名：**插件名**。
///
/// 名字走载荷而不是路径，是因为注册表动词作用在「注册表里的某一项」上，而那一项在
/// 资源树里可能根本没有位置——停用的插件不在资源树里（见容器合成的
/// 「资源树与插件注册表：两个视图」）。调用方（插件管理插件）从条目的地址拿到名字，
/// 放进载荷里交回容器。
pub const VDFS_PLUGIN_NAME_FIELD: &str = "name";

/// 容器根上写动作（= **安装一个插件**）的载荷字段名：`{"provider": "web"}`。
///
/// 它是「安装表单」的字段名（`DetailField.key`），由插件管理插件构造、由容器读取。
/// 不加 `VDFS_` 前缀是刻意的：它属于**表单字段**词汇（与 `DetailField` 的其它 key
/// 同域），不是 VDFS 协议词——前端持有它也不会进入协议镜像守卫的比对范围
/// （那组只认 `VDFS_*`）。
pub const VDFS_PLUGIN_PROVIDER_FIELD: &str = "provider";
