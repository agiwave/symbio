---
kind: task
id: T-000-任务汇总
title: 任务总览
status: active
projection: true
lists: [task-entries=owner]
created: 2026-10-14
prefix: T
label: 任务
desc: 要做什么、做到哪一步——可勾销的最小工作单元，收口即删（只留 git 历史）

titleEqualsH1: false
required: [track]
optional: [where, exit, signal, evidence, reason, prio]
sections: [内容, 处理过程]
refFields: [exit]
closedStatus: done
requiresDepsDone: [doing, done]
retiredStates: [done, wont]
status.todo:
status.doing:
status.todo.forbid: [evidence, reason]
status.doing.forbid: [evidence, reason]
status.done.require: [evidence]
status.done.forbid: [signal, reason]
status.wont.require: [reason]
status.wont.forbid: [evidence]
summary.order: topo
summary.todo.title: 待处理（按依赖顺序）
summary.todo.columns: [id, title:任务, prio, track, deps]
summary.todo.glyph: ☐
summary.doing.title: 进行中
summary.doing.columns: [id, title:任务, prio, track, deps]
summary.doing.glyph: 🟡
board.columns: [rank, deps]
---

# 任务总览

任务是可勾销的最小工作单元：`todo → doing → done/wont` 一条状态轴，done 必须有证据（evidence）、
wont 必须有理由（reason）。分解（parent）只在任务之间，跨 kind 关联走 deps。

## 收口即删

**`done` / `wont` 是过渡档，不是归档档**：一个任务勾销时，先把结论落进它该去的地方——
落地的形状由设计文档的 `impl` 档位承载，「不做」的结论写进最贴题的设计文档正文——
然后**删掉这个文件**。任务只留 git 历史，不占活跃文档的位置。

理由：任务记的是「当时撞上了什么、怎么收的」，那是过程信息；活跃文档只放项目的**当前与最终形态**。
一份两百多行「已完成」的总账，读它的人得不到任何关于「现在是什么样」的信息，却要每次都翻过去。

因此有两条纪律：

1. **非任务文档与源码注释不得引用 `T-` 编号**（[D-016](../README.md "docs/README")）——过程文档一删，
   引用就悬空；要指「为什么这样设计」，指最贴题的设计文档（地址由登记机制解析，不手写）。
2. **收口时先落结论再删文件**：结论没落进该去的地方（`impl` 档位 / 设计文档正文）就删，等于把做过的判断一起丢掉。
   `done` 要求 `evidence`（落在哪、验过没有）、`wont` 要求 `reason`（为什么不做）——
   这两条字段就是**删除前的门槛**。

**判据（`RG-031`）**：`docs/007-task/` 里 `done` / `wont` 的条目数 **≠ 0 即红**——
「收口即删」不再是靠自觉的纪律，而是 `registry-audit` 判的终态：只认「结论已落 + 文件已删」。
判据的形状不点名 kind：哪个 kind 把 `closedStatus` 也写进退场档，哪个 kind 就受这条约束
（文档类的 `retired` 是在位归档，编号即路径、被其它文档引用着，不在其中）。
删文件时若有条目的 `deps` 指向它，**同一提交里把那条边摘掉**——闭环的编号不再是前置。

## 任务分解的推荐形态（SPRINT 任务）

大目标不直接平铺成一批小任务，而是**先立一个父任务，再往下分解**——`parent` 字段是父子分解树的边
（RG-024 / RG-025：同 kind、不自指、不成环、父子状态档位单调），可多级：

- **SPRINT 任务**：一个迭代批次。一批同目标的任务立一个 SPRINT 父任务（如「T-xxx 批」），
  批内任务挂它名下，批闭则父任务随子任务一起收口删除。
- **何时分解**：一个任务写不下 exit、或要分多次提交推进时，就拆父任务 + 子任务；
  能一个任务说清的不要硬造层级。

<!-- registry:summary begin -->
<!-- list:task-entries owner -->

> ⚠️ **本区块由 `node scripts/audits/registry-audit.mjs --write` 维护（标记之间），请勿手改标记区内内容。**
> 状态的唯一登记处是各条目文件本身，本区块是投影。字段规范见 [SP-001](../005-spec/001.md)，机制见 [DE-017 · 登记与汇总机制](../003-design/017-登记与汇总机制.md "DE-017-登记与汇总机制")。

**计数**：☐ todo 6 · 🟡 doing 2 · done 0 · wont 0（共 8）

## 待处理（按依赖顺序）

| 编号 | 任务 | 优先 | 轨 | 依赖 |
|---|---|---|---|---|
| `T-379-agent归属与旧元数据` | agent 旧身份元数据与物理归属判断退场 | now | arch | — |
| `T-380-model_adr` | 模型配置选择统一 model_adr | now | arch | — |
| `T-381-sandbox_adr` | 沙箱档案选择统一 sandbox_adr | now | arch | — |
| `T-382-room_adr与chat动作` | 群聊房间统一 room_adr 并由 chat 动作承接内部数据 | now | arch | — |
| `T-384-审计文档与全量验收` | 地址规则防回潮、文档对齐与全量验收 | now | arch | — |
| `T-383-principal_adr与残留清扫` | 主体地址命名与剩余标识分类清扫 | next | arch | — |

## 进行中

| 编号 | 任务 | 优先 | 轨 | 依赖 |
|---|---|---|---|---|
| `T-377-资源地址统一SPRINT` | 资源地址统一与裸 ID 退场 | now | arch | — |
| `T-378-agent_adr更名` | 智能体地址全栈统一为 agent_adr | now | arch | — |

## 分解树

分解关系只写在 `parent` 字段（子条目指向父条目、同 kind；编号平铺不体现层级——层级是投影不是身份）。
同状态的父子在上面的分组表里相邻；本小节是跨状态的分解全景。

- [`T-377-资源地址统一SPRINT`](377-资源地址统一SPRINT.md) 资源地址统一与裸 ID 退场（doing） · 子项 todo 6 / doing 1
  - [`T-378-agent_adr更名`](378-agent_adr更名.md) 智能体地址全栈统一为 agent_adr（doing）
  - [`T-379-agent归属与旧元数据`](379-agent归属与旧元数据.md) agent 旧身份元数据与物理归属判断退场（todo）
  - [`T-380-model_adr`](380-model_adr.md) 模型配置选择统一 model_adr（todo）
  - [`T-381-sandbox_adr`](381-sandbox_adr.md) 沙箱档案选择统一 sandbox_adr（todo）
  - [`T-382-room_adr与chat动作`](382-room_adr与chat动作.md) 群聊房间统一 room_adr 并由 chat 动作承接内部数据（todo）
  - [`T-383-principal_adr与残留清扫`](383-principal_adr与残留清扫.md) 主体地址命名与剩余标识分类清扫（todo）
  - [`T-384-审计文档与全量验收`](384-审计文档与全量验收.md) 地址规则防回潮、文档对齐与全量验收（todo）

<!-- registry:summary end -->
