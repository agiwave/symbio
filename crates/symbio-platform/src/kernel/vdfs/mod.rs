//! VDFS 的**领域层**：域类型（词表 / 访问位 / 节点 / 变更 / 内容 / 错误 / 路径代数）。
//!
//! 「地址 + 动作」的请求契约住 `crate::contract::vdfs_*`（一动作一契约，经门面
//! 转出）；宿主侧的桥（错误翻译、变更广播）与当前父地址机制留在
//! `crate::sdk::vdfs::{host, address, action}`。

mod access;
mod change;
mod content;
mod error;
mod node;
mod path;
mod words;

// ---- 纯接口：词表常量 ----
// 动作标识迁住各自的动作模块（`crate::contract::vdfs_test` 等）。
pub use words::{
    VDFS_EXT_FORM, VDFS_EXT_READING, VDFS_EXT_ZIP, VDFS_KIND_DIR, VDFS_STATUS_ACTIVE,
    VDFS_STATUS_DISABLED, VDFS_STATUS_FAILED, VDFS_STATUS_NONE, VDFS_STATUS_UNKNOWN,
    VDFS_STATUS_WORKING,
};
// ---- 纯接口：域类型 ----
pub use access::VdfsAccess;
pub use change::VdfsChange;
pub use content::VdfsContent;
pub use error::{VdfsError, VdfsFieldError, VdfsResult, VdfsValidationError};
pub use node::{
    vdfs_derive_ext, AdrNewType, ContractFace, NodeAttrs, NodeContract, SchemaRef, VdfsItem,
    VdfsNode, NODE_KEY_ICON, NODE_KEY_SEG,
};
pub use path::{
    strip_vap_scheme, vdfs_has_alternate_data_stream, vdfs_has_parent_segment, vdfs_normalize_path,
    vdfs_path_within, vdfs_resolve_path, VAP_SCHEME,
};
pub(crate) use path::{vdfs_join_path, vdfs_scheme_prefix_len};

#[cfg(test)]
mod tests;
