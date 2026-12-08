use serde::{Deserialize, Serialize};

/// 本插件的配置真源（`<根>/skill/PLUGIN.yml`）。
///
/// 技能执行能力已移除：技能经 `<根>/skill` 寻址，模型用 `vdfs_read` 读
/// `SKILL.md` 原文。因此配置里不再有加载目录与加载预算——那些是执行链的旋钮。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillConfig {
    /// 技能编译开关（本能力自持，出厂 `false`）。
    ///
    /// 此前由 `AgentConfig::skill_compile_enabled` 代管、轮首投影成
    /// `agent.config` 一格；现在真源在本插件的 `PLUGIN.yml`，开轮收集期由本插件
    /// 贡献。卸载 ⇒ 该格缺席 ⇒ 读方按 `false` 收敛，与迁移前一致。
    #[serde(default = "default_skill_compile_enabled")]
    pub skill_compile_enabled: bool,
}

impl Default for SkillConfig {
    fn default() -> Self {
        Self {
            skill_compile_enabled: default_skill_compile_enabled(),
        }
    }
}

fn default_skill_compile_enabled() -> bool {
    false
}

#[cfg(test)]
#[path = "types.test.rs"]
mod tests;
