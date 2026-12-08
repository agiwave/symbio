---
kind: design
id: crates/symbio-plugin-skill/README
title: Skill 插件
status: active
created: 2026-09-09
impl: done
---

# Skill 插件

技能插件：技能定义（每项一份 `SKILL.md`）的存放与寻址。**技能不设执行入口**——不再注册模型工具，也不设执行动作。

## 路由

技能清单与内容**不设私有路由**，也没有执行动作（`skill.execute` 已移除）：已安装技能经 `<根>/skill` 寻址（一个技能 = 一个目录，主文件 `SKILL.md`），智能体用 `vdfs_read` 读 `SKILL.md` 原文。
对外契约见 `docs/004-ref/003-ROUTES.md` §Skill 插件（**权威**）。

## 机制

- 技能定义以文件形式存放在技能目录下（一个技能 = 一个目录）。
- 智能体经 `vdfs_list` / `vdfs_read` 寻址与读取技能；本插件只经 `traverse` 交出配置面（编译开关与配置文档）。

## 专题设计

- 技能编译与自我改进（编译写方、校准账、退避阈值、开关与翻默认值前置条件、测试落点）：
  `src/docs/115-技能编译与自我改进.md`（DE-115）。系统级机制与跨插件判据见
  `docs/003-design/041-技能编译与自我改进.md`（DE-041）。

## 关联

- 工具收集管线由宿主提供；本插件只经 `traverse` 交出能力行
