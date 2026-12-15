//! `vdfs_*` 写族的**效果**：产物格补一句「这次写属于哪种动作」（DE-025 ）。
//!
//! ## 它替掉的是哪一段
//!
//! 工作目录变更账（`symbio_plugin_agent::projections::changes`）认的是「这次写属于
//! 哪种动作」。如果只能按**工具名**认——`match tool { "vdfs_write" => …, "vdfs_edit" => … }`
//! ——那么这张表既不属于任何插件、又必须跟着工具改，正是要消灭的形态。
//!
//! 现在动作由**工具自己**说：写族四个工具在 `CapabilityMeta.behaviors` 里声明
//! `file_change`，本模块把声明翻译成一个字段补进产物格。读侧（`changes`）只认那个
//! 字段，不认识任何工具名。
//!
//! ## 为什么是**富化**而不是新格
//!
//! `artifact.added` 已经记下了这次调用（`tool` / `args` / `success` / 溯源），
//! 变更清单折得出来（清单是纯投影，不该有第二个写点）。缺的只是「哪种动作」
//! ——一个字段，不是一条事实。
//!
//! ## 只补成功的调用
//!
//! 失败 / 被拒的写没有改变工作目录。判据留在**这里**（而不是让读侧再判一次
//! `success`）：一条失败产物的载荷里出现 `file_op`，本身就是「这次写了」的谎。

use symbio_plugin_api::behaviors::Kind;
use symbio_plugin_api::effects::FileOp;
use symbio_plugin_api::effects::{EffectInput, ToolBehavior};

/// 本行为管辖的名字。**由本 crate 自报**：写族四个工具在
/// `CapabilityMeta.behaviors` 里声明同一个常量，宿主只做收集。
pub(crate) const FILE_CHANGE: &str = "file_change";

/// 写族工具 → 动作。
///
/// 名字住本插件（这几个工具就是本插件的实现细节）：改一个工具名只改这一行，
/// core / loop 一个字都不用动。
///
/// `vdfs_write` 是**两个动作共用的一个入口**：`kind=dir` 建目录、缺省写文件。
/// 因此这里必须看参数而不能只看名字——否则变更面板会把「新建目录」显示成
/// 「改了文件」，同一件事两种呈现。
fn op_of(tool: &str, args: &serde_json::Value) -> Option<FileOp> {
    match tool.trim().rsplit('/').next().unwrap_or_default() {
        "vdfs_write" => Some(match args.get("kind").and_then(|v| v.as_str()) {
            Some("dir") => FileOp::Mkdir,
            _ => FileOp::Write,
        }),
        "vdfs_edit" => Some(FileOp::Edit),
        "vdfs_delete" => Some(FileOp::Delete),
        _ => None,
    }
}

/// 资源写行为的登记面：真正的实现住在拥有资源的插件里，这里只让
/// `resource_write` 这个共享行为名在本插件装配时也保持已知（条件造格型，
/// 0 草稿合法）；本实现不造格也不拦截。
pub struct ResourceWrite;

impl ToolBehavior for ResourceWrite {
    fn owner(&self) -> &'static str {
        "vdfs"
    }

    fn behavior(&self) -> &'static str {
        symbio_plugin_api::vocab::RESOURCE_WRITE
    }

    fn kind(&self) -> Kind {
        Kind::Conditional
    }
}

symbio_plugin_api::submit_behavior!(ResourceWrite);

/// 写族的产物富化：给产物格补 `file_op`。
pub struct FileChange;

impl ToolBehavior for FileChange {
    fn owner(&self) -> &'static str {
        // 与 `PLUGIN.yml` 的 `plugin_id` 同一串：owner 序即装配序。
        "vdfs"
    }

    fn behavior(&self) -> &'static str {
        FILE_CHANGE
    }

    fn kind(&self) -> Kind {
        // 富化型：只给产物格补字段，不造新格。
        Kind::NoFacts
    }

    fn annotate(&self, input: &EffectInput) -> Vec<(&'static str, serde_json::Value)> {
        if !input.success {
            return Vec::new();
        }
        let Some(op) = op_of(&input.tool, &input.args) else {
            return Vec::new();
        };
        // 值取 [`FileOp::as_str`]：线格式只有一处定义（core 的枚举），插件不抄一份。
        vec![("file_op", serde_json::json!(op.as_str()))]
    }
}

symbio_plugin_api::submit_behavior!(FileChange);

#[cfg(test)]
#[path = "behavior.test.rs"]
mod tests;
