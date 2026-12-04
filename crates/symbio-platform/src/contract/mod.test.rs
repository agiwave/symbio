//! 动作面的对账：**动作标识集合就是对外能力面**。
//!
//! 「地址 + 动作」协议把操作从 `VDFS_OPS` 常量表搬到契约层：带负载动作的标识在
//! 请求结构体的 `ActionRequest::ACTION_KEY` 上，无参动作只有各自模块的 `ACTION_KEY`。
//! 这里用一份清单钉住两者合起来的结果——加一个动作就是改一次对外能力，必须是有意
//! 的（协议操作表、LLM 工具清单、前端都要跟着动）。
//!
//! 本测试住在契约层而不是 `kernel::vdfs`：动作集合归契约层所有，内核不应反向依赖它。

use crate::contract::vdfs_delete;
use crate::contract::vdfs_export;
use crate::contract::vdfs_import;
use crate::contract::vdfs_list;
use crate::contract::vdfs_mkdir;
use crate::contract::vdfs_read;
use crate::contract::vdfs_stat;
use crate::contract::vdfs_test;
use crate::contract::vdfs_unwatch;
use crate::contract::vdfs_watch;
use crate::contract::vdfs_write;
use crate::kernel::plugin::ActionRequest;

/// 唯一接口的最小契约：**path 是独立参数**（route 先按 path、再按动作），
/// 载荷里**不含任何地址字段**。
///
/// 用清单钉住操作面：加一个动作必须是有意的（协议操作表、LLM 工具清单、前端都要跟着动）。
#[test]
fn action_key_set_is_the_operation_surface() {
    let keys = [
        vdfs_list::Request::ACTION_KEY,
        vdfs_stat::ACTION_KEY,
        vdfs_read::ACTION_KEY,
        vdfs_write::Request::ACTION_KEY,
        vdfs_delete::Request::ACTION_KEY,
        vdfs_mkdir::ACTION_KEY,
        vdfs_test::Request::ACTION_KEY,
        vdfs_import::Request::ACTION_KEY,
        vdfs_export::Request::ACTION_KEY,
        vdfs_watch::ACTION_KEY,
        vdfs_unwatch::ACTION_KEY,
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
            "vdfs.test",
            "vdfs.import",
            "vdfs.export",
            "vdfs.watch",
            "vdfs.unwatch",
        ],
        "操作面变化必须是有意的（无 move：移动由外层组合，不在本层）"
    );
}
