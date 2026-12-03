//! 列容器根挂载点动作的标识（`vdfs.root`）。
//!
//! 无参动作只有地址，没有请求形状：调用方只把 [`ACTION_KEY`] 写进标记桶，回包复用
//! [`vdfs_list::Response`](crate::contract::vdfs_list::Response)（`path` 就是根地址，
//! 由宿主填它自己挂的那个名字）。

/// 动作：列容器根的挂载点。
pub const ACTION_KEY: &str = "vdfs.root";
