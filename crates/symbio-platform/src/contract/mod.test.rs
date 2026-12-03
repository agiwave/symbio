//! 动作面的对账：**动作标识集合就是对外能力面**。
//!
//! 「地址 + 动作」协议把操作从 `VDFS_OPS` 常量表搬到契约层：带负载动作的标识在
//! 请求结构体的 `ActionRequest::ACTION_KEY` 上，无参动作只有 `ACTION_VDFS_*` 常量。
//! 这里用一份清单钉住两者合起来的结果——加一个动作就是改一次对外能力，必须是有意
//! 的（协议操作表、LLM 工具清单、前端都要跟着动）。
//!
//! 本测试住在契约层而不是 `kernel::vdfs`：动作集合归契约层所有，内核不应反向依赖它。

use super::vdfs_action::VdfsActionRequest;
use super::vdfs_delete::VdfsDeleteRequest;
use super::vdfs_list::VdfsListRequest;
use super::vdfs_write::VdfsWriteRequest;
use super::{
    ACTION_VDFS_MKDIR, ACTION_VDFS_READ, ACTION_VDFS_STAT, ACTION_VDFS_UNWATCH, ACTION_VDFS_WATCH,
};
use crate::kernel::plugin::ActionRequest;

/// 唯一接口的最小契约：**path 是独立参数**（route 先按 path、再按动作），
/// 载荷里**不含任何地址字段**。
///
/// 用清单钉住操作面：加一个动作必须是有意的（协议操作表、LLM 工具清单、前端都要跟着动）。
#[test]
fn action_key_set_is_the_operation_surface() {
    let keys = [
        VdfsListRequest::ACTION_KEY,
        ACTION_VDFS_STAT,
        ACTION_VDFS_READ,
        VdfsWriteRequest::ACTION_KEY,
        VdfsDeleteRequest::ACTION_KEY,
        ACTION_VDFS_MKDIR,
        VdfsActionRequest::ACTION_KEY,
        ACTION_VDFS_WATCH,
        ACTION_VDFS_UNWATCH,
    ];
    assert_eq!(
        keys,
        [
            "vdfs.list",
            "vdfs.stat",
            "vdfs.read",
            "vdfs.write",
            "vdfs.delete",
            "vdfs.mkdir",
            "vdfs.action",
            "vdfs.watch",
            "vdfs.unwatch",
        ],
        "操作面变化必须是有意的（无 move：移动由外层组合，不在本层）"
    );
}
