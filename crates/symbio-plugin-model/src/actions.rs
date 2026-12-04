//! model 插件自持的动作：保存 Provider 配置、设为默认。
//!
//! 这两个动词只作用于 model 自己的资源，不属于跨插件契约；连接测试是共享的
//! `vdfs.test`，仍住平台契约层。每个动作独立拥有 `ACTION_KEY`，不再走
//! 通用 `vdfs.action` 信封。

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

model_action!(save, "model.save");

/// 动作：把某个 Provider 设为默认（无载荷，落点由地址给出）。
pub mod set_default {
    /// 动作标识（也是 ctx 载荷桶键）。
    pub const ACTION_KEY: &str = "model.set_default";
}
