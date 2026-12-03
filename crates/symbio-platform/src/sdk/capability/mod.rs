//! 能力表的**宿主侧**：收集通道、审批 / 可配置 / 模型 / 提示词 / 挂载族的自由函数。
//!
//! 契约本体（`Capability` / `Registry` trait、元数据、行与族词汇、`failure_kind`）已在
//! `crate::kernel::capability`。
//!
//! ## 依赖边界
//!
//! 本域持有能力收集与挂载的宿主机制：可依赖 `kernel` / `contract`，跨域只允许
//! 经 `plugin` 的执行与目录机制、`authz` 的主体绑定。不得依赖 `collectors`、
//! `drive`、`agent` 等上层消费域，也不得按具体能力名或插件 id 写分支。
//! 新增跨域边先检查能否由调用方在域外侧接；实际边由 V-002/V-003 审计。

mod collect;
mod config_snapshot;
mod configurable;
mod error;
mod grants;
mod mount;
mod option;
pub mod port;
mod prompt;
mod scoped_twin;

// 契约词汇只供本域子模块取用（`super::…`）；本域**不再**整模块转出内核的公开面
// ——那会让 `crate::sdk::capability::<内核符号>` 成为第二条合法路径（DE-018 的 ）。
use crate::kernel::capability::*;

// 三条收集通道键与错误桶键住本域（键与值同住 根因一）。**只导实例、
// 不导 `…Key` 类型**——实例是 `ctx` 上的读写凭据（对外协议面），类型名没有任何
// 域外消费方（C-003），`pub struct` 留在子模块里由本域自用。`CapabilityError`
// 同理不出本域：读侧经 `capability_take_errors` 的返回类型推断拿到它，
// 无需实名（字段 `plugin` / `message` 直接可读）。
pub use collect::{CAPABILITY_VISITOR, CONFIGURABLE_VISITOR, OPTION_VISITOR};
pub use error::{
    capability_init_error_bucket, capability_report_error, capability_take_errors,
    CAPABILITY_ERRORS,
};

// 域内子模块私有，公开面在此显式重导出
//
// 注：全表共用的内存收集器（`DefaultToolVisitor`）**不在本域**——
// 它是契约的默认实现，写入者是全体插件，故住 `crate::sdk::collectors`。
pub use config_snapshot::{
    capability_announce_config_snapshot, capability_config_snapshot, CONFIG_SNAPSHOT,
};
pub use configurable::{
    capability_announce_configurable, capability_configurables, capability_entry_of,
};
pub use grants::{ApprovalGrant, ApprovalGrants, PolicyBinding};
pub use mount::capability_vdfs_root;
pub use option::capability_option_fields;
pub use prompt::capability_prompts;
pub use scoped_twin::{capability_scope_twins, SCOPE_TWIN};
