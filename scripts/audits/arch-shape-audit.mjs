#!/usr/bin/env node
// @gate guard
/**
 * arch-shape-audit — `symbio_kernel` 的**公共形状**只许收窄（判定型）
 *
 * ## 它判什么
 *
 * 三格棘轮，全部来自**内核**（DE-023 A2）的五个封闭语法 trait：
 *
 * | 编号 | 格 | 判什么 | 它拦的是哪一种膨胀 |
 * |---|---|---|---|
 * | CS-001 | `traits` | **内核两 trait**（Store / Registry）的声明数（冻结 2） | **新增接缝**：每多一个内核抽象，就多一处「所有实现方都得知道」的地方。域 trait 不占此格（DE-023 A2 收窄口径） |
 * | CS-001 | `methods` | 上述三 trait 的 `fn` 成员总数（冻结 7） | **契约变宽**：既有接缝上挂新方法，影响面 = 全部实现方 |
 * | CS-001 | `defaults` | 其中**带默认体**的成员数（冻结 0） | **接口上长实现**：行为代码住进架构模块 |
 * | CS-002 | —— | 放宽上面任何一个数字，必须写 `core-shape-allow <格>: <当前理由>`，理由非空且具体 | **改一个数字**看起来像维护，而它实际是在改架构 |
 * | CS-003 | —— | core 生产代码里 `crate::plugins` 引用数 = 0（**全 core**） | **实现依赖插件**：内核一旦认某个插件的实现坐标，停用/替换那个插件就不再是纯装配动作。依赖方向不随内核边界变化，故不收窄 |
 * | CS-004 | —— | **内核文件集**（`kernel.rs` 的 `core-kernel-files:` 标记）里**新引入的**插件 id 引用数只许降；与内核既有 wire 词同名的字面量可按同文件 `arch-shape-allow` 登记抵扣 | **词汇回流**：在内核写 `"agent"` / `"vdfs"` 就是在语法里认一个插件名字——加插件/改 id 因此又变成内核改动（[DE-023](../../docs/003-design/023-内核边界与扩展局部性.md "DE-023-内核边界与扩展局部性") ）。判的是**耦合**而不是**字符串相同**（2026-11-03 收窄，） |
 * | CS-005 | `kernelEvents` / `cellsRows` | 内核业务事件常量数、`CELLS` 业务行数只许降 | **事件词汇仍住在语法里**：新事件要能被写闸认，却仍得改内核的两张手写表。声明化（`EventDecl`）之后这两格只许降（[DE-024](../../docs/003-design/024-能力横向扩充的通路.md "DE-024-能力横向扩充的通路")  / ）；这两格的**目标是零**（ 裁决三）——没到零的每一条都是待迁存量，CS-006 逐名点出它该随谁走 |
 * | CS-006 | —— | 逐条内核业务事件名核**消费方分布**：报出「≥2 crate 消费」与「core 读者」两类各几条，第三种（恰好一个消费方且 core 不读）判红 | **数字会骗人**：CS-005 只数条数，一条「只有一个插件读、core 已经不读」的名字躲在数字里谁也看不见，而它恰恰就是当批可迁的形状。这条把判据逐名落到代码；`core 读者` 那一类**不是**归属证据，是待迁存量——名字随那条读者一起迁出（DE-024 ） |
 * | CS-008 | —— | core / kernel 的**生产代码**里事件名字面量数 = 0（首段闭集 = `Entity` 的变体；`#[cfg(test)] mod x;` 的夹具文件剔出判据面） | **名字从第二条路回来**：CS-005 / CS-006 的输入都是内核那张表，表归零之后两者都没有输入，而 `match e.kind.as_str() { "chat.assistant.final" => … }` 照样能让「加一条事件」变成改架构模块。这条是  承诺的翻转，落成独立一格而不是翻转 CS-006（那会让判据在归零后空转） |
 * | CS-009 | `structFields` / `enumVariants` | core + kernel + contract **生产代码**里 `pub struct` 的字段总数、`pub enum` 的变体总数，两格都只许降 | **数据面变宽**：CS-001 只数 trait / `fn` / 默认体，`CapabilityMeta` 的字段、`Entity` 的变体、`FactRole` 的变体都不在它的判定面里——内核可以靠数据面持续变宽而全绿（DE-025 ） |
 * | CS-010 | —— | **内核文件集**的**生产代码**里出现 `PLUGIN.yml` 的**业务名**（`principal_*` 行的 owner 与能力名）**完整字面量** = 0 | **语法里认业务坐标**：内核「只含语法类型与冻结机制原语」这条判据，长时期内唯一可执行的半边是「不认插件 id」（CS-004）。owner（`agent/main`）与能力名（`judge.intent`）是同一类回流：写死一条就把「加能力 / 换主体」变成改内核（DE-023 ） |
 *
 * CS-004 的判定范围是 `kernel.rs` 声明的**内核文件集**（A2 之后 core ≠ 内核）：
 * 域文件（authz / chat / plugin / event_bus / projection …）的插件 id 字面量不是内核
 * 词汇，随 C 的阶段迁出，只在汇总行里报数、不设门禁。文件集之外的 `pub trait`
 * 也不占 CS-001（域 trait 不占格）；`crate::plugins` 引用仍按全 core 判（CS-003）。
 *
 * 表里的冻结值是**现值**，owner 是本文件的 `SHAPE_BASELINE`（下面那一行）；放宽一格
 * 必须按 CS-002 在它旁边留一条 `core-shape-allow`，并写清今天为什么必需（当前理由，不挂历史案例编号）。
 *
 * ## 为什么需要它（实测缺口）
 *
 * 「`VdfsProvider` 去样板」的处方（把单点分发推广成默认实现）要把
 * `symbio_platform::sdk::VdfsProvider` 从**一个方法**扩成**十个方法**。按当时全部门禁的口径算一遍：
 *
 * - `core-export-audit` C-001 / C-002：动的是那个符号**内部**，根出口一个字符没改；
 * - C-003：`VdfsProvider` 早就是多消费方导出，它数的是**符号表**（Map 的键），
 *   方法数不在其视野内——符号 +0，形状 ×10；
 * - `dead-code` / `core-naming` / `no-direct-call` / `mechanism-audit`：判据里都没有
 *   「一个 trait 有几个成员」这一项。
 *
 * ⇒ 一次把核心契约面扩到十倍、并在接口上多挂 9 个默认体的改动，**门禁全绿也能提交**。
 * 而这条纪律本仓早就写了：`SP-003 §5`「架构改动必须逐条论证『必需』」，登记条目
 * [提交纪律 5](../../docs/005-spec/003.md "SP-003")——它的判据写的是「论证不出即删（**人工核对**）」。
 * 于是「架构改动」的全部约束，取决于执行的人**记得**去核对；而批次执行时最不缺的就是
 * 合理化：「加 9 个方法是实现层的样板收敛，不算架构改动」。
 *
 * **本脚本把这条纪律从「记得去看」变成「改了就红」。** 它不判某个 trait 该不该宽——那是
 * 论证的事；它只保证：让核心形状变宽，必须显式触碰一处基线数字，并留下一条能被人打开的
 * 决策。红不红不由执行者判断。
 *
 * ## 为什么只有这几格（口径边界，别顺手加）
 *
 * - **不判行数**：契约加字段是数据变化，不属于形状变宽，
 *   行棘轮会对它红，那是误报；一个只会误报的守卫最后一定被人
 *   喂豁免喂到失效（本仓为此写过一整节，见 `core-export-audit.mjs` 的 W1 注）。
 * - **不判 `impl` 数 / 宏**：宏展开的形状静态读不到，判据面本来也不含这些。
 * - **枚举变体与 struct 字段（CS-009）当初明确「不顺手扩」，后来单独论证了一次**：
 *   原文写的是「变体**是**形状量，但它与 trait 宽度不是同一个失效面。要加就单独论证
 *   一次，不在本批顺手扩判据面」。DE-025  就是那次论证——`CapabilityMeta` 的字段、
 *   `Entity` 的变体都是这样长回来的，而 CS-001 一格都看不见。它因此是**第二组格**
 *   （`structFields` / `enumVariants`），不与 trait 三格混在一个基线里：两组量的失效面
 *   不同，混在一起会让「哪一格涨了」在数字里看不出来。
 *
 * ## 与既有判据的分工（一个事实只有一个 owner）
 *
 * | 谁 | 判什么 |
 * |---|---|
 * | 本脚本 | core 公共**形状**的量（三格）+ 放宽痕迹必须挂得住一条决策 |
 * | `core-export-audit`（C-001…C-003） | 根出口的**归属**：什么能出现在公共面上、谁在用 |
 * | `gate.d/35-baseline` | 基线数字本身**不得比上一版更松**（比对 git 基准版本）；本脚本的三格登记在它的 `RATCHETS` 清单里，`CORE_SHAPE_BASELINE` 的环境变量覆盖由它兜 |
 * | [提交纪律 5](../../docs/005-spec/003.md "SP-003") | 纪律**条文**本身，本脚本是它的判据执行方 |
 *
 * CS-002 与 `35-baseline` 各判半条：那边只发现「数字变松了」（红不红取决于有没有豁免注释），
 * 这边判「这条豁免**够不够格**」。两边合起来才是完整的「放宽 = 写决策」。
 *
 * ## 已知边界（写清楚，免得把绿灯当成证明）
 *
 * 判定基于**去注释、剔测试模块后的文本**，不是 AST：
 * - `pub trait` 必须写成 `pub trait <名>`（`pub unsafe trait` 读不到）；
 * - 宏生成的 trait / 成员读不到（本仓的 `define_string_key!` 生成的是 impl，不是 trait）；
 * - 成员签名扫描**不跟踪尖括号**（`->` 里那个 `>` 会把括号计数拖成负数）——代价是
 *   「泛型参数里带 `{`」这种罕见形状会被看成带默认体，**只会多数不会少数**，棘轮方向上安全；
 * - 它挡的是「顺手改宽」，不挡「刻意放宽」——后者正是 CS-002 要求留决策的原因。
 *
 * ## 用法
 *   node scripts/audits/arch-shape-audit.mjs              # 判定
 *   node scripts/audits/arch-shape-audit.mjs --verbose    # 逐 trait 形状 + 逐条内核事件名的消费方
 *   node scripts/audits/arch-shape-audit.mjs --churn      # 只出「近 50 次提交的内核改动占比」报告
 *   node scripts/audits/arch-shape-audit.mjs --root=<dir> # 指向别处的仓库（测试用）
 * 退出码：0 = 通过，1 = 违规。
 *
 * 环境变量 `CORE_SHAPE_BASELINE=<traits>:<methods>:<defaults>` **只给回归测试用**（真仓门禁
 * 不设）；它不动任何文件就能把上限放到天边，所以 `gate.d/35-baseline.mjs` 另判一次
 * 「覆盖值不得比默认值更松」。`VOCAB_BASELINE=<kernelEvents>:<cellsRows>` 同理；
 * `CORE_DATA_BASELINE=<structFields>:<enumVariants>` 同理。
 */

// 判据码命名空间（登记表 docs/004-ref/GATE_CODES.md 由这些行生成，判据见 gate-codes-audit.mjs）
// @ns CS core 形状
// @codes CS-001 CS-002 CS-003 CS-004 CS-005 CS-006 CS-008 CS-009 CS-010

import fs from 'node:fs'
import path from 'node:path'
import { execSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { red, yellow, green, dim } from '../color.mjs'
import { isTestFile, walk } from '../fs-walk.mjs'
import { blankComments, blankTestModules, matchBrace } from '../rust-scan.mjs'

const argv = process.argv.slice(2)
const VERBOSE = argv.includes('--verbose')
const CHURN = argv.includes('--churn')
const rootArg = argv.find((a) => a.startsWith('--root='))
const ROOT = rootArg
  ? path.resolve(rootArg.slice('--root='.length))
  : path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..')

/**
 * `--churn`：最近 N 次非 merge 提交里，`crates/symbio-platform/src/sdk/` 的改动占比。
 *
 * **报告，不设门禁**（[DE-023](../../docs/003-design/023-内核边界与扩展局部性.md "DE-023-内核边界与扩展局部性") A1）：
 * 单次提交的占比没有阈值可定——修 SDK 机制的提交本就该 100% 落在 SDK；判据是**走向**
 * （扩展类提交的 SDK 占比趋 0）。形状由 CS-001…CS-004 判，走向由本报告看，两者不互相冒充。
 *
 * 不落 `CURRENT.md`：那份事实表只收「离线可重生成的代码投影」（`facts/README.md`），
 * 而 git 历史每次提交都变——写进去会让门禁每轮都「修复 1 个文件」，把漂移判据淹掉。
 */
function printChurn(windowSize = 50) {
  let raw
  try {
    raw = execSync(`git log -${windowSize} --no-merges --numstat --format=%x1e`, {
      cwd: ROOT,
      encoding: 'utf8',
      maxBuffer: 32 * 1024 * 1024,
    })
  } catch {
    console.log(yellow('SDK 机制改动占比：`git log` 不可读（浅克隆 / 无 git），本节缺数'))
    return
  }
  let commits = 0
  let sdkCommits = 0
  let total = 0
  let sdkLines = 0
  let counted = false
  for (const line of raw.split('\n')) {
    if (line.trim() === '\x1e') {
      commits += 1
      counted = false
      continue
    }
    const m = line.match(/^(\d+|-)\t(\d+|-)\t(.+)$/)
    if (!m) continue
    const n = (m[1] === '-' ? 0 : Number(m[1])) + (m[2] === '-' ? 0 : Number(m[2]))
    total += n
    if (m[3].startsWith('crates/symbio-platform/src/sdk/')) {
      sdkLines += n
      if (!counted) {
        sdkCommits += 1
        counted = true
      }
    }
  }
  if (commits === 0) {
    console.log(yellow('SDK 机制改动占比：窗口内没有提交，本节缺数'))
    return
  }
  const pct = (a, b) => (b === 0 ? '0.0' : ((a / b) * 100).toFixed(1))
  console.log(`SDK 机制改动占比（最近 ${commits} 次非 merge 提交，报告不设门禁）`)
  console.log(
    `  动过 SDK 的提交：${sdkCommits} / ${commits}（${pct(sdkCommits, commits)}%）`,
  )
  console.log(`  SDK 改动行：${sdkLines} / ${total}（${pct(sdkLines, total)}%）`)
  console.log(dim('  判据是走向：扩展类提交的 SDK 占比应逐步趋 0。'))
}

if (CHURN) {
  printChurn()
  process.exit(0)
}

const SDK_REL = 'crates/symbio-platform/src/sdk'
/** 内核模块（ C2a）：文件集标记住 `mod.rs`（平台合并后 crate 根文件改名），与 sdk 模块的 `kernel.rs` 合并判定。 */
const KERNEL_REL = 'crates/symbio-platform/src/kernel'
/** 本脚本自己：CS-002 读它源码里的放宽痕迹 */
const SELF_REL = 'scripts/audits/arch-shape-audit.mjs'

/**
 * 形状基线（冻结值，决策与理由见 [](../../docs/003-design/001-核心架构.md "DE-001-核心架构")）。
 * 三格都是**上限**，只许降。数字本身不是判据，**改数字才是**：任何让形状变宽的改动都会
 * 撞红，而把它继续推下去只有一条路——改这一行的数字，那又会要求 CS-002 的一条
 * `core-shape-allow <格>: <当前理由>`，理由必须写清今天为什么需要放宽。
 * 于是「顺手把架构改宽一点」在机制上等于「写一份决策」，而不是「改一个数字」。
 *
 * ⚠️ 键序就是 `CORE_SHAPE_BASELINE` 的位置口径（`35-baseline` 的 env 覆盖判定按它 zip），
 * 也必须是 `35-baseline` 那条提取函数认的键名；任何一边单改都会红。
 */
// 内核四 trait 是**封闭语法**（DE-023 §1）：它们的形状只许收窄。
// 其余 trait 是域协议（Plugin / LlmAdapter / DeltaSink / …），随 B2/C 迁出内核，
// 不占这条棘轮——在那里加成员不等于「内核接缝变宽」。
//
// `ModelProvider` 于 `` 退出这一格：执行契约归 model 插件（`port.model` 是
// 环唯一认的那条边）。`Capability` 于 `` 退出这一格：工具即端口，执行契约归
// `PortExecutor`（住 sdk，随端口收集表走），内核只剩三个跨侧共用的接缝。这两次
// 都是**收窄**，因此不需要 `core-shape-allow`——那一格只对放宽有效。
const KERNEL_TRAITS = ['Store', 'Registry']

const SHAPE_BASELINE = process.env.CORE_SHAPE_BASELINE
  ? (() => {
      const [traits, methods, defaults] = process.env.CORE_SHAPE_BASELINE.split(':').map((n) => Number(n))
      return { traits, methods, defaults }
    })()
  : { traits: 2, methods: 6, defaults: 0 }

/**
 * CS-005 词汇棘轮（[DE-024](../../docs/003-design/024-能力横向扩充的通路.md "DE-024-能力横向扩充的通路") ）。
 *
 * 两格都只许降：
 * - `kernelEvents`：内核 `event/mod.rs` 里**业务事件**常量数（值是点分名、且不是协议五格）；
 * - `cellsRows`：`event/grid.rs` 的 `CELLS` 业务行数（不含协议五格）。该文件已随
 *    退役 —— 文件不在 ⇒ 0（目标值）；文件在 ⇒ 数它的业务行，基线 0，一行就红。
 *
 * 新事件从 `EventDecl` 进装配表，**不再需要动这两张表**。这两格的**目标是零**（DE-024 
 * 裁决三）：内核只该留协议五格，其余每一条业务名字都该随它的 owner 声明。眼下还没归零，
 * 是因为 core 仍有一条按名字读事实的投影/判据留在原地——那条读者是**待迁存量**，不是
 * 这条名字的归属证据（把「守卫要读」当成「名字该住内核」的裁决已被  撤回：守卫读的是
 * 格位与角色，词汇是数据，随 owner 交来）。逐条名字的出口见 DE-024 的  迁移路线。
 *
 * - 逐批迁出的明细（名字 / 常量 / `CELLS` 行的对应与计数）归 DE-024 的
 *   … 迁移路线与 `git log`；本处只留冻结值，不复述实施顺序。
 *
 * `VOCAB_BASELINE=<kernelEvents>:<cellsRows>` 与 `CORE_SHAPE_BASELINE` 同一条纪律：
 * 只给回归测试用，`35-baseline` 另判覆盖值不得比默认值更松。
 */
const VOCAB_BASELINE = process.env.VOCAB_BASELINE
  ? (() => {
      const [kernelEvents, cellsRows] = process.env.VOCAB_BASELINE.split(':').map((n) => Number(n))
      return { kernelEvents, cellsRows }
    })()
  : { kernelEvents: 0, cellsRows: 0 }

/**
 * CS-009 数据面棘轮（[DE-025](../../docs/003-design/025-能力包与扩展面.md "DE-025-能力包与扩展面") ）。
 *
 * 两格都只许降，量的是 core + kernel **生产代码**里的公共数据形状：
 *
 * - `structFields`：`pub struct` 的字段总数（含 tuple struct 的位置字段）；
 * - `enumVariants`：`pub enum` 的变体总数。
 *
 * ## 它补的是哪一块盲区
 *
 * CS-001 数 trait 数 / 成员数 / 默认体数，**数据面一格都看不见**：给
 * `CapabilityMeta` 加一个布尔位、给 `Entity` 加一个变体、给 `FactRole` 加一档角色，
 * 三次都是「内核变宽」，而三次都能全绿通过。 把这条翻过来——加一个变体要动
 * 基线数字，而动数字要求一条能打开的决策。
 *
 * ## 为什么不逐 struct / 逐 enum 设上限
 *
 * 逐项上限要求维护一张按名字的表，而那张表本身就是「加一个 struct 要改脚本」的
 * 又一处中心文件——正是本批要拆的形状。总量两格是**同一件事**的等价判据：任何
 * 新增都会抬高总数，而任何删除都会降下来（降下来时脚本提示同步基线，余量不白留）。
 * 逐项清单不进判据，只在 `--verbose` 里出，用来回答「涨的那一个是谁」。
 *
 * ## 口径边界（写清楚，免得把绿灯当证明）
 *
 * - 只认**完全 public**（`pub struct` / `pub enum`）：`pub(crate)` 不在公共面上；
 * - 私有模块里的 `pub` 项仍计入——与 CS-001 同一口径（它数 `pub trait` 也不看模块
 *   可见性），方向上只会多数、不会少数，棘轮安全；
 * - 字段 / 变体按**顶层逗号**切分：泛型参数、函数指针、属性里的逗号都靠括号深度跳过；
 * - 测试文件与 `#[cfg(test)]` 模块剔出判据面（夹具不是长期数据面）。
 *
 * `CORE_DATA_BASELINE=<structFields>:<enumVariants>` 与另外两条同一条纪律：只给回归
 * 测试用，`35-baseline` 另判覆盖值不得比默认值更松。
 */
// core-shape-allow enumVariants:  领域轴必须有一个扩展位——`Domain` 是一次性架构决策，换的是此后 notes / calendar 这类新领域的零 kernel diff；被否候选（`Entity` 改开放字符串会丢 F5 闭集、塞进 `Memory`/`Task` 会让读侧靠载荷猜）见 DE-025
// core-shape-allow structFields:  折叠的第二半只有 owner 知道——`ViewDecl::agg` 补的是「N 份读数怎么合成一个数」（分位数取法 / 率的可加性 / 合计的重排）；读方自己折是两份口径（）、跨插件调 owner 是 E-009、反序列化成同名类型是两个形状 owner，三条都堵死。可选字段而非新面：六条读数折叠共用，`None` 报 `NotAggregable` 不静默恒等，见 DE-025
// core-shape-allow structFields:  读数视图读的断言格没有格子可站——`AssertionRead`（3 格）+ `Frozen.assertion_reads`（1 格）是「有事件格位、没有事实声明」这一种读法的**报告名单**，与既有的 `overlaps` 同一条通道：冻结成功才存在、装载入口打日志、用例可查，不产生缺口。它补的是判据 3 的输入缺席（`FactDecl.fields` 不存在），不是放宽它——名字真拼错仍判 `UnknownFact`；被否候选（放宽 `OrphanFact` 会让可卸载的能力包变成 loop 的硬依赖，违反 T3）见 DE-024
// core-shape-allow structFields:  `AdrNewType.direct`(1) 是「这一类新建有没有草稿页」的唯一表态。它与同族的 `schema` 不可互相推断：智能体声明了 `schema`（动作区来自它）却仍要先开草稿页（草稿就是一张空对话面），群聊没有 schema 且不需要草稿（标题自动生成、之后就地在头部改名）。缺这一格只有两条歪路——前端按 `schema` 有无去猜（猜错的表现是「点开空目录被塞进一个真房间」或「对着一张零字段表单点保存」），或者在前端留一份「哪些类型直接建」的类型名清单（正是本轮拆掉的形状）。放进 `attributes` 没有载体（`AdrNewType` 不是节点），也不该用字符串键约定判新建形态。见 [009-资源树规范](../../docs/003-design/009-资源树规范.md "009-资源树规范") §9。基线钉到实测 615，不留余量。
// core-shape-allow enumVariants:  授权事实的域必须能说「跨轮」——`authz.granted/denied` 随  的写方迁移进端口执行体后，不再是轮内事实；挂 `Turn` 会逼新写方引用即将拆除的词根，turn-root 棘轮也会把写方迁移误判成新增 turn。`Scope` 只换这一族事实的格位（载荷 / 幂等键 / 行认领都不动）；被否候选（复用 `Control` / `Thread`）会让读侧靠载荷猜域，且 `authz.denied` 的 `StopsScope` 角色会被误读成控制面事实
// core-shape-allow structFields:  `AgentView` 是 `agent-config` 回体八格的唯一投影（端口交给环的交付值），八格逐字对应回体键名、改动即协议改动；它不是新增的数据面——随 P2-3b2-1（1069f346）从智能体插件的请求构造搬进 sdk，正是 `port=agent` 世界端口要求的那份「值」。既不能降 `pub(crate)`（消费方 loop 是另一个 crate），也不能合并进既有结构（八格只该有这一处形状，见 DE-048 / ）
//
// 330:193 → 545:240 不是放宽，是**换了一把尺子的量程**（）：本判据原扫
// `crates/symbio-platform/src/sdk`，… 把 20 个域搬进 `symbio-sdk` 之后，core 只剩
// 322 行、量的是残余；被搬走的每一格数据面都还在，只是换了地址。改指 sdk 之后
// 第一次实测 = 545 / 240，此后照旧只许降。545 → 546 是 `` 的 `ViewDecl::agg`
// 一格；546 → 550 是 `` 的报告名单（`AssertionRead` 3 格 + `Frozen` 1 格）
// ——两笔都各自有放宽行在上面，不是余量。531 → 539 是 `AgentView` 的八格随
// P2-3b2-1 搬进 sdk（放宽行在上面，）；它此前住在智能体插件的请求构造里，
// 不在本判据的扫描面内，搬进来的是同一份回体契约而不是新长出的数据面。
// core-shape-allow enumVariants:  effects/behaviors 整块搬进 sdk——Kind(2) / FileOp(4) /
// BeforeDecision(2) 共 8 格随注册表换地址。CS-009 只扫 sdk + kernel，这些枚举此前住
// plugin-api（不在扫描面），搬进来的是同一份类型闭包，不是新长出的数据面。
// core-shape-allow structFields:  context 整块搬进 sdk——ContextRequest(6) / ContextSection(4) / SectionFit(4) / LiveInputs(3) / RecallLine(3) / RecallFacts(2) / ContextProviderDecl(1) 共 23 格随注册表换地址，与  同一份类型闭包论证（Collect 实现在定义类型的 crate 生成，sdk 只依赖内核）。**另清存量余量**：搬迁前实测已是 529 而基线停在 539，那 10 格不是本批造成的，但留着会让下一次新增正好填进来（FA-002 / AD-002 同一条理由），故直接钉到搬后实测 552，不留余量。
// core-shape-allow enumVariants:  context 整块搬进 sdk——Cadence(2) / DelegateVerdict(3) 共 5 格随注册表换地址，此前住 plugin-api（不在 CS-009 扫描面）。搬的是同一份闭包，不是新长出的取值面。
// core-shape-allow structFields:  五个链接期注册表整块搬进 sdk——RetrievalRequest(2) / Retrieved(3) / Retrieval(2) / RetrieverDecl(1) / RowRequest(9) / ModelAsk(1) / RowDecl(1) / Settling(9) / Contribution(1) / ContributorDecl(1) / FactSourceOpenerDecl(1) / DriveTarget(11) / DriveBindingDecl(1) / DriveEntryDecl(1) 共 44 格随注册表换地址。与  /  同一份类型闭包论证（Collect 实现在定义类型的 crate 生成，sdk 只依赖内核）；此前住 plugin-api，不在 CS-009 扫描面。
// core-shape-allow enumVariants:  五个链接期注册表整块搬进 sdk——RowStep(2) / RowReply(2) / SettleFace(2) 共 6 格随注册表换地址，此前住 plugin-api（不在 CS-009 扫描面）。搬的是同一份闭包。
// core-shape-allow structFields:  冻结声明表整块搬进 sdk——DeclarationsDecl(2：`owner` / `make`) 随注册表换地址，此前住 plugin-api（不在 CS-009 扫描面）。与  /  /  同一份类型闭包论证（`inventory::collect!` 的 `Collect` 实现在定义类型的 crate 生成，sdk 只依赖内核）；词汇层回落表（`events.rs`）按 CS-008 / CP-004 留在 plugin-api，没有随行。
// core-shape-allow structFields:  报表登记面整块搬进 sdk——ReportDecl(8：`owner` / `slot` / `order` / `views` / `fleet` / `render` / `fleet_render` / `panel`) / ReportCtx(3：`principal` / `cap` / `readable`) 共 11 格随注册表换地址，此前住 plugin-api（不在 CS-009 扫描面）。与  /  /  同一份类型闭包论证（`inventory::collect!` 实现在定义类型的 crate 生成，读侧要冻结声明表，sdk 只依赖内核）。
// core-shape-allow enumVariants:  报表登记面整块搬进 sdk——ReportError(6：`EmptySlot` / `EmptyViews` / `EmptyViewName` / `EmptyFleet` / `DuplicateSlot` / `DuplicateView`) / ViewUnavailable(2：`NotSealed` / `Unknown`) 共 8 格随读口换地址，此前住 plugin-api（不在 CS-009 扫描面）。搬的是同一份闭包。
// core-shape-allow structFields:  端口注册面与执行契约整面搬进 sdk——PortCapabilities(3：`streaming` / `cancel` / `idempotent`) / PortInput(2：`port` / `payload`) / PortFact(4：`id` / `port` / `kind` / `payload`) / PortExecContext(11：`abort` / `idempotency_key` / `sink` / `emit` / `ctx` / `subject` / `group` / `agent_id` / `origin` / `scratch_dir` / `reader`，`source` 随行) / PortExecHandles(5：`ctx` / `scratch_dir` / `sink` / `agent_id` / `source`) / PortFactEmit(1) / PortReply(2：`messages` / `links`) / PortOutcome(4：`authz` / `facts` / `error` / `reply`) / PendingPrompt(3：`text` / `prompt` / `failure_kind`) / PortPayload(1) 共 33 格随门面减负换地址。此前住 plugin-api/port.rs（不在 CS-009 扫描面），FA-001 只许门面自有实现降（ ②：门面 476→34 行）；搬的是同一份端口契约，不是新长出的数据面。基线钉到搬后实测 615，不留余量。
// core-shape-allow structFields:  `when_no_open` 的谓词要从「整条端口」放宽为「作用域」——`NoOpenScope`(2：`port` / `ids`) 是「端口干净才欠」的**同一件事的两半**，单格 `String` 表达不了「只认这一批债 id」，而那正是  要求的「本次调用集合收束」（一笔迟归的旧调用债不该把这一轮的续跑一起拖住）。两格折不开：折成元组塞回原字段，调用方各拼一半，`covers()` 这个唯一判据就无处安放；降 `pub(crate)` 不行——读它的两侧是环（`symbio-plugin-loop`）与申报方插件（跨 crate）。它补的是**新判据能力**，不是新长出的业务数据面：没有新增世界域名 / 端口名 / 事实名，也没有改动为某个插件开的口子。基线钉到实测 617，不留余量。
// core-shape-allow structFields:  智能体级插件数据目录随驱动目标交回——`DriveTarget::agent_dir`(1) 是「智能体插件按唯一布局解析、宿主按值挂进本轮 ctx」的值面出口（memory 的智能体记忆据此落位）；能力面不得自己拼智能体存储路径，也不得拿它开事实源（），所以它必须住在驱动目标这个装订点而不是让执行体反查。旧 `workdir` 保持不动：scratch_dir 的来源还在它身上。基线钉到实测 609，不留余量。
// core-shape-allow structFields:  图标内容由插件自给、前端直接渲染——`PluginMeta.icon` 这个字段早已存在却运行期零消费（插件管理列表一律退成齿轮本轮修的正是它），接上消费端要两个投影载体：`PluginIdentity.icon`（manifest `plugin_icon` 的读口，与 title/description/version/author 同构，停用插件也读得到）与 `PluginEntry.icon`（列表 `entry_node` 据此把 SVG 内容写进节点顶层属性）。两格承载的是插件自给的一段 SVG 图元串，不是新业务数据面——没有新增世界域名 / 端口名 / 事实名；图形资产全在每个插件自己的 `with_icon(r#"..."#)` 里，前端零字典直接渲染。被否候选「插件只给名字、前端维护名字→图字典」会让图形资产仍留在前端，违背「内容由插件提供」；「后端托管 SVG 库按名取」同样把内容挪出插件并触碰 plugin-api 转发棘轮。基线钉到实测 611，不留余量。
// core-shape-allow structFields:  沙箱意图事实的两格——`SandboxFact{kind, value}` 是工具向沙箱提交「这一次调用干了什么」的唯一数据载体（讨论稿 §1.6 / DE-058）。kind 是开放字符串（工具自报新种类，沙箱按 kind 配规则），value 是工具归一化后的语义值（沙箱只匹配、不解析语法）。两格折不开：合并成单字段就把「事实种类」与「事实值」压扁，沙箱无法按 kind 配规则；降 pub(crate) 不行——写方是各工具插件、读方是沙箱插件，跨 crate 且插件互不可见（E-009），只能经门面共用这一形状。它没有新增世界域名 / 端口名 / 事实名，也不是为某个插件开的口子——是被调用执行环境的通用载荷形状。
// core-shape-allow structFields:  智能体选档 id 随两条既有装订点交回——`Request.sandbox_id`（智能体输入协议）与 `DriveTarget.sandbox_id`（驱动目标）各一格，与同结构里的 `provider_id` / `mode` / `risk_level` 同形：智能体只在输入里带一个沙箱 id，宿主按它挂进 ctx、沙箱引擎据此按 id 解析档案与审批参数。它不是新数据面：值仍是普通字符串，走的是既有的 req>metadata>默认 回退链，替换的正是同一结构里退场的 mode/risk 两格（后端保留兼容回退，前端不再展示）。基线钉到实测 615，不留余量。
// core-shape-allow structFields:  详情表格列是通用对象数组编辑契约——`DetailColumn{key,label,widget,options,default,placeholder}` 六格是插件声明一列「叫什么 / 显示什么 / 用什么控件编辑 / 候选值 / 默认值 / 占位提示」的最小形状，六格折不开（少 `options` 就无法渲染枚举列、少 `default` 就无法预填合法首行）；降 pub(crate) 不行——写方是声明表格的插件（沙箱）、读方是前端表单机制经门面镜像，跨 crate 且插件互不可见（E-009）。它没有新增世界域名 / 端口名 / 事实名，也不是为某个插件开的口子——任何插件编辑对象数组都复用同一列契约（DE-059）。
// core-shape-allow structFields:  `DetailField.columns`(1) 是上述列契约在字段上的唯一挂载点——`table` widget 的列定义只能随字段声明走，不能塞进 `options`（那是标量选项候选值，语义不同），也不能新增「沙箱规则字段」之类的专用类型（会让表单机制反向依赖插件业务词，正是  否定的方向）。一格承载的是「这一列数组字段每行的列结构」，与 widget 字符串配套，机制层不含任何业务词。基线钉到实测 622，不留余量。
// core-shape-allow structFields:  同一次沙箱裁决的七格回体 `SandboxDecision` 与私有凭据载体 `ApprovalGrant` 各一格，是授权双方必须共同消费的完整快照和一次性凭据形状：缺许可/风险/拦截/审批模式/阈值/版本/原因任一项都会迫使执行闸门再次读策略或猜失败原因，重新引入  要消除的跨版本组合；凭据不能降为私有类型，因为签发方 tool 与消费方 collectors 跨 crate。八格承载的是通用授权结果，不含工具清单、路径策略或业务字段。基线钉到实测 630，不留余量。
// core-shape-allow structFields:  请求级宿主执行绑定随异步事实驱动显式传递——`DriveTarget.port_bindings`(1) 是 worker 的内部启动口跨 append / kick / drain 任务边界唯一可见的装订点；绑定只能由请求快照经事实源携带，不能依赖调用栈或进程级全局状态，也不能降为私有字段（生产消费方 host 与声明方 agent 跨 crate）。它只承载执行出口，不改变授权、审批或沙箱策略，也不是新业务数据面。基线钉到实测 631，不留余量。
// core-shape-allow enumVariants:  `VdfsCaller::{Manager, Model}` 两格是宿主注入的进程内可信主体闭集：管理写入与模型文件访问必须可区分，且未知主体失败关闭；复用布尔或字符串都能由模型载荷伪造，开放枚举又失去闭集。它只表达调用来源，不认插件 id 或 VDFS 操作。基线钉到实测 258，不留余量。
// core-shape-allow structFields:  默认收集器整组从 providers 迁入 sdk——DefaultToolVisitor 的 rows/families 两格随既有实现换地址进入 CS-009 扫描面，没有新增类型、字段或业务词汇；GatedExecutor 收为 crate 内部实现，其执行状态不再占公共数据面。当前基线钉到迁后实测 609，不留余量。
// 2026-11-16（）：实测已收到 608（614 是  /  时点的上限），基线同批
// 钉到 608——余量不白留给下一次新增。2026-11-20（）：608 → 609，`DriveTarget`
// 增 `agent_dir` 一格（放宽行见上）。2026-11-21（）：609 → 611，图标自报的两个投影载体（放宽行见上）。2026-11-23（）：611 → 613，`SandboxFact` 的两格意图事实（放宽行见上）；同日 613 → 615，`Request.sandbox_id` / `DriveTarget.sandbox_id` 两格随智能体选档入装订点（放宽行见上）。2026-11-24（）：615 → 622，`DetailColumn` 六格 + `DetailField.columns` 一格随通用表格 widget 入数据面（放宽行见上）。同日（）：622 → 630，`SandboxDecision` 七格 + `ApprovalGrant` 一格；枚举 256 → 258，`VdfsCaller` 两格（放宽行见上），此后照旧只许降。2026-11-28（）：609 → 613，审批策略协议四格（放宽行见上）。2026-12-01（）：613 → 615，`PluginMeta.home_route` 与 `VdfsNode.deletable` 各一格（放宽行见上）。2026-12-01（）：615 → 614，`PluginMeta.home_route` 随直达路由机制整体下线一并退场（群聊不再走 `/chat` 整页工作区，而是三栏工作台里 `ext = room` 的工作区资源），只剩 `VdfsNode.deletable` 一格。
// core-shape-allow structFields:  审批策略协议需要四格——`PolicyBinding{profile_id, revision}` 两格把一次性批准绑到档案快照（删档重建不得复用、无关档案变化不得失效），`ApprovalEvaluation` 与 `ApprovalScopes` 各一格不透明 tuple 把策略裁决与服务端授权范围交给跨 crate 的平台/前端；内部表示均为私有 enum / 位集，不认工具名、路径策略或业务词。降 pub(crate) 跨不过 crate，折成一格必丢一条约束；决策见 [DE-058](../../docs/003-design/058-沙箱机制.md "DE-058-沙箱机制") D-001。基线钉到实测 613，不留余量。
// core-shape-allow structFields:  挂载点自报的能力位——`VdfsNode.deletable`(1) 是 provider 对「本节点可删」的唯一表态（`VdfsNode::undeletable`），与同族机制位 `hidden` 同形；放进 `attributes` 会让访问层靠字符串键约定判能力，而能力只该由类型承载、不该靠键名猜（单例资源给不出删除入口的判据见 [009-资源树规范](../../docs/003-design/009-资源树规范.md "009-资源树规范") §3.2）。这一格没有新增世界域名 / 端口名 / 事实名，也不含任何业务词。基线钉到实测 614，不留余量。
// core-shape-allow structFields:  「地址 + 动作」协议把 VDFS 一动作一契约搬进契约层——`vdfs_list::Request`(3) / `vdfs_write::Request`(1) / `vdfs_delete::Request`(1) / `vdfs_action::Request`(2)、响应形状 `vdfs_list::Response`(3) / `vdfs_write::Response`(2) / `vdfs_action::Response`，以及共享投影契约 `ProjectToolsRequest`(1)，共 10 格进入扫描面。这些是插件 ABI 的**纯形状面**：每个字段都有唯一消费方（前端信封 / LLM 工具 / 复合容器），折成一格必丢一条协议约束、降可见性跨不过 crate；设计见 [009-资源树规范](../../docs/003-design/009-资源树规范.md "009-资源树规范") §2.1 / §6。基线钉到实测 625，不留余量。
// core-shape-allow structFields:  一动作一模块收口（DE-009-资源树规范 §6.2）把动作形状从通用信封与插件私有处搬进契约层，净 +16 格，**全是搬迁、零新增业务数据面**。逐条：通用 `vdfs.action` 信封退役 −6（`vdfs_action::Request{action,payload}` 2 格拆进各动作模块、`vdfs_action::Response{action,ok,message,data}` 4 格去掉回显的 `action` 后由 `action::Outcome{ok,message,data}` 3 格统一承载）；`RoomNotice`(1) 拆成 `chat_notify::Request{room_id}`(1) 与 `chat_room_deleted::Request{room_id}`(1)，与旧通知同一载荷、只是按事件分成两个动作；`message_post` 的 `ImageUpload`(3)/`Request`(5: text/principal_id/images/quote/mentions)/`Response`(2: seq/id) 与 `chat_progress::Request`(4) 是从 chat 插件私有 `actions.rs` 的 `SendRequest`/`SendResponse`/`ImageUpload`/`ProgressRequest` **逐字搬入**（字段逐个一致，diff 可核），调用方 agent 与实现方 chat 从此共用一份形状；`plugin_registry::Request`(1: name) 与 `vdfs_export`/`vdfs_import`/`vdfs_test::Request`(各 1) 是信封动词升级为独立动作后各自持有的请求形状。每格此前都存在、且各有 ≥2 个真实消费方（见协议镜像别名与门面基线论证）；没有新增世界域名 / 端口名 / 事实名。设计见 [DE-009-资源树规范](../../docs/003-design/009-资源树规范.md "DE-009-资源树规范") §6.2：请求与回包形状都归契约层、provider 回包统一为 Outcome。基线钉到实测 641，不留余量。
// core-shape-allow structFields:  智能体身份收成一个值——`AgentHome`(3：`addr` / `store` / `work`) 替掉三个并存的作用域键（实例 id、物理目录、智能体视图）与工作区视图。`addr` 是跨插件唯一的身份表达（省掉就只剩裸 id，消费方又会拿它拼路径）；两个视图的相对根不同（智能体数据根 / `work/` 段），合成一格会逼读方自己认段名 `AGENT_WORK_SEGMENT`；也不能靠「取地址再问 provider」凑——那等于把注入点复制到每个读者。三格各挡一条歧义，见 [DE-057](../../docs/003-design/057-作用域VDFS存储机制.md "DE-057-作用域VDFS存储机制") §三格是下限。基线钉到实测 642，不留余量（钩子契约去掉智能体 id、审批绑定格由 id 换主体名各减一格）。
// 2026-12-05（资源地址化收口）：642 → 634，`Principal` 的旧解码中转与 `from_legacy`
// 读侧形状退役，主体地址单值化后数据面净减；账本只许降，基线随实测收平。
// 2026-12-09（成员关系回归标准动作）：642 → 641，`chat_join::Request` 随专用动作退役
// （加入 = 向成员集合写入，退出 = 删除成员地址），账本只许降，基线随实测收平。
// 2026-12-09（读游标回归标准资源）：641 → 637，`chat_watermark_read` 的 2 格与
// `chat_watermark_write` 的 2 格随专用动作退役（水位 = 直接读写成员状态资源）。
// 2026-12-09（树形展开归调用层）：637 → 635，`vdfs_tree::Request`（depth / limit）随
// 非原子动作退役——它只是逐层 `vdfs.list` 的组合，归调用方自己做。
// 2026-12-14（参与方归地址面）：635 → 637，`participant::Participant`（8 格）与
// `participant::Membership`（3 格）进入契约层，替换 `participants.list` 动作载荷与
// chat / profile 两份私有同形结构（净 +11，同时清掉 9 格存量余量）。
// core-shape-allow structFields:  参与方节点形状收进契约层是「谁 / 叫什么 / 怎么写 /
// 成员策略」的最小映射：生产方（agent / profile）与消费方（chat）共用同一份，
// 不再各写一份同形结构；字段全部是通用身份与策略，无业务词、无插件 id。
// 2026-12-14（删除没有深度开关）：637 → 636，`vdfs_delete::Request`（recursive 1 格）
// 退役——删除一个节点就是连同它的整棵子树一起删，「删多深」不是调用方能选的事；
// 该动作回到 key-only，不再占数据面。账本只许降，基线随实测收平。
const DATA_BASELINE = process.env.CORE_DATA_BASELINE
  ? (() => {
      const [structFields, enumVariants] = process.env.CORE_DATA_BASELINE.split(':').map((n) => Number(n))
      return { structFields, enumVariants }
    })()
  : { structFields: 636, enumVariants: 249 }

const CELL_LABEL = {
  traits: '`pub trait` 数（接缝数）',
  methods: '`fn` 成员总数（契约面宽度）',
  defaults: '带默认体的成员数（接口上的实现）',
}

/** 放宽痕迹的读法：与 `35-baseline` 的 `waiverReader('core-shape-allow')` 同一条拼写约定 */
const WAIVER_RE = /^ {0,2}\/\/\s*core-shape-allow\s+([A-Za-z0-9_]+)\s*:\s*(\S[^\n]*)$/gm

const errors = []
const report = (rule, msg) => errors.push({ rule, msg })

// ==================== 读形状 ====================

/**
 * 数一个 trait 体的形状（体已剥掉外层花括号）。
 *
 * 成员 = 深度 0 上的 `fn`；「带默认体」= 该 `fn` 的签名以 `{` 收尾而不是 `;`。命中默认体后
 * 用 `matchBrace` 跳过整个体，否则体内的 `fn`（闭包 / 局部函数）会被当成成员。
 */
function traitShape(body) {
  let fns = 0
  let defaults = 0
  let depth = 0
  for (let i = 0; i < body.length; i++) {
    const c = body[i]
    if (c === '{' || c === '(' || c === '[') {
      depth++
      continue
    }
    if (c === '}' || c === ')' || c === ']') {
      depth--
      continue
    }
    if (depth !== 0 || c !== 'f' || !body.startsWith('fn', i)) continue
    if (!/[^A-Za-z0-9_]/.test(body[i - 1] ?? ' ')) continue
    const m = /^fn\s+([A-Za-z0-9_]+)/.exec(body.slice(i))
    if (!m) continue
    fns++
    let d = 0
    let open = -1
    for (let j = i + 2; j < body.length; j++) {
      const k = body[j]
      if (k === '(' || k === '[') d++
      else if (k === ')' || k === ']') d--
      else if (d === 0 && k === '{') {
        open = j
        break
      } else if (d === 0 && k === ';') break
    }
    if (open >= 0) {
      defaults++
      i = matchBrace(body, open)
    }
  }
  return { fns, defaults }
}

/**
 * 内核文件集：`core-kernel-files:` 标记是**唯一声明处**。
 *
 * 为什么按文件而不是按目录：内核是**语法**的集合，语法声明散在域文件里
 * （`capability/mod.rs` 有 `Capability`/`Registry`，`vdfs/access.rs` 有访问位词法），
 * 按目录划会把整个域的行为也算进内核。文件集只回答「哪几个文件是内核边界」。
 *
 * C2a 之后标记分居两处：`symbio_sdk/kernel.rs`（仍在 core 的语法）与
 * `crates/symbio-platform/src/kernel/mod.rs`（已搬进内核 crate 的子集）。合并后的文件集才是判据范围。
 *
 * 夹具仓库没有门面 ⇒ 返回 null，退回全 core 口径（夹具只验棘轮本身）。
 */
function readKernelScope(dir, fileName) {
  const file = path.join(dir, fileName)
  if (!fs.existsSync(file)) return null
  const m = fs.readFileSync(file, 'utf8').match(/^[ \t]*\/\/[ \t]*core-kernel-files:[ \t]*(.+)$/m)
  if (!m) return null
  const rels = m[1].trim().split(/\s+/).filter(Boolean)
  const abs = new Set()
  const missing = []
  for (const rel of rels) {
    const p = path.join(dir, rel)
    if (!fs.existsSync(p)) missing.push(rel)
    abs.add(p)
  }
  return { rels, abs, missing }
}

/**
 * core 生产侧每个 `pub trait` 的形状。
 *
 * 测试文件与 `#[cfg(test)]` 模块都不算——口径与 `core-export-audit` C-003 一致：
 * **测试不是架构消费方**，测试里的 trait 形状也不是长期接口。
 * 传入内核文件集时只量内核（`kernelScope` 之外的文件是域行为，随 C 迁出）。
 */
function measureCoreShape(sdkDir, kernelFiles = null) {
  const all = []
  for (const file of walk(sdkDir)) {
    if (!file.endsWith('.rs') || isTestFile(file)) continue
    if (kernelFiles && !kernelFiles.has(file)) continue
    const txt = blankTestModules(blankComments(fs.readFileSync(file, 'utf8')).join('\n'))
    for (const m of txt.matchAll(/\bpub\s+trait\s+([A-Za-z0-9_]+)/g)) {
      const open = txt.indexOf('{', m.index)
      if (open < 0) continue
      const body = txt.slice(open + 1, matchBrace(txt, open))
      all.push({
        name: m[1],
        file: path.relative(ROOT, file).split(path.sep).join('/'),
        ...traitShape(body),
      })
    }
  }
  const rows = all.filter((r) => KERNEL_TRAITS.includes(r.name))
  rows.sort((a, b) => b.fns - a.fns || a.name.localeCompare(b.name))
  return {
    rows,
    all,
    values: {
      traits: rows.length,
      methods: rows.reduce((s, r) => s + r.fns, 0),
      defaults: rows.reduce((s, r) => s + r.defaults, 0),
    },
  }
}

/** 合并多个扫描根的 trait 形状（C2a 起内核横跨 core 与 kernel 两个 crate）。 */
function mergeShapes(parts) {
  return {
    rows: parts.flatMap((p) => p.rows),
    all: parts.flatMap((p) => p.all),
    values: {
      traits: parts.reduce((n, p) => n + p.values.traits, 0),
      methods: parts.reduce((n, p) => n + p.values.methods, 0),
      defaults: parts.reduce((n, p) => n + p.values.defaults, 0),
    },
  }
}

/**
 * 按**顶层逗号**切分（CS-009 的读法）。
 *
 * 逗号在下面几种位置时不是分隔符，全部靠深度跳过：泛型实参 `BTreeMap<K, V>`、
 * 函数指针 `fn(u8, u8) -> u8`、数组 `[u8; 2]`、字段属性 `#[serde(default, skip)]`。
 * `->` 里的 `>` 不算尖括号收尾（否则 `fn() -> u8` 之后整个深度的符号会翻负）。
 */
function topLevelSegments(body) {
  const out = []
  let depth = 0
  let start = 0
  for (let i = 0; i < body.length; i++) {
    const c = body[i]
    if (c === '<') depth++
    else if (c === '>') {
      if (body[i - 1] !== '-') depth--
    } else if (c === '(' || c === '[' || c === '{') depth++
    else if (c === ')' || c === ']' || c === '}') depth--
    else if (c === ',' && depth === 0) {
      out.push(body.slice(start, i))
      start = i + 1
    }
  }
  out.push(body.slice(start))
  return out.map((s) => s.trim()).filter(Boolean)
}

/**
 * 配对圆括号（tuple struct 的位置字段用）。
 *
 * 为什么不复用 `matchBrace`：那个只数花括号——从 `(` 出发会一路跑到**文件里下一个**
 * `{…}` 的收尾，把整个后续代码都当成字段（实测：`pub struct Pair(u8, u8);` 后面
 * 还有一个带体的 struct 时，字段数会被读成 3）。
 */
function matchParen(txt, openIdx) {
  let depth = 0
  for (let p = openIdx; p < txt.length; p++) {
    const c = txt[p]
    if (c === '(') depth++
    else if (c === ')') {
      depth--
      if (depth === 0) return p
    }
  }
  return txt.length
}

/**
 * core + kernel 生产侧的公共数据形状（CS-009）：逐个 `pub struct` / `pub enum` 量，
 * 汇总成两格。
 *
 * 与 `measureCoreShape` 分开的理由是**判据面不同**：那个只量内核文件集里的 trait，
 * 这个量两个 crate 的全部公共数据面（`pub(crate)` 不算——它不在公共面上）。合并成
 * 一个函数会让两组量的范围混在一处，而它们本来就该各自可读。
 */
function measureDataSurface(dir) {
  const rows = []
  for (const file of walk(dir)) {
    if (!file.endsWith('.rs') || isTestFile(file)) continue
    const txt = blankTestModules(blankComments(fs.readFileSync(file, 'utf8')).join('\n'))
    const rel = path.relative(ROOT, file).split(path.sep).join('/')
    for (const m of txt.matchAll(/\bpub\s+struct\s+([A-Za-z0-9_]+)/g)) {
      const open = txt.indexOf('{', m.index)
      const semi = txt.indexOf(';', m.index)
      const paren = txt.indexOf('(', m.index)
      // tuple struct：`pub struct Foo(u8, u8);`——位置字段同样进公共面。
      if (paren >= 0 && (open < 0 || paren < open) && (semi < 0 || paren < semi)) {
        const close = matchParen(txt, paren)
        rows.push({
          kind: 'struct',
          name: m[1],
          n: topLevelSegments(txt.slice(paren + 1, close)).length,
          file: rel,
        })
        continue
      }
      // `pub struct Foo;`（单元结构体）与声明到别处的写法：零字段，不计入（读不到体）。
      if (open < 0 || (semi >= 0 && semi < open)) continue
      const body = txt.slice(open + 1, matchBrace(txt, open))
      rows.push({ kind: 'struct', name: m[1], n: topLevelSegments(body).length, file: rel })
    }
    for (const m of txt.matchAll(/\bpub\s+enum\s+([A-Za-z0-9_]+)/g)) {
      const open = txt.indexOf('{', m.index)
      if (open < 0) continue
      const body = txt.slice(open + 1, matchBrace(txt, open))
      rows.push({ kind: 'enum', name: m[1], n: topLevelSegments(body).length, file: rel })
    }
  }
  return rows
}

const sdkDir = path.join(ROOT, SDK_REL)
if (!fs.existsSync(path.join(sdkDir, 'mod.rs'))) {
  console.error(red(`✗ 读不出 core 范围：${SDK_REL}/mod.rs 不存在（root=${ROOT}）—— 判据没有输入，宁红不静默`))
  process.exit(1)
}
const kernelDir = path.join(ROOT, KERNEL_REL)
// 契约层（）：纯形状 crate，它的 pub struct / enum 与内核数据面同一条棘轮——
// 纯形状的公共面只许降。批 1 把 `dialog` / `llm`（26 字段 / 5 变体）搬出 sdk 时基线没有
// 下调，这份余量在 sdk+kernel 口径下一直悬着；契约层入扫后实测回到 615/256 = 基线，
// 余量清零。搬地址不是新增长（ /  同一份类型闭包论证）。
const contractDir = path.join(ROOT, 'crates/symbio-platform/src/contract')
const scanDirs = [
  sdkDir,
  ...(fs.existsSync(path.join(kernelDir, 'mod.rs')) ? [kernelDir] : []),
  ...(fs.existsSync(path.join(contractDir, 'mod.rs')) ? [contractDir] : []),
]
const scopes = [
  readKernelScope(sdkDir, 'kernel.rs'),
  scanDirs.includes(kernelDir) ? readKernelScope(kernelDir, 'mod.rs') : null,
].filter(Boolean)
// 没有门面（夹具仓库）⇒ 退回全 core 口径；有门面则只量文件集的并集。
const kernelAbs = scopes.length > 0 ? new Set(scopes.flatMap((s) => [...s.abs])) : null
const kernelMissing = scopes.flatMap((s) => s.missing)
if (kernelMissing.length > 0) {
  report(
    'CS-004',
    `内核文件集指向不存在的文件：${kernelMissing.join(' / ')} —— 门面声明的边界必须可解析，` +
      '否则 CS-001 / CS-004 会在一个缩小了的范围上恒绿（宁红不静默）',
  )
}
const shape = mergeShapes(scanDirs.map((d) => measureCoreShape(d, kernelAbs)))

// 封闭语法里少一个 trait 不是「收窄成功」，是判据失去输入：宁红不静默。
// 夹具仓库（没有宿主侧插件域）只造一两个 trait 验棘轮本身，不要求凑齐五格。
//
// 标记物取 `symbio-sdk/src/plugin/`：它是**宿主侧插件域**（目录 / 清单 / 遍历端点），
// 只有真仓有。拆分之前标记取自壳里的装配清单，那批改动把它替换成了常量 `false`——于是「五格齐全」与 CS-004 的字面量回流**同时静默失效**，
// 门禁全绿而两条判据没跑。回归测试（CS-004 那条）是唯一抓住它的地方。
const hasPlugins = fs.existsSync(path.join(ROOT, 'crates/symbio-platform/src/sdk/plugin/mod.rs'))
if (hasPlugins) {
  for (const name of KERNEL_TRAITS) {
    if (!shape.rows.some((r) => r.name === name)) {
      report('CS-001', `内核 trait \`${name}\` 读不出来——封闭语法被删/改名，棘轮失去一格输入`)
    }
  }
}

// ==================== CS-001 形状棘轮 ====================

for (const [key, cap] of Object.entries(SHAPE_BASELINE)) {
  if (!Object.hasOwn(shape.values, key)) {
    report('CS-001', `基线里有一格 \`${key}\` 不是形状量（只有 ${Object.keys(shape.values).join(' / ')}）`)
    continue
  }
  if (!Number.isFinite(cap)) {
    report('CS-001', `基线格 \`${key}\` 不是数字（${cap}）—— 判据读不出即失效，宁红不静默`)
    continue
  }
  const now = shape.values[key]
  if (now > cap) {
    report(
      'CS-001',
      `核心形状变宽：${CELL_LABEL[key]} 实测 ${now} > 基线 ${cap} —— symbio_kernel 的公共形状只许收窄。` +
        `要让这一步成立，先在 \`docs/003-design/\` 立一条决策（\`### D-NNN\`）逐条论证「必需」（SP-003 §5；` +
        `被这份棘轮钉住的先例见 ），再在基线旁写 core-shape-allow ${key}: <当前理由>。逐 trait 清单：--verbose`,
    )
  }
}

// ==================== CS-009 数据面棘轮 ====================

const dataRows = scanDirs.flatMap((d) => measureDataSurface(d))
const dataValues = {
  structFields: dataRows.filter((r) => r.kind === 'struct').reduce((s, r) => s + r.n, 0),
  enumVariants: dataRows.filter((r) => r.kind === 'enum').reduce((s, r) => s + r.n, 0),
}
const DATA_CELL_LABEL = {
  structFields: '`pub struct` 字段总数（公共数据面宽度）',
  enumVariants: '`pub enum` 变体总数（封闭取值面的宽度）',
}

for (const [key, cap] of Object.entries(DATA_BASELINE)) {
  if (!Object.hasOwn(dataValues, key)) {
    report('CS-009', `基线里有一格 \`${key}\` 不是数据面量（只有 ${Object.keys(dataValues).join(' / ')}）`)
    continue
  }
  if (!Number.isFinite(cap)) {
    report('CS-009', `基线格 \`${key}\` 不是数字（${cap}）—— 判据读不出即失效，宁红不静默`)
    continue
  }
  const now = dataValues[key]
  if (now > cap) {
    report(
      'CS-009',
      `内核数据面变宽：${DATA_CELL_LABEL[key]} 实测 ${now} > 基线 ${cap} —— ` +
        'core / kernel 的公共数据面只许降。新领域用 `Entity::Domain` 扩展位（DE-025 ），' +
        '新行为用 `CapabilityMeta.behaviors` 开放集合，都不该往内核加变体或字段。' +
        `确需放宽：先在 \`docs/003-design/\` 立一条决策逐条论证「必需」，再在基线旁写 ` +
        `core-shape-allow ${key}: <当前理由>。逐项清单：--verbose`,
    )
  }
}

// ==================== CS-002 放宽必须挂得住一条决策 ====================

/**
 * 读本脚本**自己**源码里那几行放宽痕迹。
 *
 * 为什么要读自己：棘轮的放宽口就是「把 SHAPE_BASELINE 的数字改大」这一行，而那一行的
 * 合法性（有没有挂得住的决策）只有它自己知道。`35-baseline` 比对的是基准版本的数字，
 * 它只知道「变松了、旁边有没有注释」；注释**够不够格**在这里判——两半合起来才是
 * 「放宽 = 写一份能打开的决策」。
 *
 * 夹具仓库里可能没有本脚本 ⇒ 读不到就跳过（与 `core-surface` 的 `walk` 同一约定：
 * 路径不存在不是违规）。
 */
const waivers = []
const selfPath = path.join(ROOT, SELF_REL)
// 放宽口有两个基线对象（形状三格 + 数据两格），键名不重名；豁免注释只写格名，
// 因此校验面取并集——`core-shape-allow enumVariants:  …` 与
// `core-shape-allow methods:  …` 走同一条判定。
const WAIVABLE_KEYS = [...Object.keys(SHAPE_BASELINE), ...Object.keys(DATA_BASELINE)]
if (fs.existsSync(selfPath)) {
  const selfText = fs.readFileSync(selfPath, 'utf8').replace(/\r\n/g, '\n')
  for (const m of selfText.matchAll(WAIVER_RE)) {
    const [, key, rawReason] = m
    const reason = rawReason.trim()
    waivers.push({ key, reason })
    if (!WAIVABLE_KEYS.includes(key)) {
      report('CS-002', `\`core-shape-allow ${key}\` 放宽的不是基线的格（只有 ${WAIVABLE_KEYS.join(' / ')}）`)
      continue
    }
    if (reason.length < 20) {
      report(
        'CS-002',
        `放宽 \`${key}\` 的理由太短（\`${reason}\`）——动棘轮数字必须写清今天为什么需要它，` +
          `「批次需要 / 顺手 / 待补 / 见对话」都不算`,
      )
    }
  }
}

// ==================== CS-003 / CS-004 kernel 纯度 ====================

/**
 * 插件的**目录名**就是插件 id 的词表来源：新增插件 = 新 crate，不需要改本脚本。
 * 词表为空（夹具仓库）⇒ CS-004 不适用（CS-003 照判）。
 *
 * 插件是 `crates/symbio-plugin-<id>`：id 由 crate 名去前缀反推。词表从
 * `crates/` 下的插件 crate 名枚举，CS-004 因此总能拿到真实 id。
 */
const PLUGIN_CRATE_PREFIX = 'symbio-plugin-'
const pluginsDir = path.join(ROOT, 'crates')
const pluginIds = fs.existsSync(pluginsDir)
  ? fs
      .readdirSync(pluginsDir, { withFileTypes: true })
      .filter((e) => e.isDirectory() && e.name.startsWith(PLUGIN_CRATE_PREFIX))
      .map((e) => e.name.slice(PLUGIN_CRATE_PREFIX.length))
      .sort()
  : []

/** 生产侧（core + kernel，剔测试模块 / 注释）的全文；CS-003 / CS-004 的输入。
 *  `raw` 保留注释原文：CS-004 的豁免登记就写在注释里，判据要从原文里读它。 */
const coreTexts = []
for (const dir of scanDirs) {
  for (const file of walk(dir)) {
    if (!file.endsWith('.rs') || isTestFile(file)) continue
    const raw = fs.readFileSync(file, 'utf8')
    const text = blankTestModules(blankComments(raw).join('\n'))
    coreTexts.push({ rel: path.relative(ROOT, file).split(path.sep).join('/'), text, raw })
  }
}

/**
 * CS-004 的判定范围：内核文件集（两处门面的 `core-kernel-files:` 标记并集）。
 * CS-003 仍扫**全部生产代码**（core + kernel）——依赖方向（不认插件实现坐标）
 * 不随内核边界变化；域行为里出现插件 id 字面量不是内核纯度问题，随 C 迁出，只做报告。
 */
const purityTexts = kernelAbs
  ? coreTexts.filter((f) => kernelAbs.has(path.join(ROOT, f.rel)))
  : coreTexts


// ── CS-003 `crate::plugins` 引用 0 ──
const pluginRefs = coreTexts.flatMap((f) =>
  [...f.text.matchAll(/crate\s*::\s*plugins\b/g)].map(() => f.rel),
)
if (pluginRefs.length > 0) {
  report(
    'CS-003',
    `core 生产代码引用了插件实现 ${pluginRefs.length} 处（${[...new Set(pluginRefs)].join(' / ')}）——` +
      '内核只该经 trait / 声明与插件交互（DE-023 ）；注释里提到不算，但代码路径算',
  )
}

// ── CS-004 插件 id 字面量只许降（判「耦合」，不判「字符串相同」）──
/**
 * 逐文件冻结存量（**只许降**）：数字变小就同步改这里，
 * 变大 = 内核又认了一个插件名字。整张表的目标是空表。
 *
 * 口径：`"<id>"` / `"<id>:"` / `"<id>/"` 三种字面量起点，逐个插件目录名匹配；
 * 测试模块与注释已剥离（测试里按名造插件是对的）。
 *
 * **收窄（依据 ）**：这条判的是「内核是否**新引入**对插件 id 的
 * 耦合」，不是「字符串是否相同」。内核早已存在的 wire 词（能力家族名、chat 样式
 * 标签、principal 序列化词与 legacy 前缀）与新插件目录同名时，按**同文件登记**
 * 抵扣，基线数字不动：
 *
 *   // arch-shape-allow CS-004 <id> ×<N>: 用途=…；不是插件引用=…；依据=<当前理由>；登记=YYYY-MM-DD
 *
 * `<N>` 必须等于该文件该字面量的**实测处数**（多登记 = 空豁免，判红）；扣除后仍有
 * 超出才是真红。登记只认内核文件集里的注释，判据面之外登记无效。
 */
const NOUN_BASELINE = {
  // （DE-023 C2b）：判定范围随语法整份迁到 `crates/symbio-platform/src/kernel`（标记在
  // `crates/symbio-platform/src/kernel/mod.rs`）。域词汇里只剩 `capability/family.rs` 的
  // 能力家族 id `"model"` 与插件目录同名（1 处，报的是家族词汇而非插件依赖）。
  // 只许降，整张表的目标仍是空表。
  'crates/symbio-platform/src/kernel/capability/family.rs': 1,
}

const NOUN_ALLOW_RE =
  /^ {0,2}\/\/\s*arch-shape-allow\s+CS-004\s+([A-Za-z0-9_-]+)\s+×\s*(\d+)\s*:\s*(\S[^\n]*)$/gm
const nounAllowField = (reason, name) => {
  const m = reason.match(new RegExp(`${name}=([^；;]*)`))
  return m ? m[1].trim() : ''
}
const nounAllowKey = (rel, id) => `${rel}\u0000${id}`

const nounCounts = new Map()
const purityRels = new Set(purityTexts.map((f) => f.rel))
const nounAllows = new Map()
let domainNounTotal = 0
if (hasPlugins && pluginIds.length > 0) {
  // 先读登记（写在注释里，不占计数），再逐文件扣除。
  for (const f of coreTexts) {
    for (const m of f.raw.matchAll(NOUN_ALLOW_RE)) {
      const [, id, rawCount, reason] = m
      const where = `${f.rel}（CS-004 登记）`
      if (!purityRels.has(f.rel)) {
        report('CS-004', `${where}：豁免只能登记在 CS-004 判定的内核文件集里`)
        continue
      }
      if (!pluginIds.includes(id)) {
        report(
          'CS-004',
          `${where}：\`${id}\` 不是现存的插件 id（词表来自 crates/symbio-plugin-<id>）`,
        )
        continue
      }
      const count = Number(rawCount)
      if (!Number.isInteger(count) || count < 1) {
        report('CS-004', `${where}：\`${id} ×${rawCount}\` 的处数不是正整数`)
        continue
      }
      if (!nounAllowField(reason, '用途')) {
        report('CS-004', `${where}：\`${id}\` 的登记缺 \`用途=\`（写清这处字面量的 wire 用途）`)
      }
      if (!nounAllowField(reason, '不是插件引用')) {
        report(
          'CS-004',
          `${where}：\`${id}\` 的登记缺 \`不是插件引用=\`（写清内核为何不因此认插件实现）`,
        )
      }
      if (nounAllowField(reason, '依据').length < 12) {
        report(
          'CS-004',
          `${where}：\`${id}\` 的 \`依据=\` 太短——摘下这条豁免要写清今天的当前理由，不能只挂一个旧编号`,
        )
      }
      if (!/^\d{4}-\d{2}-\d{2}$/.test(nounAllowField(reason, '登记'))) {
        report('CS-004', `${where}：\`${id}\` 的 \`登记=\` 缺日期（YYYY-MM-DD）`)
      }
      const key = nounAllowKey(f.rel, id)
      if (nounAllows.has(key)) {
        report('CS-004', `${where}：\`${id}\` 在同一文件里重复登记`)
        continue
      }
      nounAllows.set(key, { id, count })
    }
  }
  for (const f of purityTexts) {
    let n = 0
    for (const id of pluginIds) {
      const actual = (f.text.match(new RegExp(`"${id}"|"${id}[:/]`, 'g')) || []).length
      const allowed = nounAllows.get(nounAllowKey(f.rel, id))?.count ?? 0
      if (allowed > actual) {
        report(
          'CS-004',
          `${f.rel}：\`${id} ×${allowed}\` 登记超过实测 ${actual} 处——登记了却没有的代码是空豁免`,
        )
      }
      n += Math.max(actual - allowed, 0)
    }
    if (n > 0) nounCounts.set(f.rel, n)
  }
  for (const f of coreTexts) {
    if (purityRels.has(f.rel)) continue
    for (const id of pluginIds) {
      const re = new RegExp(`"${id}"|"${id}[:/]`, 'g')
      domainNounTotal += (f.text.match(re) || []).length
    }
  }
  const ratchetDown = []
  for (const [rel, n] of nounCounts) {
    const cap = NOUN_BASELINE[rel] ?? 0
    if (n > cap) {
      report(
        'CS-004',
        `插件 id 字面量回流：${rel} 有 ${n} 处 > 冻结 ${cap} —— ` +
          '词汇（插件 id / 路由 / 装配位）由 owner 声明，内核只 seal（DE-023  / ）',
      )
    } else if (cap > 0 && n < cap) {
      ratchetDown.push(`${rel} ${n}<${cap}`)
    }
  }
  for (const rel of Object.keys(NOUN_BASELINE)) {
    const cap = NOUN_BASELINE[rel]
    if (cap > 0 && !nounCounts.has(rel)) ratchetDown.push(`${rel} 0<${cap}`)
  }
  if (ratchetDown.length && errors.length === 0) {
    console.log(
      yellow('提示') +
        `：插件 id 字面量已收到冻结值下方（${ratchetDown.join(' · ')}），` +
        '请同步本脚本的 NOUN_BASELINE——留着旧数字等于把余量白留给下一次',
    )
  }
}


// ── CS-005 业务事件词汇只许降 ──
//
// 两张表是**迁移存量**：新事件经 `EventDecl` 进装配表，不在这里加行。扫描按文件存在
// 与否分三种情况：都在 ⇒ 判；都不在 ⇒ 夹具仓库，不适用；只在一部分 ⇒ 红（判据已失效）。
const VOCAB_SOURCES = {
  kernelEvents: 'crates/symbio-platform/src/kernel/event/mod.rs',
}
// `CELLS`（`event/grid.rs`）已随  归零批退役。它**不该再出现**：文件在 ⇒ 数它的
// 业务行（基线 0，一行就红）；文件不在 ⇒ `cellsRows = 0`，正是目标值。这样「把表加回来」
// 与「往表里加一行」都会红，判据不必依赖一张已经删掉的文件的形状。
const RETIRED_CELLS = 'crates/symbio-platform/src/kernel/event/grid.rs'
const PROTOCOL_EVENT_VALUES = new Set(['request', 'sent', 'response', 'failed', 'retry'])
const PROTOCOL_EVENT_NAMES = new Set(['REQUEST', 'SENT', 'RESPONSE', 'FAILED', 'RETRY'])

/** 内核 `pub const EVENT_*: &str = "<点分名>";` 里**业务事件**的条数。 */
function countKernelEvents(abs) {
  const text = blankComments(fs.readFileSync(abs, 'utf8')).join('\n')
  return [
    ...text.matchAll(/pub\s+const\s+EVENT_[A-Z0-9_]+\s*:\s*&(?:'static\s+)?str\s*=\s*"([^"]*)"/g),
  ].filter((m) => m[1].includes('.') && !PROTOCOL_EVENT_VALUES.has(m[1])).length
}

/** `CELLS` 块里**业务事件**行的条数（协议五格由内核预置，不算）。 */
function countCellsRows(abs) {
  const text = blankComments(fs.readFileSync(abs, 'utf8')).join('\n')
  const start = text.indexOf('const CELLS')
  if (start < 0) return null
  const end = text.indexOf('];', start)
  if (end < 0) return null
  const block = text.slice(start, end)
  return [...block.matchAll(/\(\s*EVENT_([A-Z0-9_]+)\s*,/g)].filter(
    (m) => !PROTOCOL_EVENT_NAMES.has(m[1]),
  ).length
}

const vocabPaths = Object.fromEntries(
  Object.entries(VOCAB_SOURCES).map(([key, rel]) => [key, path.join(ROOT, rel)]),
)
const cellsAbs = path.join(ROOT, RETIRED_CELLS)
const vocabCounts = {}
let vocabApplicable = false
if (!fs.existsSync(vocabPaths.kernelEvents)) {
  // 夹具仓库没有内核事件表 ⇒ CS-005 不适用（CS-001…004 照判）。
} else {
  vocabApplicable = true
  vocabCounts.kernelEvents = countKernelEvents(vocabPaths.kernelEvents)
  if (fs.existsSync(cellsAbs)) {
    const cells = countCellsRows(cellsAbs)
    if (cells === null) {
      report('CS-005', '`grid.rs` 又出现了，但读不出 `CELLS` 块——形状变了，宁红不静默')
    } else {
      vocabCounts.cellsRows = cells
    }
  } else {
    vocabCounts.cellsRows = 0
  }
  for (const key of Object.keys(VOCAB_BASELINE)) {
    if (vocabCounts[key] > VOCAB_BASELINE[key]) {
      report(
        'CS-005',
        `${key} 实测 ${vocabCounts[key]} > 冻结 ${VOCAB_BASELINE[key]} —— ` +
          '新事件走 `EventDecl` 进装配表，不再往内核这两张手写表加行（DE-024  / ）',
      )
    }
  }
}

// ── CS-006 内核业务事件名的消费方分布（DE-024  / ）──
//
// CS-005 数的是条数，条数本身说不出「这一条此刻在谁手里」。这一格补上那个缺口：
// 逐条名字核**谁在读**，两种分布——
//  ① ≥2 个 crate 的生产消费方：名字被一个以上插件写或读。它**不能**被单一 owner 独占
//     （独占就逼别的插件跨墙引用兄弟插件，E-009），所以出口是一条共享词汇表，
//     不是继续住内核（ 裁决三 路线③）；
//  ② core 生产代码读它：这条**不是**归属证据，是**待迁存量**——名字该随那条读者
//     一起迁出（读写同源， 说的是「读者与名字同处」，不是「读者住内核」）。
// 第三种（恰好一个消费方且 core 不读）就是当批可迁的形状：它该随那个 owner 的
// `EventDecl` 走，本条把它判红。①② 两类都不判红，但只有①是有出口的现状，②是欠账——
// 逐条的欠账账目见 DE-024  的迁移路线，CS-005 的归零就是它还账的方式。
const CONSUMER_CRATE_PREFIXES = ['symbio-plugin-', 'symbio-provider-']
// `symbio-plugin-api` 是宿主↔插件的共享协议 crate，不是能力持有者：它引用一个名字
// 不构成「某个插件读它」的证据。
const NOT_A_CONSUMER_CRATE = new Set(['symbio-plugin-api'])

/** 插件 / provider 各 crate 的生产侧全文（消费方证据的输入；夹具仓库可以为空）。 */
const consumerTexts = (() => {
  const out = []
  if (!fs.existsSync(pluginsDir)) return out
  for (const ent of fs.readdirSync(pluginsDir, { withFileTypes: true })) {
    if (!ent.isDirectory()) continue
    if (!CONSUMER_CRATE_PREFIXES.some((p) => ent.name.startsWith(p))) continue
    if (NOT_A_CONSUMER_CRATE.has(ent.name)) continue
    for (const file of walk(path.join(pluginsDir, ent.name, 'src'))) {
      if (!file.endsWith('.rs') || isTestFile(file)) continue
      out.push({
        crate: ent.name,
        text: blankTestModules(blankComments(fs.readFileSync(file, 'utf8')).join('\n')),
      })
    }
  }
  return out
})()

/**
 * core 的**读者**全文：`pub use` statements 先剥掉——根出口转手一个名字不等于有人
 * 读它（那正是  要区分开的两件事：出口是账本，读者才是归属证据）。内核那两张
 * 被数的表自己也在生产侧文本里，它们是**名字的登记处**不是读者，一并排除。
 */
const DECLARATION_RELS = new Set(Object.values(VOCAB_SOURCES))
const coreReaderTexts = coreTexts
  .filter((f) => !DECLARATION_RELS.has(f.rel))
  .map((f) => ({
    rel: f.rel,
    text: f.text.replace(/\bpub\s+use\s+[^;]*;/gs, ''),
  }))

/** 内核 `event/mod.rs` 里的业务事件（符号 + 线上名字），协议五格不算。 */
function listKernelBusinessEvents(abs) {
  const text = blankComments(fs.readFileSync(abs, 'utf8')).join('\n')
  return [
    ...text.matchAll(
      /pub\s+const\s+(EVENT_[A-Z0-9_]+)\s*:\s*&(?:'static\s+)?str\s*=\s*"([^"]*)"/g,
    ),
  ]
    .filter((m) => m[2].includes('.') && !PROTOCOL_EVENT_VALUES.has(m[2]))
    .map((m) => ({ sym: m[1], name: m[2] }))
}

let vocabEvidence = null
if (vocabApplicable && consumerTexts.length > 0) {
  const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  vocabEvidence = listKernelBusinessEvents(vocabPaths.kernelEvents).map((ev) => {
    const bySym = new RegExp(`\\b${ev.sym}\\b`)
    const byName = new RegExp(`"${esc(ev.name)}"`)
    const hit = (t) => bySym.test(t) || byName.test(t)
    return {
      ...ev,
      coreReaders: coreReaderTexts.filter((f) => hit(f.text)).map((f) => f.rel),
      consumers: [...new Set(consumerTexts.filter((c) => hit(c.text)).map((c) => c.crate))].sort(),
    }
  })
  for (const ev of vocabEvidence) {
    if (ev.consumers.length >= 2 || ev.coreReaders.length > 0) continue
    report(
      'CS-006',
      ev.consumers.length === 1
        ? `「${ev.name}」的唯一生产消费方是 ${ev.consumers[0]}，core 已不再读它 —— ` +
          '这条名字该随那个 owner 的 `EventDecl` 走（内核常量与 `CELLS` 行同批退役），' +
          '躲在 CS-005 的数字里就等于把待迁存量说成内核词汇（DE-024  /  / ）'
        : `「${ev.name}」在 core 与插件的生产代码里都没有读者 —— ` +
          '内核词汇表里躺着一行没人读的名字：要么删，要么说清它守的是哪条协议',
    )
  }
}

const ruleLine = (ok, rule, desc) =>
  console.log(`${ok ? green('✓') : red('✗')} ${rule}  ${dim(desc)}`)

// ── CS-008 core 生产代码零事件名字面量（DE-024  的翻转）──
//
// CS-005 判的是「内核**表**里还有几条业务名」，CS-006 判的是「表上那几条该随谁走」。
// 两者都以那张表为输入，于是表归零之后它们都**没有输入**了——一个没有输入却常绿的
// 判据，挡不住下面这条边：
//
// ```ignore
// // 名字没有回到内核表，但回到了 core 的 match 分支里
// match e.kind.as_str() { "chat.assistant.final" => …, _ => {} }
// ```
//
// 这正是  要拆掉的那条边（「加一条对话面事件」= 改架构模块）。所以归零批必须
// 配一条**反向**判据：core / kernel 的**生产代码**里不出现任何事件名字面量。
//
// ## 判据形状
//
// 只认「首段是 `Entity` 的某个变体（小写）」的点分字符串。理由是这一族可判别：
// `Entity` 是 F5 冻结的**闭集**，所以 `chat.assistant.final` / `user.message` 的形态
// 是语法事实，不是猜——`"utf-8"` / `"application/json"` 这类同形的点分串首段不在闭集里，
// 自动落在闸外（与 D-009 的「同族」闸同一个思路：用闭集收窄，不用豁免兜底）。
//
// ## 什么不算生产代码
//
// `*.test.rs` 与 `#[cfg(test)] mod x { … }` 由 `coreTexts` 剥掉；`#[cfg(test)] mod x;`
// 这种**声明式**测试模块（`core/src/test_fixtures.rs`）不在它的处理范围里，本判据
// 自己解析模块声明把那个文件剔出去——夹具交自己的字面量是合法的，而且正是  /
//  要的证据形态（「词汇是数据」：判据不为任何插件改名）。
//
// 认三种声明：`#[cfg(test)] mod x;`、`#[cfg(any(test, feature = "…"))] pub mod x;`、
// 以及带括号的参数（`any(...)`）——夹具模块常以 feature 门控出现，只认字面 `cfg(test)`
// 会把 `symbio-sdk` 的 `test_fixtures` 读成生产代码，于是夹具里那份**事件名清单**
// 被判成「折叠抄拼写」。夹具交自己的字面量是合法的（ /  的证据形态）。
//
// ## `ACTION_KEY` 的定义不算折叠
//
// 判据认的是「把名字读回代码」的用法（`match e.kind.as_str() { "…" => … }`）。而
// `pub const ACTION_KEY: &str = "message.post"` 是**声明**：动作名的 owner 就是契约模块
// （DE-009-资源树规范 §6.2「一动作一契约模块」）。两者不区分，动作名一旦与 `Entity` 变体同首段
// （`message`）就被判红，唯一出路是改名——那是让守卫决定词汇。故按行识别
// `const ACTION_KEY: &str =`，命中即豁免并计数（不静默：豁免条数打在结论里）。
const CFG_TEST_DECL_RE = /#\[cfg\(((?:[^()]|\([^()]*\))*)\)\]\s*(?:pub\s+)?mod\s+([A-Za-z0-9_]+)\s*;/g

/** 被 `#[cfg(test)] mod x;` 声明的模块文件（按 Rust 的两种落点解析）。 */
function cfgTestModuleFiles(dirs) {
  const out = new Set()
  for (const dir of dirs) {
    for (const file of walk(dir)) {
      if (!file.endsWith('.rs') || isTestFile(file)) continue
      const text = fs.readFileSync(file, 'utf8')
      const decls = [...text.matchAll(CFG_TEST_DECL_RE)]
        .filter((m) => /\btest\b/.test(m[1]))
        .map((m) => m[2])
      if (decls.length === 0) continue
      const base = /(?:^|[\\/])(?:mod|lib|main)\.rs$/.test(file)
        ? path.dirname(file)
        : file.replace(/\.rs$/, '')
      for (const name of decls) {
        for (const cand of [path.join(base, `${name}.rs`), path.join(base, name, 'mod.rs')]) {
          if (fs.existsSync(cand)) out.add(path.relative(ROOT, cand).split(path.sep).join('/'))
        }
      }
    }
  }
  return out
}

/** `Entity` 的变体（小写）——事件名的首段闭集；内核文件不在 ⇒ `null`（不适用）。 */
function entityNameSet(abs) {
  if (!abs || !fs.existsSync(abs)) return null
  const text = blankComments(fs.readFileSync(abs, 'utf8')).join('\n')
  const m = text.match(/pub\s+enum\s+Entity\s*\{/)
  if (!m) return null
  const open = text.indexOf('{', m.index)
  const body = text.slice(open + 1, matchBrace(text, open))
  const names = [...body.matchAll(/^\s*([A-Z][A-Za-z0-9_]*)\s*,/gm)].map((x) =>
    x[1].toLowerCase(),
  )
  return names.length ? new Set(names) : null
}

const entityNames = entityNameSet(vocabPaths.kernelEvents)
const testOnlyFiles = cfgTestModuleFiles(scanDirs)
const eventNameHits = []
/**
 * `ACTION_KEY` 常量的**定义处**不是折叠点。
 *
 * 动作名（`message.post`）的 owner 就是契约模块（DE-009-资源树规范 §6.2「一动作一契约模块」）：那个
 * `pub const ACTION_KEY: &str = "…"` 是**声明**，不是「按名字分支」。判据要挡的是
 * `match e.kind.as_str() { "chat.assistant.final" => … }` 这类把名字读回代码的折叠。
 * 不区分两者，动作名一旦与 `Entity` 变体同首段（`message`）就被判红，于是只能靠改名
 * 绕开——那是让守卫决定词汇，而不是反过来。
 */
const ACTION_KEY_DECL_RE = /\bconst\s+ACTION_KEY\s*:\s*&/
let actionKeyDecls = 0
if (entityNames) {
  const litRe = new RegExp(`"((?:${[...entityNames].join('|')})\\.[a-z][a-z0-9_]*(?:\\.[a-z][a-z0-9_]*)*)"`, 'g')
  for (const f of coreTexts) {
    if (testOnlyFiles.has(f.rel)) continue
    for (const m of f.text.matchAll(litRe)) {
      const start = f.text.lastIndexOf('\n', m.index) + 1
      const end = f.text.indexOf('\n', m.index)
      const lineText = f.text.slice(start, end < 0 ? undefined : end)
      if (ACTION_KEY_DECL_RE.test(lineText)) {
        actionKeyDecls++
        continue
      }
      const line = f.text.slice(0, m.index).split('\n').length
      eventNameHits.push({ rel: f.rel, line, name: m[1] })
    }
  }
  for (const hit of eventNameHits) {
    report(
      'CS-008',
      `\`${hit.rel}:${hit.line}\` 出现了事件名字面量 \`"${hit.name}"\` —— ` +
        'core 的折叠按**构造期词汇面**认名字（`ChatVocab` / `MessageVocab` / `CommitmentVocab`），' +
        '不抄拼写：写死一个字面量等于把「加一条事件要改架构」那条边接回来（DE-024  / ）',
    )
  }
  if (actionKeyDecls > 0) {
    console.log(
      dim(
        `       CS-008 豁免 ${actionKeyDecls} 处 \`ACTION_KEY\` 常量定义（动作名的 owner 就是契约模块，不是折叠点）`,
      ),
    )
  }
}

// ==================== CS-010 内核不含业务名 ====================

/**
 * 业务名集合的唯一来源：各插件 `PLUGIN.yml` 的 `principal_*` 行。
 *
 * 行格式：`principal_<角色>: <owner>|<能力名1+能力名2+…>|<可见性>`。第一个字段是
 * owner（主体坐标），第二个字段按 `+` 拆是能力名（能力坐标）——两者都是**业务名**，
 * 内核对它们的任何一处字面量引用都意味着「加能力 / 换主体」要改内核。
 *
 * 插件 id 由目录名反推（与 CS-004 同一个词表来源）：新增插件 = 新 crate + 新
 * `PLUGIN.yml`，判据不需要跟着改。一条 `principal_*` 都读不到 ⇒ `null`（夹具仓库，
 * 判据不适用），而不是「读 0 条 = 全绿」。
 */
function businessNames(root) {
  const dir = path.join(root, 'crates')
  if (!fs.existsSync(dir)) return null
  const owners = new Set()
  const caps = new Set()
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    if (!e.isDirectory() || !e.name.startsWith(PLUGIN_CRATE_PREFIX)) continue
    const manifest = path.join(dir, e.name, 'PLUGIN.yml')
    if (!fs.existsSync(manifest)) continue
    for (const line of fs.readFileSync(manifest, 'utf8').split(/\r?\n/)) {
      const t = line.trim()
      if (t.startsWith('#')) continue
      const m = /^principal_[A-Za-z0-9_]+:\s*([^|]+)\|([^|]*)\|/.exec(t)
      if (!m) continue
      owners.add(m[1].trim())
      for (const cap of m[2].split('+')) if (cap.trim()) caps.add(cap.trim())
    }
  }
  return owners.size || caps.size ? { owners, caps } : null
}

const bizNames = businessNames(ROOT)
const bizHits = []
if (bizNames) {
  for (const f of purityTexts) {
    for (const name of [...bizNames.owners, ...bizNames.caps]) {
      // 只认**带引号的完整字面量**：子串匹配会把 `agent` 这类领域词全判红，
      // 而「内核在生产代码里写 `"agent/main"` / `"judge.intent"`」才是业务坐标回流。
      const re = new RegExp(`"${name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}"`, 'g')
      for (const m of f.text.matchAll(re)) {
        const line = f.text.slice(0, m.index).split('\n').length
        bizHits.push({ rel: f.rel, line, name })
      }
    }
  }
  for (const h of bizHits) {
    report(
      'CS-010',
      `\`${h.rel}:${h.line}\` 出现了业务名字面量 \`"${h.name}"\` —— ` +
        '内核只含语法类型与冻结机制原语，不含任何业务名、owner 归属、能力名、端口名常量。' +
        '名字属于声明（`PLUGIN.yml` / `EventDecl`），由声明方写、内核对字符串透传（DE-023 ）',
    )
  }
}

const cells = Object.keys(SHAPE_BASELINE)
const shapeLine = cells
  .map((k) => `${k} ${shape.values[k]}/${SHAPE_BASELINE[k]}`)
  .join(' · ')
const dataLine = Object.keys(DATA_BASELINE)
  .map((k) => `${k} ${dataValues[k]}/${DATA_BASELINE[k]}`)
  .join(' · ')

if (errors.length === 0) {
  console.log('\n== arch-shape-audit ==')
  ruleLine(true, 'CS-001', `形状棘轮：${shapeLine}`)
  ruleLine(true, 'CS-009', `数据面棘轮：${dataLine}（只许降；新领域走 Entity::Domain 扩展位）`)
  ruleLine(
    true,
    'CS-002',
    waivers.length
      ? `放宽 ${waivers.length} 格，当前理由：${waivers.map((w) => `${w.key}←${w.reason.slice(0, 24)}`).join('、')}`
      : '没有放宽痕迹（基线就是当前形状）',
  )
  const nounTotal = [...nounCounts.values()].reduce((s, n) => s + n, 0)
  ruleLine(true, 'CS-003', '内核纯度：core 生产代码零 `crate::plugins` 引用')
  ruleLine(
    true,
    'CS-004',
    pluginIds.length
      ? `内核纯度：内核文件集插件 id 字面量 ${nounTotal} 处（冻结 ${Object.values(NOUN_BASELINE).reduce((s, n) => s + n, 0)} 处 / ${Object.keys(NOUN_BASELINE).length} 个文件，只许降）；` +
        `域文件 ${domainNounTotal} 处（C 迁出账，不设门禁）`
      : '内核纯度：夹具仓库没有插件目录，CS-004 不适用',
  )
  if (vocabApplicable) {
    const vocabLine = Object.keys(VOCAB_BASELINE)
      .map((k) => `${k} ${vocabCounts[k]}/${VOCAB_BASELINE[k]}`)
      .join(' · ')
    ruleLine(true, 'CS-005', `事件词汇棘轮：${vocabLine}（只许降，目标是零；逐条分布见 CS-006）`)
    const underVocab = Object.keys(VOCAB_BASELINE).filter(
      (k) => vocabCounts[k] < VOCAB_BASELINE[k],
    )
    if (underVocab.length) {
      console.log(
        yellow('提示') +
          `：词汇已收到冻结值下方（${underVocab.map((k) => `${k} ${vocabCounts[k]}<${VOCAB_BASELINE[k]}`).join(' · ')}），` +
          '请同步本脚本的 VOCAB_BASELINE',
      )
    }
  } else {
    ruleLine(true, 'CS-005', '事件词汇棘轮：夹具仓库没有内核事件表，CS-005 不适用')
  }
  if (vocabEvidence) {
    const byPlugin = vocabEvidence.filter((e) => e.consumers.length >= 2)
    const byCore = vocabEvidence.filter((e) => e.consumers.length < 2 && e.coreReaders.length > 0)
    ruleLine(
      true,
      'CS-006',
      `内核业务事件名的消费方分布：${vocabEvidence.length} 条都不在「单一消费方且 core 不读」这一形态` +
        `（≥2 crate 消费 ${byPlugin.length}：要一条共享词汇表才迁得走 · core 读者 ${byCore.length}：待迁存量，随各自读者一起迁出）——` +
        '新名字进内核词汇表没有通路，只能由 owner 声明',
    )
    if (VERBOSE) {
      for (const ev of vocabEvidence) {
        const readers = ev.coreReaders.map((rel) => rel.replace(/^crates\/symbio-(core|kernel)\/src\//, ''))
        console.log(
          `  ${ev.name.padEnd(24)} | ${(readers.length ? readers.join(' / ') : 'core —').padEnd(46)}| ${ev.consumers.map((c) => c.replace('symbio-', '')).join(' / ') || '—'}`,
        )
      }
    }
  } else if (vocabApplicable) {
    ruleLine(true, 'CS-006', '消费方证据：夹具仓库没有插件 crate，CS-006 不适用')
  } else {
    ruleLine(true, 'CS-006', '消费方证据：没有内核事件表，CS-006 不适用')
  }
  if (entityNames) {
    ruleLine(
      true,
      'CS-008',
      `core 生产代码零事件名字面量（首段闭集 = \`Entity\` 的 ${entityNames.size} 个变体；` +
        `剥掉 ${testOnlyFiles.size} 个 \`#[cfg(test)] mod\` 文件）——` +
        '表归零之后，名字也没有第二条路能回到 core 的 `match` 分支里',
    )
  } else {
    ruleLine(true, 'CS-008', 'core 生产代码零事件名字面量：夹具仓库没有内核事件表，CS-008 不适用')
  }
  if (bizNames) {
    ruleLine(
      true,
      'CS-010',
      `内核不含业务名：${bizNames.owners.size} 个 owner / ${bizNames.caps.size} 个能力名` +
        `（来自 PLUGIN.yml 的 \`principal_*\` 行）在 ${purityTexts.length} 个内核文件的生产代码里零字面量`,
    )
  } else {
    ruleLine(true, 'CS-010', '内核不含业务名：夹具仓库没有 `principal_*` 声明，CS-010 不适用')
  }
  const under = cells.filter((k) => shape.values[k] < SHAPE_BASELINE[k])
  if (under.length) {
    console.log(
      yellow('提示') +
        `：已收到基线下方（${under.map((k) => `${k} ${shape.values[k]}<${SHAPE_BASELINE[k]}`).join(' · ')}），` +
        `请同步本脚本的 SHAPE_BASELINE——留着旧数字等于把余量白留给下一次`,
    )
  }
  const dataUnder = Object.keys(DATA_BASELINE).filter((k) => dataValues[k] < DATA_BASELINE[k])
  if (dataUnder.length) {
    console.log(
      yellow('提示') +
        `：数据面已收到基线下方（${dataUnder.map((k) => `${k} ${dataValues[k]}<${DATA_BASELINE[k]}`).join(' · ')}），` +
        `请同步本脚本的 DATA_BASELINE——留着旧数字等于把余量白留给下一次`,
    )
  }
  if (VERBOSE) {
    console.log('  —— pub trait 形状（成员数 / 其中带默认体）')
    for (const r of shape.rows)
      console.log(`  [T] ${r.name.padEnd(26)} ${String(r.fns).padStart(2)}/${String(r.defaults).padEnd(2)} ${r.file}`)
    console.log('  —— 公共数据面（字段数 / 变体数）')
    for (const r of [...dataRows].sort((a, b) => b.n - a.n || a.name.localeCompare(b.name)))
      console.log(`  [${r.kind === 'struct' ? 'S' : 'E'}] ${r.name.padEnd(26)} ${String(r.n).padStart(2)} ${r.file}`)
  }
  process.exit(0)
}

console.error(`\n== arch-shape-audit：${errors.length} 处违规 ==`)
for (const e of errors) console.error(`  ${red(e.rule)}  ${e.msg}`)
console.error(
  `\n${yellow('提示')}：形状量的口径与不判什么见本脚本文件头；放宽口径见 ` +
    `${green('docs/003-design/001-核心架构.md')}；逐 trait 清单跑 node scripts/audits/arch-shape-audit.mjs --verbose`,
)
if (VERBOSE) {
  for (const r of shape.rows)
    console.error(`  [T] ${r.name.padEnd(26)} ${String(r.fns).padStart(2)}/${String(r.defaults).padEnd(2)} ${r.file}`)
}
process.exit(1)
