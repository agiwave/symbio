import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'

import {
  mechanismsOf,
  domainsOf,
  frameOf,
  assignsOf,
  fallbackOf,
  claimsOf,
  demandsOf,
  buildFacts,
  generate,
} from './gen-verify-facts.mjs'

const REPO = path.resolve(import.meta.dirname, '..', '..')

// ── 最小可用夹具：DE-001 §9 参数表 + 02 坐标系七张表 + 阶梯总表 + 两阶文档 ──────
//
// 夹具刻意只给两阶、两维：反向用例注入的是**形状**（少一行 / 多一个加粗 / 未知键 /
// 表头改名 / 越界取值），与阶数、维数无关；两阶足以暴露「名册配对」「累计点亮全表」的两端。
// ARCH 带一节 §6 网格：`↳ §6` 这类出处写法要有真表才测得出「集合由那张表拥有」。

const ARCH = `
## 6. 事件语法网格（实体 × 动词）

| 实体 \\ 动词 | \`opened\` | \`progressed\` |
|---|---|---|
| \`turn\` | \`user.message\` | — |
| **\`task\`** | \`task.created\` | \`task.progress\` |

## 8. 权威参数表（唯一一份）

| 参数键 | 取值域 | **平凡值** | 用于 |
|---|---|---|---|
| \`store\` | \`memory\`（回放模式 \`L0\`、\`L1\` 与之正交） / \`wal\` | \`memory\` | 部署 |
| \`projection\` | \`snapshot\` / \`recall\` / \`eval\` | 仅 \`eval\` | 视图定义 |
| \`projection.param\` | \`recall:tag=<label>\` / \`readyset:cap=<n>\` | — | 投影的取值 |
| \`event.entity\` | \`↳ §6 实体\` | — | 事件目录 |
| \`event.verb\` | \`↳ §6 动词\` | — | 事件目录 |
| \`scope\` | \`root\` / \`child:<id>\` | \`root\` | 递归 |
| \`principal\` | \`*\`（身份是数据，不判取值） | — | 身份 |
`

// 02 的九张表：三张定义（§2 维度 / §3 轴+极性 / §3.1 刻度 / §3.2 天梯 / §3.3 共线）
// + 名册与类型闭集（§6.1）+ 四张声明（§2 条数列、§5 说法、§6.2 空格、§7 社交、§3.3 共线登记）。
// 声明与名册在这里刻意自洽——自洽与否由 verify 程序判，生成器只管读得出读不出。
const FRAME = `
## 1. 五维分类

| 维度 | 回答 | 内涵 | 条数 |
|---|---|---|:-:|
| **知** Episteme | 我知道什么 | 记忆、因果 | 2 |
| **行** Action | 我能做什么 | 工具、承诺 | 2 |

## 2. 五轴刻度

| 轴 | 低阶 | 高阶 | 要求的性质 | 禁止的性质 |
|---|---|---|---|---|
| **主动性** | 只在被要求时行动 | 自己发起 | \`unprompted\` | \`prompt_only\` |
| **时域跨度** | 单轮、当下 | 跨智能体 | \`cross_agent\` | \`turn_local\` |
| **抽象层级** | 具体指令 | 归纳规则 | \`generalize\` | \`literal_only\` |

### 2.1 刻度（四级）

| 轴 | L1 | L2 | L3 |
|---|---|---|---|
| **主动性** | 被要求才动 | 规则内触发 | 主动提出 |
| **时域跨度** | 单轮内 | 单智能体内 | 跨智能体 |
| **抽象层级** | 逐字执行 | 按意图归纳 | 抽象出规则 |

### 2.2 天梯 T1–T3 = 五轴的递进

| 级 | 名称 | 核心能力 | 工具层级 |
|---|---|---|:-:|
| T1 | 能对话 | 多轮对话 | L1 |
| T2 | 能干活 | 工具接入 | L1–L2 |
| T3 | 能记住 | 情景记忆 | L2 |

### 2.3 轴与轴之间：共线的上限与登记

**超限上限 = 2**（3 阶的一半）。

| 轴对 | 共同抬起的阶数（算出） | 为什么接受这条共线 |
|---|:-:|---|
| 时域跨度 × 抽象层级 | 3 | 记忆类能力同时抬高两者，属同一件事的两面 |

## 4. 伪高阶识别

| 现象 | 为什么是伪高阶 |
|---|---|
| 工具数量多 | 是「行」的宽度 |
| 会写代码 | 是技能 |

## 6. 覆盖矩阵（实测）

### 6.1 能力名册

| 类型 | 它管什么 |
|---|---|
| **认知** | 模型、记忆、推理本身 |
| **工程** | 可靠性、时延、容量 |

| 能力 | 维 | 轴 | 天梯 | 等级 | 类型 | 落点 | 锚点 | 实现状态 |
|---|---|---|:-:|:-:|:-:|:-:|---|---|
| 多轮对话 | 知 | 抽象层级 | T1 | L2 | 认知 | S01 | — | done |
| 情景记忆 | 知 | 时域跨度 | T3 | L3 | 认知 | S01 | — | done |
| 工具接入 | 行 | 主动性 | T2 | L1 | 工程 | S02 | — | done |
| 对等协商 | 行 | 抽象层级 | T2 | L3 | 认知 | S02 | — | done |

### 6.2 覆盖矩阵与生长位

| 空格 | 可能的生长方向 |
|---|---|
| 知 × 自我模型精度 | 自主决定记什么 |
| 行 × 时域跨度 | 长时任务 |

### 6.3 主体数与社会性

| 能力 | 提升的轴 |
|---|---|
| 对等协商 | 抽象层级 |
`

const LADDER = `
## 1. 阶梯总表

| 阶 | 场景 | 新能力 | **新增机制键** | 参数变化 | 文件 |
|---|:-:|:-:|:-:|:-:|---|
| S01 | 最小闭环 | 能对话 | **2** | 2 | [→](./001-a.md) |
| S02 | 工具与产物 | 能动手 | **2** | 2 | [→](./002-b.md) |
| S10 | 认知注入 | 像谁那样想 | **0** | 2 | [→](./010-c.md) |

**机制键累计**：2 → 4
`

const S01 = `
## 3. 增量清单（只加数据）

| 类型 | 内容 |
|---|---|
| 事件格子 | 新增 \`turn/opened\` |

**本阶点亮的机制键**：

\`\`\`capability-assign
event.entity = turn
projection = snapshot
\`\`\`

## 4. 平凡值与回退（J2）

| 参数 | 完整值 | **平凡值** | 平凡值下 |
|---|---|---|---|
| \`projection\` | \`snapshot\` | **\`eval\`** | 仍完整运行 |
| \`event.entity\` | \`turn\` | \`turn\` | 不适用 |
`

const S02 = `
## 3. 增量清单（只加数据）

\`\`\`capability-assign
store = wal
scope = child:<id>
\`\`\`

## 4. 平凡值与回退（J2）

| 参数 | 完整值 | **平凡值** | 平凡值下 |
|---|---|---|---|
| \`store\` | \`wal\` | **\`memory\`** | 仍完整运行 |
`

// S10 是认知体系需求映射表的 owner：它的 §2 那张表喂 `COGNITIVE_DEMANDS`，
// §3 / §4 仍按阶梯的形状喂 `STAGE_DOCS`——两张表读自同一篇，验的是两件事。
const S10 = `
## 2. 为什么它能落在 v2 上（J1）

| 需求 | 认知体系要什么 | 落在 v2 的哪（逐条对 DE-001 §9 的取值域） | 归属阶段 |
|---|---|---|---|
| \`C01\` | 七类认知内容入库 | \`event.entity = turn\`、\`projection = recall:tag=judgment\` | S06 |
| \`C06\` | 向量索引 + 关系索引 | — **不占参数键**：索引是 \`Store\` 的实现细节 | S06 |
| \`C10\` | 个人认知归属 | \`principal = person:zhangsan\` | S08 |

## 3. 增量清单（只加数据）

\`\`\`capability-assign
scope = child:<id>
principal = person:me
\`\`\`

## 4. 平凡值与回退（J2）

| 参数 | 完整值 | **平凡值** | 平凡值下 |
|---|---|---|---|
| \`scope\` | \`child:<id>\` | **\`root\`** | 仍完整运行 |
| \`principal\` | \`person:me\` | \`person:me\` | 不适用 |
`

const fixture = (over = {}) => ({
  archMd: ARCH,
  frameMd: FRAME,
  ladderMd: LADDER,
  stageMds: { S01, S02, S10 },
  dirEntries: ['030-能力阶梯总览.md', '031-a.md', '032-b.md', '040-c.md'],
  ...over,
})

// ── 正向：读得出来，且形状对 ────────────────────────────────────────────

test('§9 的顶层键判据是形状：projection.param 是子键，不另计一个机制', () => {
  const { all, top } = mechanismsOf(ARCH)
  assert.deepEqual(all, [
    'store',
    'projection',
    'projection.param',
    'event.entity',
    'event.verb',
    'scope',
    'principal',
  ])
  assert.deepEqual(top, ['store', 'projection', 'event.entity', 'event.verb', 'scope', 'principal'])
})

test('生成物带出机制表、名册与每阶赋值——程序侧不需要任何手填计划数字', () => {
  const text = buildFacts(fixture())
  assert.match(text, /pub const MECHANISMS: &\[&str\] = &\[\n {4}"store",/)
  assert.match(text, /claimed_new_keys: 2,/)
  assert.match(text, /\("store", "wal"\),/)
  assert.match(text, /fallback: \("store", "memory"\),/)
  assert.ok(!text.includes('projection.param"\n];'), '子键不得混进 MECHANISMS 那一段')
})

test('取值域进生成物：`↳ §6` 已被解析成逐项形态，`*` 记成开放值域', () => {
  const text = buildFacts(fixture())
  assert.match(text, /pub const DOMAINS: &\[Domain\] = &\[\n {4}Domain \{/)
  assert.match(text, /key: "event\.entity",\n {8}forms: &\["turn", "task"\],/)
  assert.match(text, /key: "principal",\n {8}forms: &\[\],\n {8}open: true,/)
})

test('新增一个真正的顶层键，MECHANISMS 才会变长——「10 还是 11」由表本身回答', () => {
  const withNew = ARCH.replace(
    '| `scope` | `root` / `child:<id>` | `root` | 递归 |',
    '| `scope` | `root` / `child:<id>` | `root` | 递归 |\n| `vis_scope` | `shared` | `root` | 可见域 |',
  )
  assert.equal(mechanismsOf(withNew).top.length, mechanismsOf(ARCH).top.length + 1)
})

test('02 的九张表各归各位：定义、极性、刻度、天梯、名册、四处声明都按所在小节读，不吃错表', () => {
  const f = frameOf(FRAME)
  assert.deepEqual(f.dimensions, ['知', '行'])
  assert.deepEqual(f.axes, ['主动性', '时域跨度', '抽象层级'])
  assert.equal(f.tierMax, 3)
  assert.equal(f.levelMax, 3, '刻度格数由 §3.1 表的列数算出，不写死')
  assert.equal(f.overlapLimit, 2)
  assert.deepEqual(f.kinds, ['认知', '工程'])
  assert.deepEqual(f.polarities[0], { axis: '主动性', requires: 'unprompted', forbids: 'prompt_only' })
  assert.deepEqual(f.dimCounts, [['知', 2], ['行', 2]])
  assert.deepEqual(f.caps[3], {
    name: '对等协商',
    dim: '行',
    axis: '抽象层级',
    tier: 2,
    level: 3,
    kind: '认知',
    stages: ['S02'],
    status: 'done',
  })
  assert.deepEqual(f.tierCores[0], { tier: 1, names: ['多轮对话'] })
  assert.deepEqual(f.overlap, [['时域跨度', '抽象层级', 3]])
  assert.deepEqual(f.pseudo, ['工具数量多', '会写代码'])
  assert.deepEqual(f.growth, [['知', '自我模型精度'], ['行', '时域跨度']])
  assert.deepEqual(f.social, [['对等协商', '抽象层级']])
})

test('名册与各处声明一起进生成物——program 侧不再有一份 54 行抄本', () => {
  const text = buildFacts(fixture())
  assert.match(text, /pub const DIMENSIONS: &\[&str\] = &\[\n {4}"知",/)
  assert.match(text, /pub const CAPABILITIES: &\[Capability\] = &\[\n {4}Capability \{/)
  assert.match(text, /pub const DECLARED_DIM_COUNTS: &\[\(&str, usize\)\] = &\[\n {4}\("知", 2\),/)
  assert.match(text, /pub const PSEUDO: &\[&str\] = &\[\n {4}"工具数量多",/)
  assert.match(text, /pub const DECLARED_GROWTH: &\[\(&str, &str\)\] = &\[\n {4}\("知", "自我模型精度"\),/)
  assert.match(text, /pub const DECLARED_SOCIAL: &\[\(&str, &str\)\] = &\[\n {4}\("对等协商", "抽象层级"\),/)
  assert.match(text, /pub const AXIS_POLARITIES: &\[AxisPolarity\] = &\[/)
  assert.match(text, /pub const LEVEL_MAX: usize = 3;/)
  assert.match(text, /pub const OVERLAP_LIMIT: usize = 2;/)
  assert.match(text, /pub const DECLARED_OVERLAP: &\[\(&str, &str, usize\)\]/)
  assert.match(text, /pub const KINDS: &\[&str\]/)
  assert.match(text, /pub const CAPABILITY_STATUSES: &\[&str\]/)
  assert.match(text, /pub struct TierCore/)
})

// ── 反向用例：读不出来 / 两处各说各话，都必须抛，不得静默产出残缺 facts ────

test('反向：删掉总表的一行而阶文件还在 ⇒ 名册与目录不配对', () => {
  const trimmed = LADDER.replace(/^.*S02.*$/m, '')
  assert.throws(() => buildFacts(fixture({ ladderMd: trimmed })), /不是一对一同名/)
})

test('反向：删掉一篇阶文档而总表还声明着它 ⇒ 同一条不配对', () => {
  assert.throws(
    () => buildFacts(fixture({ dirEntries: ['030-能力阶梯总览.md', '031-a.md'] })),
    /不是一对一同名/,
  )
})

test('反向：§3 赋值块少一行 ⇒ 与总表声明的「参数变化」数不符', () => {
  const short = S02.replace('store = wal\n', '')
  assert.throws(
    () => buildFacts(fixture({ stageMds: { S01, S02: short, S10 } })),
    /§3 赋值块有 1 项，总表声明 S02 的参数变化是 2 项/,
  )
})

test('反向：赋值块用了一个不在 §9 表里的键 ⇒ 指认它是要走 ADR 的新机制', () => {
  const bad = S02.replace('scope = child:<id>', 'wizard.mode = on')
  assert.throws(
    () => buildFacts(fixture({ stageMds: { S01, S02: bad, S10 } })),
    /不在 DE-001 §9 参数表里的键 `wizard.mode`/,
  )
})

test('反向：§3 赋值块整块不见 ⇒ 抛错而不是当成「这一阶没有参数变化」', () => {
  const bare = S02.replace(/```capability-assign[\s\S]*?```/, '')
  assert.throws(() => assignsOf(bare, 'S02'), /§3 缺少 ```capability-assign 赋值块/)
})

test('反向：赋值块里一行不是「键 = 取值」⇒ 抛错，不悄悄跳过那个键', () => {
  const odd = S02.replace('store = wal', 'store wal')
  assert.throws(() => assignsOf(odd, 'S02'), /既不是 .键 = 取值. 也不是注释/)
})

test('反向：§4 出现两行加粗平凡值 ⇒ 退路口不唯一，抛错', () => {
  const twice = S02.replace(
    '| `store` | `wal` | **`memory`** | 仍完整运行 |',
    '| `store` | `wal` | **`memory`** | 仍完整运行 |\n| `scope` | `child:<id>` | **`root`** | 这一行也算加粗 |',
  )
  assert.throws(() => fallbackOf(twice, ['store', 'scope'], 'S02'), /应有且只有 1 行/)
})

test('反向：§4 一行加粗都没有 ⇒ 退路口读不出来，抛错', () => {
  const none = S02.replace('**`memory`**', '`memory`')
  assert.throws(() => fallbackOf(none, ['store'], 'S02'), /应有且只有 1 行/)
})

test('反向：§4 只在本文那一节里找表（前面另有一张「参数」表时不误吃）', () => {
  const withEarlier = '## 3.\n\n| 参数 | 今天 |\n|---|---|\n| `projection` | `x` |\n\n' + S02.replace('## 3. 增量清单（只加数据）\n', '')
  assert.deepEqual(fallbackOf(withEarlier, ['store'], 'S02'), ['store', 'memory'])
})

// ── 取值域（DE-001 §9 的「取值域」列）：读得出形态，越界就红 ─────────────────

test('取值域读得出来：`↳ §6` 的集合由那张网格自己拥有，`*` 是开放值域', () => {
  const d = domainsOf(ARCH)
  assert.deepEqual(d.get('event.entity').forms, ['turn', 'task'])
  assert.deepEqual(d.get('event.verb').forms, ['opened', 'progressed'])
  assert.deepEqual(d.get('store').forms, ['memory', 'wal'])
  assert.equal(d.get('principal').open, true)
  assert.equal(d.get('store').open, false)
})

test('通配段与子键参数都放行：`child:<id>`、`recall:tag=judgment` 不是越界', () => {
  // 反向用例只证「抓得住」是不够的——判据若「逢取值即判越界」也能拿到那条红。
  const ok = S02.replace('scope = child:<id>', 'projection = recall:tag=judgment')
  assert.doesNotThrow(() => buildFacts(fixture({ stageMds: { S01, S02: ok, S10 } })))
})

test('反向：§3 赋一个值域之外的取值 ⇒ 抛错（「0 值域扩展」由此是算出来的）', () => {
  const bad = S02.replace('store = wal', 'store = sqlite')
  assert.throws(
    () => buildFacts(fixture({ stageMds: { S01, S02: bad, S10 } })),
    /`store = sqlite` 越出 DE-001 §9 声明的取值域/,
  )
})

test('反向：§4 退路口的平凡值越界 ⇒ 同样抛（退路口也是这一行上的一个取值）', () => {
  const bad = S02.replace('**`memory`**', '**`sqlite`**')
  assert.throws(
    () => buildFacts(fixture({ stageMds: { S01, S02: bad, S10 } })),
    /平凡值与回退.*越出 DE-001 §9/,
  )
})

test('反向：取值域写回散文 ⇒ 读不出形态，抛错（绝不退回一份手填集合）', () => {
  assert.throws(
    () => domainsOf(ARCH.replace('`memory`（回放模式 `L0`、`L1` 与之正交） / `wal`', '若干种后端')),
    /不是反引号形态/,
  )
})

test('反向：值域里留省略号 ⇒ 集合不完备时「0 值域扩展」无从判起，抛错', () => {
  assert.throws(
    () => domainsOf(ARCH.replace('`snapshot` / `recall` / `eval`', '`snapshot` / `recall` …')),
    /`recall` 后面跟着读不懂的东西/,
  )
})

test('反向：`*` 与枚举混在同一格 ⇒ 开放就整个开放，抛错', () => {
  assert.throws(() => domainsOf(ARCH.replace('`root` / `child:<id>`', '`root` / `*`')), /既写了 `\*`/)
})

test('反向：`↳` 指向的那一节没有网格表 ⇒ 抛错，不静默产出一个空值域', () => {
  assert.throws(
    () => domainsOf(ARCH.replace(/^\| 实体 .*\|$/m, '（这里本来是一张网格表）')),
    /找不到「实体 × 动词」的网格表/,
  )
  assert.throws(() => domainsOf(ARCH.replace(/^## 6\./m, '## 9.')), /找不到 §6/)
})

test('反向：`↳` 的角色写错 ⇒ 出处读不出，抛错（不当成一个合法形态收下）', () => {
  assert.throws(() => domainsOf(ARCH.replace('`↳ §6 实体`', '`↳ §6 名词`')), /出处写法读不出来/)
})

test('反向：§9 表头没有「平凡值」这一列 ⇒ 参数面表读不出来，抛错', () => {
  assert.throws(() => mechanismsOf(ARCH.replace('**平凡值**', '退路')), /表头缺/)
})

test('反向：§9 那张表整个不见 ⇒ 抛错，绝不返回一张空表', () => {
  assert.throws(() => mechanismsOf('# 01\n\n正文里没有参数表\n'), /找不到「参数键」表头/)
})

test('反向：总表缺「新增机制键」那一列 ⇒ 声明读不出来，抛错', () => {
  assert.throws(
    () => claimsOf(LADDER.replace(/\*\*新增机制键\*\*/g, '新键')),
    /缺少「新增机制键」或「参数变化」列/,
  )
})

test('反向：§6.1 名册少一列 ⇒ 七列的形状不成立，抛错', () => {
  const six = FRAME.replace(
    '| 能力 | 维 | 轴 | 天梯 | 等级 | 类型 | 落点 | 锚点 | 实现状态 |\n|---|---|---|:-:|:-:|:-:|:-:|---|---|',
    '| 能力 | 维 | 轴 | 天梯 | 等级 | 类型 |\n|---|---|---|:-:|:-:|:-:|',
  )
  assert.throws(() => frameOf(six), /名册必须是「能力 \/ 维 \/ 轴 \/ 天梯 \/ 等级 \/ 类型 \/ 落点」七列/)
})

test('反向：名册里有重名行 ⇒ 计数会静默翻倍，抛错', () => {
  const dup = FRAME.replace('| 对等协商 | 行 | 抽象层级 | T2 | L3 | 认知 | S02 |', '| 情景记忆 | 行 | 抽象层级 | T2 | L3 | 认知 | S02 |')
  assert.throws(() => frameOf(dup), /名册有重名行/)
})

test('反向：名册的天梯列写成汉字 ⇒ 读不出整数，抛错（不当成 T0）', () => {
  const odd = FRAME.replace('| 多轮对话 | 知 | 抽象层级 | T1 | L2 | 认知 | S01 |', '| 多轮对话 | 知 | 抽象层级 | 第一级 | L2 | 认知 | S01 |')
  assert.throws(() => frameOf(odd), /§6\.1「多轮对话」的天梯 读不出整数/)
})

test('反向：等级写成裸数字 / 落点不是阶号 ⇒ 各自抛错（形状错不许被当成合法值）', () => {
  assert.throws(
    () => frameOf(FRAME.replace('| 多轮对话 | 知 | 抽象层级 | T1 | L2 | 认知 | S01 |', '| 多轮对话 | 知 | 抽象层级 | T1 | 2 | 认知 | S01 |')),
    /等级必须写成/,
  )
  assert.throws(
    () => frameOf(FRAME.replace('| 多轮对话 | 知 | 抽象层级 | T1 | L2 | 认知 | S01 |', '| 多轮对话 | 知 | 抽象层级 | T1 | L2 | 认知 | 第一阶段 |')),
    /落点必须写成/,
  )
})

test('反向：§2 的极性两列不是反引号 token ⇒ 抛错（形容词不是判据）', () => {
  const vague = FRAME.replace('| **主动性** | 只在被要求时行动 | 自己发起 | `unprompted` | `prompt_only` |', '| **主动性** | 只在被要求时行动 | 自己发起 | 更主动 | 更被动 |')
  assert.throws(() => frameOf(vague), /不是反引号形态/)
})

test('反向：§2.3 的超限上限写不出来 ⇒ 抛错（上限是判断，不写等于没有上限）', () => {
  const noLimit = FRAME.replace('**超限上限 = 2**（3 阶的一半）。', '上限自定。')
  assert.throws(() => frameOf(noLimit), /读不出「超限上限 = N」/)
})

test('反向：§2.3 登记的轴对不是 §2 的轴 ⇒ 抛错', () => {
  const bogus = FRAME.replace('| 时域跨度 × 抽象层级 | 3 |', '| 时域跨度 × 气场 | 3 |')
  assert.throws(() => frameOf(bogus), /里有一条不是 §2 的轴/)
})

test('反向：§1 的条数列写成文字 ⇒ 声明读不出来，抛错', () => {
  const odd = FRAME.replace('| **知** Episteme | 我知道什么 | 记忆、因果 | 2 |', '| **知** Episteme | 我知道什么 | 记忆、因果 | 十余条 |')
  assert.throws(() => frameOf(odd), /§1「知」的条数 读不出整数/)
})

test('反向：§6.2 的空格不写「维 × 轴」⇒ 生长位读不出归属，抛错', () => {
  const odd = FRAME.replace('| 知 × 自我模型精度 | 自主决定记什么 |', '| 自我模型精度 | 自主决定记什么 |')
  assert.throws(() => frameOf(odd), /空格必须写成「维 × 轴」/)
})

test('反向：§2.1 / §2.2 的小节标题改名 ⇒ 按节定位失败，抛错而不是读成 §2 的五轴表', () => {
  const noRubric = FRAME.replace(/^### 2\.1/m, '### 2-1')
  assert.throws(() => frameOf(noRubric), /找不到 §2\.1 五轴刻度表/)
  const noTiers = FRAME.replace(/^### 2\.2/m, '### 2-2')
  assert.throws(() => frameOf(noTiers), /找不到 §2\.2 天梯表/)
})

test('反向：§4 的表不见而小节还在 ⇒ 抛错，绝不在程序里退回一份词表', () => {
  const gone = FRAME.replace('| 现象 | 为什么是伪高阶 |\n|---|---|\n| 工具数量多 | 是「行」的宽度 |\n| 会写代码 | 是技能 |\n\n', '')
  assert.throws(() => frameOf(gone), /§4 伪高阶表里找不到表头首列为「现象」/)
})

test('反向：§6.1 名册整张不见 ⇒ 抛错，绝不返回空名册（空名册会让所有维都变空）', () => {
  const gone = FRAME.replace(/\| 能力 \| 维[^\n]*\n(\|[^\n]*\n)+\n/, '')
  assert.throws(() => frameOf(gone), /§6\.1 名册里找不到表头首列为「能力」的表/)
})

// ── 认知需求清单（DE-040 §2 是唯一 owner）：读得出，越界就红 ─────────────────

test('需求清单进生成物：落点逐项吃 §9，`—` 那行读成空赋值', () => {
  const ds = demandsOf(S10, 'S10')
  assert.deepEqual(ds.map((d) => d.id), ['C01', 'C06', 'C10'])
  assert.deepEqual(ds[0].assignments, [
    ['event.entity', 'turn'],
    ['projection', 'recall:tag=judgment'],
  ])
  assert.deepEqual(ds[1].assignments, [], 'C06 不占参数面 ⇒ 空赋值，而不是读出一行假的')
  const text = buildFacts(fixture())
  assert.match(text, /pub const COGNITIVE_DEMANDS: &\[CognitiveDemand\] = &\[\n {4}CognitiveDemand \{/)
  assert.match(text, /assignments: &\[\],/)
  // 判据在 Rust 侧只有一份：生成物带出 §9 语法的镜像，两个程序共用
  assert.match(text, /pub fn in_domain\(key: &str, value: &str\) -> bool \{/)
})

test('反向：落点格既没写 `键 = 取值` 也没以 `—` 开头 ⇒ 抛错，不静默少验一条需求', () => {
  const prose = S10.replace('— **不占参数键**：索引是 `Store` 的实现细节', '索引是 Store 的实现细节')
  assert.throws(() => demandsOf(prose, 'S10'), /既没有一项 .键 = 取值.，也没以 .—. 开头/)
})

test('反向：`—` 之后不说明落在哪 ⇒ 抛错（"不占参数面"不能当漏验的遮羞布）', () => {
  assert.throws(() => demandsOf(S10.replace('— **不占参数键**：索引是 `Store` 的实现细节', '—'), 'S10'), /没说明它落在哪/)
})

test('反向：需求的取值越出 §9 ⇒ 同一条判据，照样抛', () => {
  const bad = S10.replace('`event.entity = turn`', '`event.entity = memory`')
  assert.throws(
    () => buildFacts(fixture({ stageMds: { S01, S02, S10: bad } })),
    /§2 C01：`event\.entity = memory` 越出 DE-001 §9 声明的取值域/,
  )
})

test('反向：需求用了一个不在 §9 的键 ⇒ 指认它是要走 ADR 的新机制', () => {
  const bad = S10.replace('`principal = person:zhangsan`', '`cognition.layer = 5`')
  assert.throws(
    () => buildFacts(fixture({ stageMds: { S01, S02, S10: bad } })),
    /不在 DE-001 §9 参数表里的键 `cognition\.layer`/,
  )
})

test('反向：归属阶段写「本阶」⇒ 读不出阶号，抛错（跨阶覆盖由这一列算）', () => {
  const odd = S10.replace('| S06 |\n| `C10`', '| 本阶 |\n| `C10`')
  assert.throws(() => demandsOf(odd, 'S10'), /归属阶段 .本阶. 不是一个 .SNN/)
})

test('反向：需求号重复 ⇒ 条数会静默翻倍，抛错', () => {
  const dup = S10.replace('| `C10` |', '| `C01` |')
  assert.throws(() => demandsOf(dup, 'S10'), /需求号重复/)
})

test('反向：S10 那篇读不到 ⇒ 抛错，而不是产出一份没有需求清单的 facts', () => {
  assert.throws(
    () =>
      buildFacts(
        fixture({
          ladderMd: LADDER.replace(/^.*S10.*$/m, ''),
          stageMds: { S01, S02 },
          dirEntries: ['030-能力阶梯总览.md', '031-a.md', '032-b.md'],
        }),
      ),
    /没有 S10 阶文档/,
  )
})

// ── dogfood：真实仓库的文档必须能被同一份代码读出来，且生成物未漂移 ────────

test('真实 docs/003-design 读得出 10 个顶层键与 13 阶名册', () => {
  const text = generate(REPO)
  assert.equal([...text.matchAll(/^ {4}"/gm)].length >= 10, true)
  assert.match(text, /pub const MECHANISMS/)
  assert.equal([...text.matchAll(/^ {4}StageClaim \{$/gm)].length, 13)
  assert.equal([...text.matchAll(/^ {4}StageDoc \{$/gm)].length, 13)
  assert.match(text, /"projection\.param"/, '§9 的子键必须出现在 PARAM_KEYS 里')
})

test('真实 02 读得出坐标系：名册、定义表与三处声明吃的是同一个集合', () => {
  const f = frameOf(fs.readFileSync(path.join(REPO, 'docs', '003-design', '008-能力注册表与能力坐标系.md'), 'utf8'))
  assert.equal(f.dimensions.length, f.dimCounts.length)
  assert.equal(
    f.dimCounts.reduce((s, [, n]) => s + n, 0),
    f.caps.length,
    '§2 的条数声明加起来必须等于名册行数——名册少一行这里就对不上',
  )
  assert.ok(f.caps.every((c) => c.tier >= 1 && c.tier <= f.tierMax), '名册的天梯都落在 §3.1 定义的级数内')
  assert.equal(
    f.growth.length,
    f.dimensions.length * f.axes.length - new Set(f.caps.map((c) => `${c.dim}×${c.axis}`)).size,
    '生长位数 = 总格数 − 名册已占的格数',
  )
  assert.ok(f.pseudo.length > 0 && f.social.length > 0, '词表与社交声明都读得出内容（空表说明读歪了）')
})

test('真实 S10 读得出 16 条认知需求，其中恰有一条不占参数面', () => {
  const s10 = fs.readFileSync(path.join(REPO, 'docs', '003-design', '040-个人认知体系注入.md'), 'utf8')
  const ds = demandsOf(s10, 'S10')
  assert.equal(ds.length, 16, 'DE-040 §2 与 DE-016 §7.1 都说 16 条——数一下，别信')
  assert.equal(ds.filter((d) => !d.assignments.length).length, 1, '只有 C06（索引）不占参数面')
  assert.equal(new Set(ds.map((d) => d.stage)).size >= 5, true, '落点跨阶：认知体系不是单独一阶')
})

test('生成物与 docs/003-design/verify/facts/mod.rs 逐字一致（漂移由门禁自动修复，单测钉住判据）', () => {
  const onDisk = fs.readFileSync(path.join(REPO, 'docs', '003-design', 'verify', 'facts', 'mod.rs'), 'utf8')
  assert.equal(onDisk, generate(REPO))
})

test('--check 档：文档与生成物一致 ⇒ exit 0', () => {
  const out = execFileSync(process.execPath, [path.join(REPO, 'scripts', 'gens', 'gen-verify-facts.mjs'), '--check'], {
    encoding: 'utf8',
    cwd: REPO,
  })
  assert.match(out, /与文档一致/)
})
