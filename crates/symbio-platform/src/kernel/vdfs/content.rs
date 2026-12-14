//! 节点写入载荷：正文、节点自身的可写属性、写意图。
//!
//! 名字沿用 `VdfsContent`（调用点太多，改名收益不抵改动量），但语义是
//! **写入载荷**而非「内容」：`create` 是写意图、`attrs` 是节点自身的属性，
//! 两者都不是正文。
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::node::{is_false, NodeAttrs};
use super::words::VDFS_KIND_DIR;

// ==================== 内容 ====================

/// 节点写入载荷：正文（文本或二进制，二者互斥）+ 自身可写属性 + 写意图。
///
/// **不带地址**：载荷总是「某个节点的」载荷，而那个节点由本次调用的 `path` 参数
/// 指认（route 的 `path` 参数）。读回来的正文里再写一遍请求地址，等于把
/// 调用方已经知道的东西回传——消费者要的是正文。
///
/// ## 三个部分分属节点 schema 的两个面 + 一个意图
///
/// | 字段 | 对应契约面 | 说明 |
/// |---|---|---|
/// | `text` / `b64` / `binary` / `mime` | `body` | 正文 |
/// | `attrs` | `own` | 节点自身的可写属性（`kind` / `ext` / `title` / `description`） |
/// | `create` | —（意图） | 目标不存在时怎么办 |
///
/// 读回来的载荷恒只有正文那一段：`attrs` 与 `create` 是**请求侧**概念。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsContent {
    /// 文本内容（`binary == false`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// base64 内容（`binary == true`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b64: Option<String>,
    /// 是否二进制
    #[serde(default)]
    pub binary: bool,
    /// 字节数
    #[serde(default)]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    /// **写意图**：允许创建缺失的节点（`vdfs.write` 的 `create` 位）。
    ///
    /// provider 据此区分「新建」与「覆盖」——规范 §5.3 的「新建」正是
    /// 「对目标地址的一次 `vdfs.write`（`create: true`）」，创建语义（生成
    /// 标识、校验归属……）由 provider 自持。读取结果恒为 `false`。
    ///
    /// ⚠️ 它只回答「目标不存在时怎么办」，**不改变内容的处理方式**：内容一律取自
    /// 本次写入（见 `contract::vdfs_write` 的 `create` 位一节）。唯一例外是内容为空
    /// ——那是「先建一个，随后再填」，由 provider 落最小合法内容。
    ///
    /// 具名目标 + 不存在：**写入型资源应就地创建**（「给了名字就写得进去」），
    /// 只有「更新既有对象的字段」型语义才报 `VdfsError::NotFound`。
    ///
    /// 写**目录自身**（无名字，见 `contract::vdfs_write`）时本字段是唯一判据：
    /// 那种写没有任何「已存在的目标」可覆盖，`false` 只能报错。
    #[serde(default, skip_serializing_if = "is_false")]
    pub create: bool,
    /// **自身可写属性**（契约 `own` 面的载荷）：`{"kind":"dir"}`、
    /// `{"ext":"md","title":"…"}` 这类。
    ///
    /// 是普通 JSON 对象而不是强类型字段，因为**契约要能描述它**——`kind` 只是
    /// `own.properties.kind` 的一个 enum 值，不是机制的特殊字段。要用强类型时
    /// 走 [`Self::node_attrs`]。
    ///
    /// **建目录就是「`kind = dir` + 无正文」**：它不需要一个独立动作，也不需要
    /// 一个专属字段。读取结果恒为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attrs: Option<Value>,
}

impl VdfsContent {
    /// 文本内容
    pub fn text(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            size: text.len() as u64,
            text: Some(text),
            ..Default::default()
        }
    }

    /// 二进制内容（base64）
    pub fn binary(b64: impl Into<String>, size: u64) -> Self {
        Self {
            b64: Some(b64.into()),
            binary: true,
            size,
            ..Default::default()
        }
    }

    pub fn with_mime(mut self, mime: impl Into<String>) -> Self {
        self.mime = Some(mime.into());
        self
    }

    /// 标记为「新建」写意图（允许创建缺失节点）
    pub fn with_create(mut self) -> Self {
        self.create = true;
        self
    }

    /// **建目录**的写入载荷：`kind = dir`、无正文、带 `create` 位。
    ///
    /// 这是 `vdfs.mkdir` 退场后的唯一形态——建目录与写正文是**同一个动作**的
    /// 两种载荷，区别只在 `own` 面的 `kind`。
    pub fn dir() -> Self {
        Self {
            attrs: Some(serde_json::json!({ "kind": VDFS_KIND_DIR })),
            create: true,
            ..Default::default()
        }
    }

    /// 自身可写属性的强类型视图（契约 `own` 面的载荷解析结果）
    pub fn node_attrs(&self) -> NodeAttrs {
        NodeAttrs::from_value(self.attrs.as_ref())
    }

    /// 是否一次**建目录**写入
    pub fn is_dir_write(&self) -> bool {
        self.node_attrs().is_dir()
    }

    /// 取文本视图（二进制返回 `None`）
    pub fn as_text(&self) -> Option<&str> {
        self.text.as_deref()
    }
}
