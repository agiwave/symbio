//! model 插件自持的动作：保存 Provider 配置、设为默认。
//!
//! 这两个动词只作用于 model 自己的资源，不属于跨插件契约；连接测试是共享的
//! `vdfs.test`，仍住平台契约层。每个动作独立拥有 `ACTION_KEY`，线上分发按标识
//! 直接命中。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use symbio_plugin_api::ActionRequest;

macro_rules! model_action {
    ($module:ident, $key:literal) => {
        pub mod $module {
            use super::*;

            /// 动作标识（也是 ctx 载荷桶键）。
            pub const ACTION_KEY: &str = $key;

            #[derive(Debug, Clone, Default, Serialize, Deserialize)]
            pub struct Request {
                /// 动作载荷（形状由动作自持）。
                #[serde(default, skip_serializing_if = "Option::is_none")]
                pub payload: Option<Value>,
            }

            impl ActionRequest for Request {
                const ACTION_KEY: &'static str = ACTION_KEY;
            }
        }
    };
}

/// 无载荷动作：地址已经给出落点，调用方不传 Request 类型。
macro_rules! model_simple_action {
    ($module:ident, $key:literal) => {
        pub mod $module {
            /// 动作标识（也是 ctx 载荷桶键）。
            pub const ACTION_KEY: &str = $key;
        }
    };
}

model_action!(save, "save");

/// 动作：把某个 Provider 设为默认（无载荷，落点由地址给出）。
pub mod set_default {
    /// 动作标识（也是 ctx 载荷桶键）。
    pub const ACTION_KEY: &str = "model.set_default";
}

// 动作：下载本地模型文件（载荷可覆盖 `local_model_url`）。
model_action!(download, "model.download");
// 动作：删除本插件目录内的本地模型文件，并清空文件字段。
model_simple_action!(delete_file, "model.delete_file");
// 动作：加载本地模型（由 model 驱动 engine 启动）。
model_simple_action!(load, "model.load");
// 动作：卸载本地模型（由 model 驱动 engine 停止）。
model_simple_action!(unload, "model.unload");
