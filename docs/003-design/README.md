---
kind: design
id: DE-000-设计总览
title: 设计总览
status: active
projection: true
lists: [design-entries=owner]
created: 2026-10-14
prefix: DE
label: 设计
desc: 产品与系统怎么设计——现状、目标形态与关键取舍（每篇的时态由 impl 标注）

titleEqualsH1: false
required: [impl]
optional: [reason, supersedes]
closedStatus: active
requiresDepsDone: [active]
retiredStates: [retired]
status.draft:
status.active:
status.retired.require: [reason]
impl.done: 与代码一致
impl.partial: 部分落地
impl.planned: 目标形态
impl.none: 未落地
summary.order: [active, draft, retired]
summary.active.title: 现行设计（active）
summary.active.columns: [idLink, title:设计, impl]
summary.draft.title: 草案（draft）
summary.draft.columns: [idLink, title:设计, impl]
summary.retired.title: 废止（retired）
summary.retired.columns: [idLink, title:设计, reason]
board.columns: [impl]
---

# 设计总览

设计文档回答「产品与系统怎么设计」：**目标形态**（要变成的样子）、**现行机制**（代码此刻的样子）与**关键取舍**（为什么不是另一种）。三者尽量写在**同一篇**里——同一件事不分散在两处。

## 权威顺序

1. **目标态**：[核心架构](001-核心架构.md "DE-001-核心架构") 是系统存在什么、控制面怎么跑、Agent 怎么组织的**唯一 owner**，专题细则只展开它。任何「目标应该长什么样」的裁决，只在目标文档里改写。
2. **验证与边界**：[工程落地与验证](016-工程落地与验证.md "DE-016-工程落地与验证") 回答「凭什么相信它」；目标文档不写施工步骤，也不再单列一篇「现状差距」。
3. **历史**：已退场文档保留原号与必要的现行约束；一次性实施方案与评审**不进仓**——历史只归 `git log`，本仓不设归档目录。

- **时态在 `impl`，不在目录**：`done` = 与代码一致；`partial` = 已落一部分（残余在正文写明）；`planned` = 目标形态，尚未落地。落地只是把 `impl` 改一格，文档原地不动。
- **`partial` 的残余在正文自持**：缺口账 / 未收口（如实记）/ 诚实边界 / 退役条件 / 「不做什么」各段写明还差什么，不另立**逐篇缺口台账**（横切读数只在 [RE-015](../004-ref/015-未收口项总账.md "RE-015-未收口项总账") 一处投影，每格由 owner 现取）；核对时逐篇看它们能否指到落地锚或现行约束。档位按代码事实对账，门禁全绿只说明旧判据没被破坏，不构成把 `partial` 推成 `done` 的依据。
- **取舍由宿主文档自持**：长期约束与取舍写在最贴题的宿主设计文档正文，标题与规则同处；已退场或主题已消失的内容归 `git log`，不在现行设计文档中维护编号化决策账。
- **一个事实只有一个 owner**：目标、路径、验证、登记各有归属（见下方边界表），不在多篇里复述同一事实。

## 编号与命名

- 文件名 = `NNN-主题.md`，**编号即身份**（稳定）；改名或改号会打断锚点与链接，故本规则用于新文档，既有编号不重排。
- `00x`：系统级基础契约与机制（跨模块）。
- `01x`–`02x`：系统级专题（Agent 目录、会话输入、HTTP、义务环、模块架构、前端等）。
- `03x`：能力阶梯——`030` 总览 + `031`–`043` 十三阶，与 `verify/scenario_ladder.rs` 同源。
- `09x`：退场与历史——已退场文档保留原号（如 `014`），正文随退场删除，只留仍约束现行代码的规则与出处。
- `1xx`：组件级设计，就近放在该组件目录内（如 `crates/symbio-plugin-session/src/docs/101-…`）。
- 标题写**主题名**：不加英文别名、不写「施工视图」「对话基线」一类阶段后缀、不重复 `Symbio` 前缀；`title` 逐字等于首个 H1（RG-021）。

## 怎么读：六个面 + 退场

系统级设计不是一串并列话题，是**六个面**。按「先看什么」排：

### 一、总纲——系统里存在什么、为什么这样设计

| 文档 | 回答什么 |
|---|---|
| [核心架构](001-核心架构.md "DE-001-核心架构") | 一个原语、一个签名约束、一个使用者概念、三条不变量与 N 行参数；控制面的一环 / 一表 / 一源；Agent 的组织形态 |
| [架构总览](002-架构总览.md "DE-002-架构总览") | 判断架构改动是否成立的原则、目录分层、`Plugin` 契约与「哪一层可妥协」的标尺 |

### 二、视图——一次请求走哪些代码、代码怎么拆

| 文档 | 回答什么 |
|---|---|
| [数据流与调用链](003-数据流与调用链.md "DE-003-数据流与调用链") | 一次请求从入口到出口经过哪些代码（含排障锚点） |
| [系统地图](004-系统地图.md "DE-004-系统地图") | 运行期拓扑一图看完 |
| [模块架构](018-模块架构.md "DE-018-模块架构") | 代码包怎么拆、依赖方向与模块不变量 |

### 三、机制——协议、地址、插件、资源访问、会话输入、义务环

| 文档 | 回答什么 |
|---|---|
| [协议规范](005-协议规范.md "DE-005-协议规范") | 帧 / 载荷 / 通道 / 线格式的准确规格 |
| [插件路由与地址](006-插件路由与地址.md "DE-006-插件路由与地址") | `route` / `traverse` 两条寻址通道的地址规则 |
| [第三方插件体系](007-第三方插件体系.md "DE-007-第三方插件体系") | 外部插件怎么打包、装载与接入 |
| [VDFS 虚拟动态文件系统规范](009-VDFS规范.md "DE-009-VDFS规范") | 纯接口、统一文件系统与容器拓扑 |
| [会话输入与地址](012-会话输入与地址.md "DE-012-会话输入与地址") | 会话输入落在哪：`<会话地址>/inbox` + 三个动作 |
| [HTTP 开放接口](013-HTTP开放接口.md "DE-013-HTTP开放接口") | 入站开放接口的系统级机制定位（实现细节归插件自述文档） |

**义务环（现行入口，按阅读顺序）**：

1. [事实词表与债务表](050-义务环事实词表与债务表.md "DE-050-义务环事实词表与债务表")——契约层：跨插件事实、谓词闭集、当前债务表。
2. [机制形状规格](051-机制形状规格.md "DE-051-机制形状规格")——环、驱动、行执行体与端口的形状判据。
3. [环驱动与写口裁决](053-环驱动与写口裁决.md "DE-053-环驱动与写口裁决")——驱动实例、写口归属与幂等。
4. [义务环判据与归属推导](047-义务环判据与归属推导.md "DE-047-义务环判据与归属推导")——归属判定与作废清单。
5. [能力横向扩充的通路](024-能力横向扩充的通路.md "DE-024-能力横向扩充的通路")——新增能力 / 端口的落点。

配套：[并发调度与租约](034-并发调度与租约.md "DE-034-并发调度与租约")。

### 四、界面——资源页、协议呈现、体验目标

| 文档 | 回答什么 |
|---|---|
| [VDFS 前端页面规范](010-VDFS前端页面规范.md "DE-010-VDFS前端页面规范") | 页面 = 路由宿主；VDFS 地址驱动的界面与文件布局 |
| [前端机制化](019-前端机制化.md "DE-019-前端机制化") | 协议收敛到节点树 / `kind` / `principal`，前端只按机制分派渲染 |
| [前端 UI/UX](020-前端UI-UX.md "DE-020-前端UI-UX") | 体验目标与交互形态 |

### 五、能力与阶梯——能力能长到哪去、怎么一步步长出来

| 文档 | 回答什么 |
|---|---|
| [能力注册表与能力坐标系](008-能力注册表与能力坐标系.md "DE-008-能力注册表与能力坐标系") | 能力坐标系（五维 / 五轴 / 天梯）与注册表形状（行族、写读、三问判据，见该文第九节） |
| [能力阶梯总览](030-能力阶梯总览.md "DE-030-能力阶梯总览") | 13 阶路线图、逐阶前置与验收判据 |

各阶的机制增量：

| 阶 | 文档 | 增量 |
|:-:|---|---|
| S01 | [最小闭环](031-最小闭环.md "DE-031-最小闭环") | 对话基线：一轮怎么走通 |
| S02 | [工具调用与产物](032-工具调用与产物.md "DE-032-工具调用与产物") | 工具清单、调用与产物落点 |
| S03 | [多步任务与返工](033-多步任务与返工.md "DE-033-多步任务与返工") | 任务表、依赖、返工与收束 |
| S04 | [并发调度与租约](034-并发调度与租约.md "DE-034-并发调度与租约") | 并发集合与租约 |
| S05 | [长会话与断点恢复](035-长会话与断点恢复.md "DE-035-长会话与断点恢复") | 压缩、归档与恢复 |
| S06 | [长期记忆与语义检索](036-长期记忆与语义检索.md "DE-036-长期记忆与语义检索") | 记忆投影与召回 |
| S07 | [插话与实时打断](037-插话与实时打断.md "DE-037-插话与实时打断") | 外部事件注入与打断 |
| S08 | [多主体与对等承诺](038-多主体与对等承诺.md "DE-038-多主体与对等承诺") | 多主体、承诺与信任 |
| S09 | [外部执行与熔断](039-外部执行与熔断.md "DE-039-外部执行与熔断") | 外部执行、隔离与熔断 |
| S10 | [个人认知体系注入](040-个人认知体系注入.md "DE-040-个人认知体系注入") | 人格、价值与知识注入 |
| S11 | [技能编译与自我改进](041-技能编译与自我改进.md "DE-041-技能编译与自我改进") | 技能编译与回退 |
| S12 | [自主层与长期目标](042-自主层与长期目标.md "DE-042-自主层与长期目标") | 自主发起与长期目标 |
| S13 | [多智能体社会](043-多智能体社会.md "DE-043-多智能体社会") | 多智能体协作与社会结构 |

### 六、工程与治理——怎么验证、怎么登记、怎么扩充

| 文档 | 回答什么 |
|---|---|
| [工程落地与验证](016-工程落地与验证.md "DE-016-工程落地与验证") | 什么算「验证过」；判据与验证程序的 owner |
| [登记与汇总机制](017-登记与汇总机制.md "DE-017-登记与汇总机制") | 文档即登记、汇总块生成与状态机 |
| [横向扩充与插件切分](021-横向扩充与插件切分.md "DE-021-横向扩充与插件切分") | 加一行 / 一格 / 一臂的真实成本与模块级拆分 |

### 退场与历史（不是目标设计的一部分）

| 文档 | 回答什么 |
|---|---|
| [单环一表收敛](014-单环一表.md "DE-014-单环一表")（retired） | 保留仍约束现行代码的规则与出处；目标形状已并入 DE-001 / DE-051 |
| 一次性方案 / 评审 | **不进仓**：`git log` 是变更史，本仓不设归档目录 |

## 文档边界（防重复）

| 事实 | owner | 其他文档怎么写 |
|---|---|---|
| 系统存在什么 / 控制面 / Agent 组织 | [DE-001](001-核心架构.md "DE-001-核心架构") | 只引用，不复述形状 |
| 原则、分层、可妥协标尺 | [DE-002](002-架构总览.md "DE-002-架构总览") | 其他文档只写「违反哪条原则」 |
| 一次请求经过哪些代码 | [DE-003](003-数据流与调用链.md "DE-003-数据流与调用链") | 排障与调用链细节指回该文 |
| 运行期拓扑 | [DE-004](004-系统地图.md "DE-004-系统地图") | 只画自己那一层的局部图 |
| 代码包拆分与依赖 | [DE-018](018-模块架构.md "DE-018-模块架构") | 模块 README 只写自有机制 |
| 线格式 / 帧 / 载荷 | [DE-005](005-协议规范.md "DE-005-协议规范") | 只引用字段名，不重抄结构 |
| 地址规则 | [DE-006](006-插件路由与地址.md "DE-006-插件路由与地址") | 路由细节指回该文 |
| 债、行表、端口细则 | [DE-050](050-义务环事实词表与债务表.md "DE-050-义务环事实词表与债务表") / [DE-051](051-机制形状规格.md "DE-051-机制形状规格") / [DE-053](053-环驱动与写口裁决.md "DE-053-环驱动与写口裁决") | 主文档只给形状，细节指回该文 |
| 能力坐标与注册表形状 | [DE-008](008-能力注册表与能力坐标系.md "DE-008-能力注册表与能力坐标系") | 能力名册只在 §6.1 维护 |
| 能力阶梯与各阶增量 | [DE-030](030-能力阶梯总览.md "DE-030-能力阶梯总览")–[DE-043](043-多智能体社会.md "DE-043-多智能体社会") | 各阶只写本阶增量 |
| 验证判据与脚本 | [DE-016](016-工程落地与验证.md "DE-016-工程落地与验证") | 文档只写「由哪条判据守」 |
| 文档登记机制 | [DE-017](017-登记与汇总机制.md "DE-017-登记与汇总机制") | front-matter 即登记，不另建表 |
| 已退场目标 / 一次性方案 | [DE-014](014-单环一表.md "DE-014-单环一表") / `git log` | 现行文档只引用锚点，不复述旧形状 |

**承重关系**（`deps`，机读）：VDFS 前端页面规范 ← VDFS 规范、义务环 ← 核心架构、
行表与派发面 ← 义务环 / 核心架构、模块架构 ← 核心架构、前端机制化 ← 架构原则；
阶梯内部另有逐阶依赖（→ … → S13）。
其余篇之间是**引用**而不是前置——一篇改了，不要求另一篇先改。这条区分要守住：
把引用写成 `deps`，「必须先有什么」这张图就不再有信息量。

**新增一篇设计时先回答「它落在哪个面」**——落不进任何一个面，通常说明它其实是两篇（总纲 + 细化），
或者它该写进某个模块的 `docs/` 而不是系统级目录。已完成的实施方案不新增设计条目，也不进仓（历史在 `git log`）。

> 下方生成块是**全 kind 登记投影**（含组件级 `1xx` 与各模块 `README`）；上面的六面导读只覆盖
> 系统级 `0xx`–`09x`。

<!-- registry:summary begin -->
<!-- list:design-entries owner -->

> ⚠️ **本区块由 `node scripts/audits/registry-audit.mjs --write` 维护（标记之间），请勿手改标记区内内容。**
> 状态的唯一登记处是各条目文件本身，本区块是投影。字段规范见 [SP-001](../005-spec/001.md)，机制见 [DE-017 · 登记与汇总机制](017-登记与汇总机制.md "DE-017-登记与汇总机制")。

**计数**：active 107 · draft 0 · retired 1（共 108）

## 现行设计（active）

| 编号 | 设计 | 落地 |
|---|---|---|
| [`DE-001-核心架构`](001-核心架构.md) | 核心架构：事实、Actor 与控制环 | 与代码一致 |
| [`DE-002-架构总览`](002-架构总览.md) | 架构总览：原则与分层 | 部分落地 |
| [`DE-003-数据流与调用链`](003-数据流与调用链.md) | 数据流与调用链 | 与代码一致 |
| [`DE-004-系统地图`](004-系统地图.md) | 系统地图 | 与代码一致 |
| [`DE-005-协议规范`](005-协议规范.md) | 协议规范 | 与代码一致 |
| [`DE-006-插件路由与地址`](006-插件路由与地址.md) | 插件路由与地址 | 与代码一致 |
| [`DE-007-第三方插件体系`](007-第三方插件体系.md) | 第三方插件体系 | 部分落地 |
| [`DE-008-能力注册表与能力坐标系`](008-能力注册表与能力坐标系.md) | 能力注册表与能力坐标系 | 与代码一致 |
| [`DE-009-VDFS规范`](009-VDFS规范.md) | VDFS 虚拟动态文件系统规范 | 与代码一致 |
| [`DE-010-VDFS前端页面规范`](010-VDFS前端页面规范.md) | VDFS 前端页面规范 | 与代码一致 |
| [`DE-011-Agent目录规范`](011-Agent目录规范.md) | Agent 目录规范 | 部分落地 |
| [`DE-012-会话输入与地址`](012-会话输入与地址.md) | 会话输入与地址 | 与代码一致 |
| [`DE-013-HTTP开放接口`](013-HTTP开放接口.md) | HTTP 开放接口 | 与代码一致 |
| [`DE-016-工程落地与验证`](016-工程落地与验证.md) | 工程落地与验证 | 与代码一致 |
| [`DE-017-登记与汇总机制`](017-登记与汇总机制.md) | 登记与汇总机制 | 与代码一致 |
| [`DE-018-模块架构`](018-模块架构.md) | 模块架构 | 与代码一致 |
| [`DE-019-前端机制化`](019-前端机制化.md) | 前端机制化 | 部分落地 |
| [`DE-020-前端UI-UX`](020-前端UI-UX.md) | 前端 UI/UX | 部分落地 |
| [`DE-021-横向扩充与插件切分`](021-横向扩充与插件切分.md) | 横向扩充与插件切分 | 部分落地 |
| [`DE-022-行表与派发面`](022-行表与派发面.md) | 行表与派发面 | 部分落地 |
| [`DE-023-内核边界与扩展局部性`](023-内核边界与扩展局部性.md) | 内核边界与扩展局部性（封闭语法、开放词汇） | 部分落地 |
| [`DE-024-能力横向扩充的通路`](024-能力横向扩充的通路.md) | 能力横向扩充的通路（声明化与上移） | 与代码一致 |
| [`DE-025-能力包与扩展面`](025-能力包与扩展面.md) | 能力包与扩展面 | 部分落地 |
| [`DE-026-能力拆分与影响类`](026-能力拆分与影响类.md) | 能力拆分与影响类 | 与代码一致 |
| [`DE-030-能力阶梯总览`](030-能力阶梯总览.md) | 能力阶梯总览 | 与代码一致 |
| [`DE-031-最小闭环`](031-最小闭环.md) | 最小闭环 | 与代码一致 |
| [`DE-032-工具调用与产物`](032-工具调用与产物.md) | 工具调用与产物 | 与代码一致 |
| [`DE-033-多步任务与返工`](033-多步任务与返工.md) | 多步任务与返工 | 与代码一致 |
| [`DE-034-并发调度与租约`](034-并发调度与租约.md) | 并发调度与租约 | 与代码一致 |
| [`DE-035-长会话与断点恢复`](035-长会话与断点恢复.md) | 长会话与断点恢复 | 与代码一致 |
| [`DE-036-长期记忆与语义检索`](036-长期记忆与语义检索.md) | 长期记忆与语义检索 | 部分落地 |
| [`DE-037-插话与实时打断`](037-插话与实时打断.md) | 插话与实时打断 | 与代码一致 |
| [`DE-038-多主体与对等承诺`](038-多主体与对等承诺.md) | 多主体与对等承诺 | 与代码一致 |
| [`DE-039-外部执行与熔断`](039-外部执行与熔断.md) | 外部执行与熔断 | 与代码一致 |
| [`DE-040-个人认知体系注入`](040-个人认知体系注入.md) | 个人认知体系注入 | 部分落地 |
| [`DE-041-技能编译与自我改进`](041-技能编译与自我改进.md) | 技能编译与自我改进 | 与代码一致 |
| [`DE-042-自主层与长期目标`](042-自主层与长期目标.md) | 自主层与长期目标 | 与代码一致 |
| [`DE-043-多智能体社会`](043-多智能体社会.md) | 多智能体社会 | 部分落地 |
| [`DE-044-引擎收口与简化`](044-引擎收口与简化.md) | 引擎收口与简化 | 与代码一致 |
| [`DE-045-能力包迁出与落地裁决`](045-能力包迁出与落地裁决.md) | 能力包迁出与落地裁决 | 与代码一致 |
| [`DE-046-债务语法的表达力边界`](046-债务语法的表达力边界.md) | 债务语法的表达力边界 | 与代码一致 |
| [`DE-047-义务环判据与归属推导`](047-义务环判据与归属推导.md) | 义务环判据与归属推导 | 部分落地 |
| [`DE-048-端口机制裁决`](048-端口机制裁决.md) | 端口机制裁决 | 与代码一致 |
| [`DE-050-义务环事实词表与债务表`](050-义务环事实词表与债务表.md) | 义务环事实词表与债务表 | 与代码一致 |
| [`DE-051-机制形状规格`](051-机制形状规格.md) | 机制形状规格 | 与代码一致 |
| [`DE-053-环驱动与写口裁决`](053-环驱动与写口裁决.md) | 环驱动与写口裁决 | 部分落地 |
| [`DE-054-判据欠账与到期豁免`](054-判据欠账与到期豁免.md) | 判据欠账与到期豁免 | 与代码一致 |
| [`DE-055-能力自配置终态裁决`](055-能力自配置终态裁决.md) | 能力自配置终态裁决 | 与代码一致 |
| [`DE-056-端口终态加严裁决`](056-端口终态加严裁决.md) | 端口终态加严裁决 | 与代码一致 |
| [`DE-057-作用域VDFS存储机制`](057-作用域VDFS存储机制.md) | 作用域 VDFS 存储机制 | 部分落地 |
| [`DE-058-沙箱机制`](058-沙箱机制.md) | 沙箱机制 | 部分落地 |
| [`DE-059-通用表格列定义裁决`](059-通用表格列定义裁决.md) | 通用表格列定义裁决 | 与代码一致 |
| [`DE-060-Server运行时与会话执行`](060-Server运行时与会话执行.md) | Server 运行时与会话执行 | 部分落地 |
| [`DE-101-context-compression-design`](../../crates/symbio-plugin-session/src/docs/101-context-compression-design.md) | 会话上下文压缩设计 | 与代码一致 |
| [`DE-104-module-layout`](../../crates/symbio-plugin-session/src/docs/104-module-layout.md) | Session / Loop 插件模块分工 | 与代码一致 |
| [`DE-105-node-state-streaming`](../../crates/symbio-plugin-session/src/docs/105-node-state-streaming.md) | 节点状态流（Node-State Streaming）—— 实时面即节点状态 | 与代码一致 |
| [`DE-106-perf`](../../crates/symbio-plugin-session/src/docs/106-perf.md) | 会话 / 转写的前端性能设计 | 与代码一致 |
| [`DE-107-session-options`](../../crates/symbio-plugin-session/src/docs/107-session-options.md) | 会话选项 = 会话配置表单 | 与代码一致 |
| [`DE-108-turn-tool-mechanisms`](../../crates/symbio-plugin-session/src/docs/108-turn-tool-mechanisms.md) | 工具失败回传与 Turn 终态机制 | 与代码一致 |
| [`DE-109-vdfs-session-messages`](../../crates/symbio-plugin-session/src/docs/109-vdfs-session-messages.md) | 会话消息的 VDFS 化 —— 转写即列表，流式即追加 | 与代码一致 |
| [`DE-110-FRONTEND`](../../packages/ui/docs/110-FRONTEND.md) | 前端架构 | 与代码一致 |
| [`DE-111-INTERACTION`](../../packages/ui/docs/111-INTERACTION.md) | 前端交互面（用户视角） | 与代码一致 |
| [`DE-112-architecture`](../../apps/cli/docs/112-architecture.md) | 架构 | 与代码一致 |
| [`DE-113-heartbeat-mechanism`](../../crates/symbio-plugin-heartbeat/src/docs/113-heartbeat-mechanism.md) | 会话心跳机制（heartbeat） | 与代码一致 |
| [`DE-114-HTTP入站网关`](../../crates/symbio-plugin-gateway/src/docs/114-HTTP入站网关.md) | HTTP 入站网关（插件专题设计） | 与代码一致 |
| [`DE-115-技能编译与自我改进`](../../crates/symbio-plugin-skill/src/docs/115-技能编译与自我改进.md) | 技能编译与自我改进（插件专题设计） | 与代码一致 |
| [`DE-116-长期记忆与语义检索`](../../crates/symbio-plugin-memory/src/docs/116-长期记忆与语义检索.md) | 长期记忆与语义检索（插件专题设计） | 与代码一致 |
| [`apps/desktop/README`](../../apps/desktop/README.md) | 桌面交付物（Tauri 原生窗口） | 与代码一致 |
| [`crates/symbio-plugin-agent/README`](../../crates/symbio-plugin-agent/README.md) | 协同智能体插件 | 与代码一致 |
| [`crates/symbio-plugin-chat/README`](../../crates/symbio-plugin-chat/README.md) | 通用群聊插件 | 与代码一致 |
| [`crates/symbio-plugin-classify/README`](../../crates/symbio-plugin-classify/README.md) | Classify 插件（对话面：判决） | 与代码一致 |
| [`crates/symbio-plugin-compact/README`](../../crates/symbio-plugin-compact/README.md) | 上下文压缩能力包（compact） | 与代码一致 |
| [`crates/symbio-plugin-compose/README`](../../crates/symbio-plugin-compose/README.md) | Compose 插件（对话面：措辞） | 与代码一致 |
| [`crates/symbio-plugin-composite/README`](../../crates/symbio-plugin-composite/README.md) | Composite 插件 | 与代码一致 |
| [`crates/symbio-plugin-conation/README`](../../crates/symbio-plugin-conation/README.md) | 目标自生成能力包 | 与代码一致 |
| [`crates/symbio-plugin-cost/README`](../../crates/symbio-plugin-cost/README.md) | 成本能力包（成本台账折叠） | 与代码一致 |
| [`crates/symbio-plugin-event_bus/README`](../../crates/symbio-plugin-event_bus/README.md) | Event Bus 插件 | 与代码一致 |
| [`crates/symbio-plugin-forecast/README`](../../crates/symbio-plugin-forecast/README.md) | 未来预测能力包（forecast） | 与代码一致 |
| [`crates/symbio-plugin-gateway/README`](../../crates/symbio-plugin-gateway/README.md) | Gateway 插件 | 与代码一致 |
| [`crates/symbio-plugin-glossary/README`](../../crates/symbio-plugin-glossary/README.md) | Glossary 插件（项目术语表） | 与代码一致 |
| [`crates/symbio-plugin-heartbeat/README`](../../crates/symbio-plugin-heartbeat/README.md) | Heartbeat 插件（空闲会话的自主开轮调度） | 与代码一致 |
| [`crates/symbio-plugin-home/README`](../../crates/symbio-plugin-home/README.md) | Home 插件 | 与代码一致 |
| [`crates/symbio-plugin-hook/README`](../../crates/symbio-plugin-hook/README.md) | Hook 插件 | 与代码一致 |
| [`crates/symbio-plugin-local/README`](../../crates/symbio-plugin-local/README.md) | Local 插件 | 与代码一致 |
| [`crates/symbio-plugin-mcp/README`](../../crates/symbio-plugin-mcp/README.md) | MCP 插件 | 与代码一致 |
| [`crates/symbio-plugin-memory/README`](../../crates/symbio-plugin-memory/README.md) | Memory 插件 | 与代码一致 |
| [`crates/symbio-plugin-model/README`](../../crates/symbio-plugin-model/README.md) | Model 插件 | 与代码一致 |
| [`crates/symbio-plugin-persona/README`](../../crates/symbio-plugin-persona/README.md) | 人格插件 | 与代码一致 |
| [`crates/symbio-plugin-plugin_manager/README`](../../crates/symbio-plugin-plugin_manager/README.md) | Plugin_manager 插件（插件管理） | 与代码一致 |
| [`crates/symbio-plugin-profile/README`](../../crates/symbio-plugin-profile/README.md) | 我的资料插件 | 与代码一致 |
| [`crates/symbio-plugin-reputation/README`](../../crates/symbio-plugin-reputation/README.md) | 声誉能力包（声誉台账折叠） | 与代码一致 |
| [`crates/symbio-plugin-sandbox/README`](../../crates/symbio-plugin-sandbox/README.md) | 安全运行环境插件（sandbox） | 部分落地 |
| [`crates/symbio-plugin-session/README`](../../crates/symbio-plugin-session/README.md) | Session Orchestration Architecture (会话编排架构说明书) | 与代码一致 |
| [`crates/symbio-plugin-session/src/docs/README`](../../crates/symbio-plugin-session/src/docs/README.md) | Session 插件文档 | 与代码一致 |
| [`crates/symbio-plugin-setting/README`](../../crates/symbio-plugin-setting/README.md) | Setting 插件 | 与代码一致 |
| [`crates/symbio-plugin-skill/README`](../../crates/symbio-plugin-skill/README.md) | Skill 插件 | 与代码一致 |
| [`crates/symbio-plugin-slo/README`](../../crates/symbio-plugin-slo/README.md) | 时延分层能力包（slo） | 与代码一致 |
| [`crates/symbio-plugin-subagent/README`](../../crates/symbio-plugin-subagent/README.md) | 子智能体插件 | 与代码一致 |
| [`crates/symbio-plugin-task/README`](../../crates/symbio-plugin-task/README.md) | 任务能力包（task） | 与代码一致 |
| [`crates/symbio-plugin-telegram/README`](../../crates/symbio-plugin-telegram/README.md) | Telegram 插件 | 与代码一致 |
| [`crates/symbio-plugin-tool/README`](../../crates/symbio-plugin-tool/README.md) | 工具世界能力包（tool） | 与代码一致 |
| [`crates/symbio-plugin-ui_prefs/README`](../../crates/symbio-plugin-ui_prefs/README.md) | UI_prefs 插件（界面偏好） | 与代码一致 |
| [`crates/symbio-plugin-vdfs/README`](../../crates/symbio-plugin-vdfs/README.md) | VDFS 插件 | 与代码一致 |
| [`crates/symbio-plugin-web/README`](../../crates/symbio-plugin-web/README.md) | Web 插件 | 与代码一致 |
| [`crates/symbio-runtime/README`](../../crates/symbio-runtime/README.md) | Server 与共享运行时 | 部分落地 |
| [`scripts/README`](../../scripts/README.md) | ''`scripts/` —— 脚本目录的布局与机制'' | 与代码一致 |
| [`scripts/facts/README`](../../scripts/facts/README.md) | ''`scripts/facts/` —— 事实生成器目录'' | 与代码一致 |

## 草案（draft）

（无）

## 废止（retired）

| 编号 | 设计 | 理由 |
|---|---|---|
| [`DE-014-单环一表`](014-单环一表.md) | 单环一表收敛 | 单环、一表、一源与义务环的现行规范已并入 DE-001 与 DE-051；本文不再承载独立规范或历史判例。 |

<!-- registry:summary end -->
