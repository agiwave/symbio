//! 工具主体的命名空间集合 —— **由 `scripts/facts/tool-namespaces.mjs` 生成，请勿手改**。
//!
//! 事实源：各插件自己目录里的 `PLUGIN.yml` 的 `tool_namespace:` 行。
//! 加一个带工具的插件 = 在**自己目录**里写一行；`kernel` 的匹配分支不动。
//!
//! 不在部署事实里的两个合成命名空间：`mcp` / `legacy`——它们是工具名拼接规则的
//! 产物（`mcp__server__tool`、兜底段），由下方 `SYNTHETIC_TOOL_NAMESPACES` 一并生成。

/// 工具主体的命名空间：`<ns>_<tool>` 合成为 `<ns>/<tool>`（授权表按这个地址判）。
#[rustfmt::skip]
pub const TOOL_NAMESPACES: &[&str] = &["local", "task", "vdfs", "web"];

/// 工具名拼接规则合成的命名空间：`mcp__server__tool` 与兜底段（不是部署事实）。
#[rustfmt::skip]
pub const SYNTHETIC_TOOL_NAMESPACES: &[&str] = &["mcp", "legacy"];
