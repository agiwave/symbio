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
/// [`Response::name`](self::Response::name) 里交回
/// （那是使用方拿到新名字的**唯一**途径；漏填等于新建之后找不到新节点）。
///
/// [`VdfsContent::create`] 是**使用方的写意图**（不存在时怎么办）：具名节点缺省
/// **就地创建**——配置型资源的地址就是它的身份（`model` / `mcp` / `skill` 皆如此），
/// 只有「更新既有对象的字段」型语义才报错。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    /// 写入的内容体（文本 / 二进制互斥；`create` 位是写意图）
    #[serde(default)]
    pub content: VdfsContent,
}

/// 动作：写入 `path` 节点（`w` 位）。
///
/// `content.attrs.kind = "dir"` 时是**建目录**（无正文）——建目录不是独立动作，
/// 它是同一能力的一种载荷，因此共用这条校验、这份变更广播与这个审批目标。
pub const ACTION_KEY: &str = "vdfs.write";

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}

// ==================== 回包 ====================

/// 写回包。`adr` 是写入节点的完整可路由地址：写目录自身时由 VDFS 访问层把
/// 请求目录与 provider 生成名合成为地址，具名写入时回显请求目标。调用方保存
/// `adr` 并用于后续读取、动作和授权，不从 `name` 拼资源地址。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Response {
    /// 新建（写目录自身）时 provider 生成的节点名；只用于展示与诊断。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 写入节点的完整地址；内部 provider 直调未经 VDFS 访问层时可为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adr: Option<String>,
    /// 是否为新建（而非覆盖既有节点）。
    #[serde(default)]
    pub created: bool,
}
