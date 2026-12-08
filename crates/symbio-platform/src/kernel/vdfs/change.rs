//! 变更通知：VdfsChange 信封与 event_bus 总线帧的唯一解包入口。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

// ==================== 变更通知 ====================
//
// ## 信封**没有操作枚举**：`{path, data?}`，语义全在 `data` 的字段上
//
// 信封只回答「**哪条路径、带来了什么**」：`data` 是该路径的**业务载荷**——
// 路径是消息项（`<id>/message/<mid>`）时它是 `ChatNode`（`delta` 有 ⇒ 尾部追加、
// `content` 有 ⇒ 整条替换、`status = removed` ⇒ 就地移除，语义由字段本身给出，
// 不从类型反推）；路径是智能体叶子且带视图时它是 `VdfsNode`（全量节点视图，幂等）。
// `data` 缺失 = 「变了，但本变更不携带载荷」——消费端按需回读；对**资源域**的
// 删除而言这是**唯一**表达（删掉的节点没有视图可带），回读 `NotFound` 即删除。
//
// 判据不变：**一个载荷字段必须有生产性生产者**，否则它不是词汇的一部分。
//
// | `data` 形状 | 生产者 |
// |---|---|
// | 缺失 | 全部 provider 的资源信号（`grep -rn "VdfsChange::bare("`） |
// | `ChatNode`（含 `delta`） | 消息域——`agent/transcript.rs` 的 `Transcript::apply` |
// | `VdfsNode` | 智能体运行态——`Transcript::emit_agent_state` |
//
// ## 为什么没有操作枚举
//
// 形状收敛到 `{path, data?}` 的取舍：「资源层面发生了什么」与 `data`
// 描述的「业务数据变成了什么」是同一件事的两种说法，而消费端真正消费的只有后者——
// 保留前者只会让每个消费端都背上一次「枚举 → 分派」的翻译。删除的表达力由此让位给
// 「载荷缺失 + 回读 `NotFound`」，消息的删除由 `ChatNode.status = removed` 承载
// （消息词汇本就有它）。

/// 数据变更事件（**provider 视角**）。
///
/// **不含挂载名**——provider 不知道自己被挂在哪里（见模块文档）。`path` 是该
/// provider 子树内的**相对路径**，与其 `list` / `stat` 等的路径坐标系一致；
/// 使用方（分发层）投递时补上挂载名、拼成全路径后转发给消费者。
///
/// ## 形状：`path` + 可选 `data`
///
/// `data` 是**业务载荷**：消息项上是 `ChatNode`（字段语义见模块文档的词汇表），
/// 智能体叶子的运行态上是 `VdfsNode`。**缺失 = 无载荷**——不是一种「类型」，而是
/// 「本次变更不带业务数据」：消费端按需回读（幂等），回读 `NotFound` 即删除。
///
/// ## 为什么信封是**不透明**的 `Value` 而不是枚举
///
/// 信封跨插件边界转发（`map_paths` 补挂载名后原样投递），它**不解释**载荷——
/// 「这是消息还是智能体节点」由**路径**回答，由最终消费端按自己的词汇解释。
/// 在信封上建 `enum { Node(..), Message(..) }` 等于让机制层认识所有业务形状，
/// 每新增一种可推送载荷都要改它——那正是「会话特化机制」换了个方向复活。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VdfsChange {
    /// 变更节点在本 provider 子树内的相对路径
    pub path: String,
    /// 业务载荷（`ChatNode` / `VdfsNode` 的 JSON）；缺失 = 无载荷（回读收敛）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl VdfsChange {
    /// 一条**无载荷**变更：「这条路径变了」，内容一概回读。
    ///
    /// 资源域的绝大多数变更长这样——provider 只知道「变了」（配置写入了、
    /// 目录建了、节点删了），手头没有（也不该现造）一份业务视图。
    pub fn bare(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            data: None,
        }
    }

    /// 一条**带业务载荷**的变更：`data` 是该路径当前的业务数据
    /// （消息帧 / 节点视图，由**生产者**按自己的词汇序列化）。
    ///
    /// 与 [`Self::bare`] 分开，是为了让「绝大多数变更不携带载荷」这件事在
    /// 调用点上一眼可见：带载荷是一个**显式动作**，不是默认行为。
    pub fn with_data(path: impl Into<String>, data: impl serde::Serialize) -> Self {
        Self {
            path: path.into(),
            data: Some(serde_json::to_value(data).unwrap_or(Value::Null)),
        }
    }

    /// 用 `f` 重写事件里的路径。
    ///
    /// 使用方（分发层）补挂载前缀时调用它——**而不是逐字段重建** `VdfsChange`：
    /// 逐字段重建会在新增字段时被漏掉（新字段静默丢在转发层，且没有任何编译
    /// 错误提示）。把「路径都要翻译」收进一个函数，漏翻译在结构上不可能发生。
    ///
    /// 目前只有 `path` 一个**路径型**字段（`data` 是载荷，不需要翻译）——保留
    /// 这个函数正是为了让那句话继续成立。
    pub fn map_paths(mut self, f: impl Fn(&str) -> String) -> Self {
        self.path = f(&self.path);
        self
    }
}

// ==================== 变更回调 ====================

/// 变更投递器：宿主在 `watch` 期间注入，provider 检测到变化时调用。
///
/// 回调必须是**同步且非阻塞**的（宿主内部做派发）；provider 不得在其中做 IO。
pub type VdfsChangeSink = Arc<dyn Fn(VdfsChange) + Send + Sync>;

// ==================== watch sink 的 ctx 键 ====================
//
// 键与值同住（先例：`EVENT_SINK` 住 `kernel::exec`）：值类型 [`VdfsChangeSink`]
// 属本域，键就落这里。watch 动作（契约层 `vdfs_watch::ACTION_KEY`）的 sink 不走
// 线上载荷——它是进程内闭包——随 **ctx 键**逐层下传：访问层构造 sink 写入，
// 容器转发 watch 时包一层补挂载名后覆盖，资源域实现从 ctx 读出投递。

/// watch 动作的**变更投递出口** Key。
///
/// 与 [`crate::kernel::exec::EVENT_SINK`] 同款的三条性质：
///
/// - **缺席即静默**：不带 sink 的 watch 调用（没有编排方）收到请求后无处投递，
///   但订阅本身可以成立（订阅表照记）——不必为「有没有出口」造第二条调用路径；
/// - **进程内专用**（`WIRE = false`）：闭包无字符串形态，`parse` 恒 `None`；
/// - **随转发改写**：容器把 watch 转进子树时包一层「补挂载名」的 sink 覆盖本键，
///   资源域拿到的是**已翻译过坐标系**的出口，不必知道自己挂在哪。
pub struct VdfsSinkKey;
impl super::super::keys::SymbioKey for VdfsSinkKey {
    type Value = VdfsChangeSink;
    /// 进程内专用：闭包，无字符串 / JSON 形态
    const WIRE: bool = false;
    fn name(&self) -> &'static str {
        "vdfs_sink"
    }
    fn parse(&self, _s: &str) -> Option<Self::Value> {
        None
    }
    fn format(&self, _v: &Self::Value) -> String {
        "vdfs_sink".to_string()
    }
}
pub const VDFS_SINK: VdfsSinkKey = VdfsSinkKey;
