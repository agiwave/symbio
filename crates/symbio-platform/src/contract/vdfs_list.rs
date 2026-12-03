//! 列目录动作的请求契约（`vdfs.list`）。
//!
//! 地址不在这里——它是 [`Plugin::route`](crate::kernel::plugin::Plugin::route) 的
//! `path` 参数（子树内相对路径，`""` = 自身根）。载荷只回答「窗口怎么开」。
//!
//! ## 为什么字段与旧调用级参数袋同形
//!
//! `limit` / `before` / `with_hidden` 原是 `VdfsParams` 的三个键（调用级参数袋），
//! 现随「一动作一契约」落进请求形状：它们本来就是**这次 list 调用的操作负载**，
//! 不是调用方的上下文——塞参数袋是「地址+Action」协议成型前的权宜，契约把它们
//! 收回请求里。provider 不认的字段按缺省处理（全量 / 最新一页 / 不列隐藏），
//! 语义与参数袋时期完全一致。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;
use crate::kernel::vdfs::{VdfsItem, VdfsNode};
/// 列出 `path` 目录的直接子节点（`l` 位）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsListRequest {
    /// 有界列表：至多返回多少项（`None` = 全量，与加窗口之前完全一致）。
    ///
    /// 单位是**provider 自己定的**：会话清单按「会话条目」计，转写按**根节点**计
    /// （一个 Turn 及其全部子孙算一个，因此实际返回条数可能多于 `limit`）。
    #[serde(default)]
    pub limit: Option<u32>,
    /// 有界列表：游标（**地址**），返回它之前的一页（`None` = 最新的一页）。
    ///
    /// 游标是**地址**而不是页码：清单在两次请求之间会变（新增 / 删除 / 被顶到前面），
    /// 偏移量会重复或漏项，地址不会。
    #[serde(default)]
    pub before: Option<String>,
    /// 连 `hidden` 的子节点一起列出（缺省只列可见的）。
    ///
    /// 清单有两种读法：**导航**问「这里有什么可浏览的」（缺省，隐藏节点不出现），
    /// **发现**问「这一段叫什么名字」（按 `kind` 认段，只能从清单里认）。
    #[serde(default)]
    pub with_hidden: bool,
}

/// 动作标识（路由 path 之外的第二半）：`vdfs.list`。
pub const ACTION_VDFS_LIST: &str = "vdfs.list";

impl ActionRequest for VdfsListRequest {
    const ACTION_KEY: &'static str = ACTION_VDFS_LIST;
}

// ==================== 回包 ====================

/// 列目录回包（`list` / `root` 共用）：`node` 是目录自身的自述，`items` 是直接子项。
///
/// `items[].path` **恒留空**——地址是调用方自己的事（根到那里，就拼什么），
/// 回包不替调用方重述一遍（那既是冗余，也容易在「改名 / 移动」场景里漂移）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsListResponse {
    /// 列的是哪个地址（根为空串）。
    #[serde(default)]
    pub path: String,
    /// 目录节点的自述（`search` 位由服务端统一回答：多少条目起给检索入口）。
    pub node: VdfsNode,
    /// 直接子项（`path` 留空）。
    #[serde(default)]
    pub items: Vec<VdfsItem>,
}
