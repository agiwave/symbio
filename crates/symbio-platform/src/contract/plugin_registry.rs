//! 容器插件注册表的动作：列 / 启用 / 停用。
//!
//! 这些动作跨容器（实现方）与插件管理插件（调用方）两个边界，按统一规范一动作一模块
//! 住在契约层。动作标识就是线上字符串，也是 ctx 载荷桶键。
//!
//! 注册表条目在资源树里不一定有位置（停用的插件不在树里），因此启停的插件名走载荷，
//! 不走地址。

use serde::{Deserialize, Serialize};

use crate::kernel::plugin::ActionRequest;

/// 注册表列表回包 `data` 的字段名：`{"plugins": [PluginEntry, …]}`。
pub const PLUGINS_FIELD: &str = "plugins";

/// 启停动作载荷 / 安装表单里的插件名字段。
pub const NAME_FIELD: &str = "name";

/// 安装表单的 provider 字段。
pub const PROVIDER_FIELD: &str = "provider";

/// 动作：列出插件注册表（无载荷）。
pub mod list {
    /// 动作：列出容器插件注册表。
    pub const ACTION_KEY: &str = "plugin.list";
}

/// 动作：启用注册表中的一个插件。
pub mod enable {
    use super::*;

    /// 动作：启用注册表中的一个插件。
    pub const ACTION_KEY: &str = "plugin.enable";

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    pub struct Request {
        /// 要启用的插件名（注册表条目的名字；不是路径）。
        #[serde(default)]
        pub name: String,
    }

    impl ActionRequest for Request {
        const ACTION_KEY: &'static str = ACTION_KEY;
    }
}

/// 动作：停用注册表中的一个插件。
pub mod disable {
    use super::*;

    /// 动作：停用注册表中的一个插件。
    pub const ACTION_KEY: &str = "plugin.disable";

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    pub struct Request {
        /// 要停用的插件名（注册表条目的名字；不是路径）。
        #[serde(default)]
        pub name: String,
    }

    impl ActionRequest for Request {
        const ACTION_KEY: &'static str = ACTION_KEY;
    }
}
