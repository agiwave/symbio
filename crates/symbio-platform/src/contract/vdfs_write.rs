//! 写入动作的请求契约（`vdfs.write`）。
//!
//! 地址不在这里——它是 [`Plugin::route`](crate::kernel::plugin::Plugin::route) 的
//! `path` 参数。旧线上信封的 `text` / `b64` / `create` 三字段是 `VdfsContent` 的
//! **展开形态**，契约收拢回内容体本身：写意图（`create`）与正文（文本 / 二进制
//! 互斥）是一个概念的两半，拆平在信封上会让「内容」在两个类型间漂移。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;
use crate::kernel::vdfs::VdfsContent;

/// 写入 `path` 节点——**实现方在此完成全部校验**（必填 / 范围 / 格式，失败返回
/// [`PluginError::Invalid`](crate::kernel::plugin::error::PluginError)）。
///
/// `path` 可指向**具名节点**，也可指向**目录自身**（`""` = 根）——后者是「新建」
/// 的机制形态：使用方只说建在哪个目录，名字由 provider 生成并在
/// [`VdfsWriteResponse::name`](self::VdfsWriteResponse::name) 里交回
/// （那是使用方拿到新名字的**唯一**途径；漏填等于新建之后找不到新节点）。
///
/// [`VdfsContent::create`] 是**使用方的写意图**（不存在时怎么办）：具名节点缺省
/// **就地创建**——配置型资源的地址就是它的身份（`model` / `mcp` / `skill` 皆如此），
/// 只有「更新既有对象的字段」型语义才报错。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsWriteRequest {
    /// 写入的内容体（文本 / 二进制互斥；`create` 位是写意图）
    #[serde(default)]
    pub content: VdfsContent,
}

/// 动作标识：`vdfs.write`。
pub const ACTION_VDFS_WRITE: &str = "vdfs.write";

impl ActionRequest for VdfsWriteRequest {
    const ACTION_KEY: &'static str = ACTION_VDFS_WRITE;
}

// ==================== 回包 ====================

/// 写回包。`name` 是使用方拿到新节点名字的**唯一**途径：写目录自身（`""` = 根）
/// 的「新建」由 provider 生成名字并在这里交回（漏填等于新建之后找不到新节点）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsWriteResponse {
    /// 新建（写目录自身）时：provider 生成的节点名；覆盖既有节点为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 是否为新建（而非覆盖既有节点）。
    #[serde(default)]
    pub created: bool,
}
