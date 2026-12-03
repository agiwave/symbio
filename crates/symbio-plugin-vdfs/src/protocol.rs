//! VDFS 线上形状 —— 组合操作的响应类型（插件侧唯一消费）
//!
//! ## 与契约层的分工
//!
//! **请求**形状全部在契约层（`symbio_platform::contract::vdfs_*`，经门面转出）：
//! 一动作一契约，地址是 route 的 `path` 参数不进载荷。本文件只剩**响应**形状：
//!
//! - [`vdfs_list::Response`]（list / root 的响应）归内核 `symbio_plugin_api::vdfs`
//!   ——它有两个 Rust 侧消费方（本插件构造、`agent` 读 `path`），属于领域；
//! - [`VdfsTreeResponse`] / [`VdfsEditResponse`] / [`VdfsSearchResult`] 是
//!   **访问层组合操作**（tree / edit / search）的回包：它们不属于任何 owner
//!   插件、也不进契约层（只有 vdfs 插件自己生产与消费），住本文件。
//!
//! 原子动作的响应形状（stat → `VdfsNode`、list → `Vec<VdfsItem>`、read →
//! `VdfsContent`、write → `vdfs_write::Response`、action → `vdfs_action::Response`、
//! delete / mkdir / watch / unwatch → 空载荷）由各实现方经
//! `symbio_plugin_api::respond` 装配，本文件不再复制。

use serde::{Deserialize, Serialize};
use symbio_plugin_api::VdfsItem;

// `vdfs/list` 与 `vdfs/root` 的响应形状定义在 `symbio_plugin_api::vdfs`（`vdfs_list::Response`）：
// 它有两个 Rust 侧消费方（本插件构造、`agent` 读 `path`），按 E-009 后者不能
// `use symbio_plugin_vdfs` 该类型属于领域而不是某个插件——访问层直接从门面取用。

/// `vdfs.tree` 响应（**扁平**条目列表——层级由每个条目的 `path` 表达）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsTreeResponse {
    /// 子条目（扁平；`path` 是各自的全路径，据此还原层级）
    #[serde(default)]
    pub nodes: Vec<VdfsItem>,
    /// 是否因深度 / 数量上限被截断
    #[serde(default)]
    pub truncated: bool,
    /// 因**配额耗尽**而没能展开的目录（截断时才非空）。
    ///
    /// 为什么必须回这一份：`d781a6c7` 号会话里，一次递归树调用的 500 个
    /// 配额被 `.workbuddy-ai`(180) + `.git`(73) + `.symbio`(60) 吃掉大半，`docs/adr`
    /// 只剩一个目录节点——那 63 个 ADR 一个都没有，而回执**只说 `truncated: true`，
    /// 没说缺了什么**。于是模型开始**猜** ADR 编号（`../../../../docs/003-design/014-单环一表.md` …一路猜到 doc-link-allow D-010: 同行反引号路径是历史叙述——记录 d781a6c7 会话里模型实际猜过的编号（仓库只到，该文件当时不存在），非入链。
    /// `.md`），逐个用 shell 试，132 次全是「系统找不到指定的文件」，会话跑
    /// 188 秒 181 次工具调用后被用户中止，**最终零产出**。
    ///
    ///
    /// 教训是通用的：**只声明「被截断了」而不说「缺了哪部分」，等于把补全工作交给
    /// 猜**。截断必须自带续查地址，消费者不必发挥想象力。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<String>,
    /// 自解释说明（截断时给出规模 + 续查指引；不截断时为空）。
    ///
    /// 与 `vdfs_search` 的 `message` 同款——那个回执会写「[结果已截断：显示前 1000 个
    /// 匹配]」，tree 此前什么都不写，于是同样的截断在 tree 上无声、在 search 上有声。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

impl VdfsTreeResponse {
    /// 收尾构造——**文案口径只有这一处**。
    ///
    /// 递归 BFS 只保留在宿主协议的 tree handler；LLM 工具面已移除树工具，
    /// 截断后的续查统一推荐逐目录 `vdfs_list`，不再推荐模型递归展开子树。
    pub fn finish(
        nodes: Vec<VdfsItem>,
        truncated: bool,
        pending: Vec<String>,
        count_limit: usize,
        root: &str,
    ) -> Self {
        let message = if !truncated {
            String::new()
        } else {
            format!(
                "[树已截断：本次最多返回 {count_limit} 个节点，部分目录未展开或只列了一部分]\n\
                 未展开的目录列在 `pending` 字段里——请对它们逐个 `vdfs_list` 来补全。\n\
                 **不要凭这份输出推断里面有哪些文件名**：本次 {root} 的结果不完整，\n\
                 照编号或名字猜子路径必然出错。"
            )
        };
        Self {
            nodes,
            truncated,
            pending,
            message,
        }
    }
}

/// `vdfs.edit` 响应 —— 编辑是**访问层的组合操作**（read → 精确替换 → write），
/// **不属于 owner 插件的动作**（owner 只出原子动作，组合逻辑只写一次）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsEditResponse {
    /// 实际替换次数（0 = 内容已为最新，无需修改）
    #[serde(default)]
    pub replaced: usize,
    /// 人类可读说明（成功 / 跳过原因）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `vdfs.search` 响应 —— 搜索是**访问层的组合操作**（递归 list + glob 过滤），
/// **不属于 owner 插件的动作**；owner 的安全规则（白名单等）经 list 自动生效。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VdfsSearchResult {
    pub results: Vec<String>,
    /// 是否因数量上限被截断
    #[serde(default)]
    pub truncated: bool,
}

#[cfg(test)]
#[path = "protocol.test.rs"]
mod tests;
