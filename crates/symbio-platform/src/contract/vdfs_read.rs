//! 读节点动作的请求契约（`vdfs.read`）——**一次调用给齐三面**。
//!
//! ## 为什么读只有一个动作
//!
//! 模型拿到一个地址时并不知道它是「像文档一样有正文」还是「像目录一样有子项」。
//! 分成 `stat` / `list` / `read` 三个动作时它只能先猜一次、错了再换一个——这是
//! 每读一个陌生地址**平均两次往返**的来源。三面由一次调用按访问位给出，猜这一步
//! 就不存在了。
//!
//! ## 三面
//!
//! | 面 | 来自 | 对应访问位 | 缺省 |
//! |---|---|---|---|
//! | [`Face::Node`] | 节点自述 | 无（恒给） | 恒给 |
//! | [`Face::Children`] | 目录的直接子项 | `l` | 有 `l` 位就给 |
//! | [`Face::Body`] | 叶子正文 | `r` | 有 `r` 位就给 |
//!
//! [`Request::parts`] 是**收窄**，不是必填：最常见的两种意图（「看看这里有什么」
//! 「读这段内容」）都靠缺省规则零参数完成。
//!
//! ## 两面各自带自己的回执
//!
//! `children` 有「被窗口截断、还有下一页」，`body` 有「响应体被上限截断」。两者
//! 都叫 `truncated` 但**不是一件事**——平铺在回包顶层会让前端拿到一个 `true`
//! 却不知道该翻页还是该认命。所以各住各的槽（[`Children`] / [`Body`]）。

use serde::{Deserialize, Serialize};
use std::future::Future;

use crate::kernel::plugin::ActionRequest;
use crate::kernel::vdfs::{VdfsAccess, VdfsContent, VdfsItem, VdfsNode, VdfsResult};

/// 一次读能给的三样东西。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Face {
    /// 节点自述：名字 / 类型 / 访问位 / 大小 / 时间 / 契约
    Node,
    /// 目录的直接子项
    Children,
    /// 叶子的正文
    Body,
}

/// 读 `path` 节点。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    /// 只要这几面（`None` = 按访问位给齐）。
    ///
    /// `parts` 只能**收窄**，不能发明：点名一个这个节点给不出的面不会报错，那一面
    /// 就是不给（回包里没有它的槽）。这比报错更有用——模型点错面时仍然拿到了
    /// `node` 自述（`access` 就写在那儿），一次往返就把「这个地址是什么形状」答完了；
    /// 而报错会把 `node` 一起收走，等于罚它再问一次。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parts: Option<Vec<Face>>,
    /// `children` 面的窗口：至多返回多少项（`None` = 全量）。
    ///
    /// 单位是**provider 自己定的**：智能体清单按「智能体条目」计，转写按**根节点**计
    /// （一个 Turn 及其全部子孙算一个，因此实际返回条数可能多于 `limit`）。
    #[serde(default)]
    pub limit: Option<u32>,
    /// `children` 面的游标（**地址**），返回它之前的一页（`None` = 最新一页）。
    ///
    /// 游标是地址而不是页码：清单在两次请求之间会变（新增 / 删除 / 被顶到前面），
    /// 偏移量会重复或漏项，地址不会。
    #[serde(default)]
    pub before: Option<String>,
    /// `children` 面连 `hidden` 的子节点一起列（缺省只列可见的）。
    ///
    /// 清单有两种读法：**导航**问「这里有什么可浏览的」（缺省），**发现**问
    /// 「这一段叫什么名字」（按 `kind` 认段，只能从清单里认）。
    #[serde(default)]
    pub with_hidden: bool,
}

/// 动作：读取 `path` 节点（`r` / `l` 位各对应一面）。
pub const ACTION_KEY: &str = "vdfs.read";

impl ActionRequest for Request {
    const ACTION_KEY: &'static str = ACTION_KEY;
}

impl Request {
    /// 只要**自述**面：「这个地址是什么」。
    ///
    /// 三个 `*_only` 是 `parts` 的三种常见用法，写在契约上是为了让调用方不必
    /// 手拼 `parts: Some(vec![..])`——拼错面名是编译期发现不了的。
    pub fn node_only() -> Self {
        Self {
            parts: Some(vec![Face::Node]),
            ..Default::default()
        }
    }

    /// 只要**子项**面：「这里有什么」。
    pub fn children_only() -> Self {
        Self {
            parts: Some(vec![Face::Children]),
            ..Default::default()
        }
    }

    /// 只要**正文**面：「读这段内容」。
    pub fn body_only() -> Self {
        Self {
            parts: Some(vec![Face::Body]),
            ..Default::default()
        }
    }

    /// 这一面要不要给。
    ///
    /// **规则只写在这里**：provider 只交出自己的能力位（[`VdfsAccess`]），不各自
    /// 写一遍「我能不能给」。否则十几个 provider 各写一份，漂移是迟早的事。
    ///
    /// 访问位是硬约束，`parts` 是软收窄：两者取交集。`node` 面没有访问位，恒给。
    pub fn wants(&self, face: Face, caps: VdfsAccess) -> bool {
        let allowed = match face {
            Face::Node => true,
            Face::Children => caps.list,
            Face::Body => caps.read,
        };
        allowed
            && match &self.parts {
                Some(list) => list.contains(&face),
                None => true,
            }
    }
}

// ==================== 回包 ====================

/// 读回包：`node` 恒有，另两槽 `None` 表示「没要」。
///
/// `children.items[].path` **恒留空**——地址是调用方自己的事（根到那里，就拼什么），
/// 回包不替调用方重述一遍（那既是冗余，也容易在「改名 / 移动」场景里漂移）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Response {
    /// 读的是哪个地址（根为空串）。
    #[serde(default)]
    pub path: String,
    /// 节点自述。
    pub node: VdfsNode,
    /// 子项面：`None` = 没要（不是「要了但是空」）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children: Option<Children>,
    /// 正文面：`None` = 没要。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Body>,
}

impl Response {
    /// 只带自述的回包（各面由调用方按需填）。
    pub fn at(path: impl Into<String>, node: VdfsNode) -> Self {
        Self {
            path: path.into(),
            node,
            children: None,
            body: None,
        }
    }

    /// 按请求补齐 `children` 面：访问位与 `parts` 的裁决只住在 [`Request::wants`]。
    ///
    /// 来源闭包**惰性执行**：不要这一面时不读列表、也不付 IO。provider 只交出来源
    /// （子项或带分页信息的 [`Children`]），不再各自重复「判 wants——填槽」的骨架。
    pub async fn with_children<F, Fut, T>(mut self, req: &Request, source: F) -> VdfsResult<Self>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = VdfsResult<T>>,
        T: Into<Children>,
    {
        if req.wants(Face::Children, self.node.access) {
            self.children = Some(source().await?.into());
        }
        Ok(self)
    }

    /// 按请求补齐 `body` 面。惰性规则与 [`Self::with_children`] 相同。
    pub async fn with_body<F, Fut, T>(mut self, req: &Request, source: F) -> VdfsResult<Self>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = VdfsResult<T>>,
        T: Into<Body>,
    {
        if req.wants(Face::Body, self.node.access) {
            self.body = Some(source().await?.into());
        }
        Ok(self)
    }
}

/// `children` 面：直接子项 + **它自己的**回执。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Children {
    /// 直接子项（`path` 留空）。
    #[serde(default)]
    pub items: Vec<VdfsItem>,
    /// 被**窗口**截断（还有下一页）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// 下一页游标（地址）。`truncated` 为真时给出。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

impl Children {
    /// 一页子项（不截断）
    pub fn of(items: Vec<VdfsItem>) -> Self {
        Self {
            items,
            truncated: false,
            next: None,
        }
    }
}

impl From<Vec<VdfsItem>> for Children {
    fn from(items: Vec<VdfsItem>) -> Self {
        Self::of(items)
    }
}

/// `body` 面：正文 + **它自己的**回执。
///
/// 本地分支只填 `content`；网络分支多三格（HTTP 状态 / 内容类型 / 响应体截断）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Body {
    /// 正文
    pub content: VdfsContent,
    /// 网络读的 HTTP 状态（本地分支没有这一格）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// 网络读的内容类型
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// 响应体被**上限**截断——与 [`Children::truncated`]（窗口截断）不是一件事。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
}

impl Body {
    /// 本地正文
    pub fn of(content: VdfsContent) -> Self {
        Self {
            content,
            ..Default::default()
        }
    }
}

impl From<VdfsContent> for Body {
    fn from(content: VdfsContent) -> Self {
        Self::of(content)
    }
}
