#!/usr/bin/env node
// @gate off
/**
 * gate — 通用门控框架。
 *
 * 本体只做三件事：解析参数、按序执行 `scripts/gate.d/*.mjs` 声明的任务、汇总退出码。
 * 「查什么、怎么判定」全部在 gate.d 任务模块里（`_` 前缀文件是共享库，不是阶段）。
 *
 * 任务模块契约（默认导出）：
 *   { id, title, tasks }   tasks 为任务数组，或 `async (ctx) => 任务数组`
 * 阶段对象还可以声明：`parallel`（可与相邻阶段并发）、`concurrencyKind` / `concurrency`
 * （批内泳道数）、`regenerates` / `recheck`（GW-005 的次序判据）、
 * `mayBeEmpty: '<理由>'`（**确实**允许本轮 0 项）。
 * 不声明 `mayBeEmpty` 而本轮 0 项 ⇒ 判红（GW-006）：一个不产出任何检查项的阶段
 * 在汇总表上没有一行，和「跑过了、全绿」长得一模一样。
 * 任务形态：
 *   { label, cmd, args?, cwd?, env?, timeoutMs?, echo? }        声明式命令，判定 = 退出码 0
 *   { label, run: async (ctx) => 结果, skipNote? }              自定义判定
 *   { label, when: (ctx) => bool, ... }                          条件不满足记 skipped
 * 结果取值：true / false / 'skipped' / { ok, note }
 *
 * ## 并发：默认串行，`parallel: true` 才并发
 *
 * 任务加 `parallel: true` 表示「与同批其他任务互不干扰」，连续的一批会以
 * `concurrency`（阶段级，缺省取核数-1 且 ≤8）并发执行。**默认串行**是刻意的：
 * 同一 `target/` 目录的 cargo 命令并发只会争 `.cargo-lock`（排成
 * `Blocking waiting for file lock`），收益为零还要多写一轮日志。
 *
 * 适合并发的：只读审计脚本（扫文件）、`rustc` 独立编译、彼此隔离的 e2e 用例。
 * 不适合的：任何 cargo 命令、写同一个输出目录的任务。
 *
 * **不适合的例证**：`cargo doc` 曾独立成阶段（`15-rustdoc`）以保住一个可被
 * `--skip=rustdoc` 显式跳过的名字，但它与 backend 同争 `.cargo-lock`，并跑不省
 * 任何墙钟；`` 废弃该阶段后它已退回「需时手跑的一条命令」，本文件不再列它。
 *
 * 阶段级同构：阶段对象同样可以标 `parallel: true`——连续标了的**阶段**合成一批
 * 并发跑，约束与任务级相同：**只有相互无数据依赖的阶段才可标**（每个阶段为什么
 * 安全，写在它自己的文件头，不在本文件复述）。当前编排：
 *
 *   05-fmt（屏障，单独跑）
 *     → 06-facts-write（生成器链，串行；docs 读它的产物，故必须是批的前置）
 *     → [10-backend ∥ 20-frontend-static ∥ 30-docs ∥ 35-baseline ∥ 36-baseline-scope ∥ 50-msrv ∥ 55-verify]
 *     → 56-frontend-build → 58-e2e → 60-facts（末态复核）→ 62-weekly（周档，单独批；
 *       只在 `--preset=weekly` 与全量跑里出现，CI 的 `weekly.yml` 每周触发）
 *
 * ⚠️ **批只由「连续」的 `parallel: true` 阶段组成**：中间夹一个没标 `parallel` 的阶段，
 * 批就在那里断开，两侧各自成批、先后串行。这不是理论风险——生成器阶段曾夹在
 * `20-` 与 `30-` 之间，于是 docs 整段被串行在 backend 之后，而本文件当时写的编排
 * 是「一整批」。**加阶段时先看它落在哪两个阶段之间**，再看它
 * 该不该标 `parallel`；两件事都不做，默认结果就是「悄悄地多串行一整段」。
 *
 * 两个「看着能并发、实际不能」的坑，判据各归其主文件：
 *   - frontend-build 不与 backend 并发：vite build 重写 `packages/ui/dist`，而 backend 编译
 *     CLI 时 `build.rs` 在**编译期**内嵌它（56-frontend-build.mjs）。
 *     前端另外三个任务**不碰 `dist`**，故拆到 `20-frontend-static.mjs` 进批——那是
 *     同一个阶段的另一半，拆开只是为了让不冲突的那一半不再串行；
 *   - e2e 不与任何重负载并发：用例对 CPU 竞争时序敏感（58-e2e.mjs）。
 *   （verify 曾以「gen-verify-facts 与 doc-count-audit 竞态」为由留在批后串行；
 *    生成并入 `06-facts-write` 后该竞态不存在，它已在批内——见 55-verify.mjs。）
 *
 * 并发批内**不往 stdout 刷逐行输出**（会交错成乱码），详情落各自日志文件，
 * 控制台只留一行结论。**但失败不放过**：汇总的「失败详情」段把每个失败项日志的
 * 末 N 行印在失败处（`GATE_FAIL_TAIL` 调行数），路径一并给出——失败处的信息量与
 * 文件里的信息量之间，不该隔一次七分钟的重跑。
 *
 * ctx：{ repoRoot, scriptDir, logDir, ci, write, profile, run(o), log(name, text) }
 *   run(o) 执行命令：输出全文落日志 + 只信退出码；**默认统计式输出**——通过的
 *   任务不往控制台刷输出（阶段尾一行统计、汇总一张阶段表），失败的任务把攒下的
 *   输出随条目名当场印出；`GATE_VERBOSE=1` 恢复逐条实时转发。
 *   logDir = **本轮**的日志目录（`GATE_LOGS/<runId>`；每轮一个，
 *     保留最近 KEEP_RUNS 轮，见 gate.d/_logs.mjs）。
 *
 * 参数：
 *   node scripts/gate.mjs                       全量
 *   node scripts/gate.mjs --only=id1,id2        只跑指定阶段
 *   node scripts/gate.mjs --preset=<name>       只跑一个命名档位（组合见 _presets.mjs；--list 列出）
 *   node scripts/gate.mjs --skip=id1,id2        跳过指定阶段
 *   node scripts/gate.mjs --ci                  CI 对齐模式（只读复核；**恒全跑**，不看范围）
 *   node scripts/gate.mjs --check               本地只读复核：有机械改写就还原并报红
 *   node scripts/gate.mjs --write               显式声明允许机械修复写回并暂存（本地默认已允许）
 *   node scripts/gate.mjs --profile=<p>         附加构建档位（语义由任务模块自行解释）
 *   node scripts/gate.mjs --base=<ref>          棘轮基准版本（只对 baseline / baseline-scope 阶段有意义）
 *   node scripts/gate.mjs --list                只列出阶段与任务，不执行
 *   node scripts/gate.mjs --help                打印用法并退出（**不跑任何阶段**）
 *
 * ## 不许挂死
 *
 * 命令型任务有**默认 30 分钟超时**（`GATE_TASK_TIMEOUT_MS` 可覆盖）：超时即回收
 * **整棵进程树**并判红。只杀直接子进程会留下 cargo/rustc 孙进程继续握着
 * `.cargo-lock`，于是「一次超时」变成「接下来每一轮都卡在 Blocking waiting for
 * file lock」——那才是门禁卡死的完整形态。
 *
 * 长任务每 30 秒打一行心跳（`GATE_HEARTBEAT_MS` 可调，0 = 关）；静默超过 2 分钟
 * 换成告警语气并点明最常见的等待对象（`.cargo-lock`）。三分钟的 `cargo doc` 与
 * 「卡死」在台上原本长得一模一样，心跳就是用来把它们分开的。
 *
 * 参数是**白名单**：未识别的参数、`--only=` 的空清单、`--only` / `--skip` 里不存在的
 * 阶段 id 一律**拒绝**（退出码 2，用法见 `--help`）。理由：本脚本的默认动作是全量门禁
 * （10+ 分钟）——「未知参数不报错、照常跑默认动作」会让人以为只跑了一个阶段，白等七
 * 分钟；而拼错的阶段 id 更糟：它让 **0 个阶段**「全部通过」退出 0（静默假绿）。
 *
 * 从**别的仓库**调用会被**拒绝**（退出码 2）：门禁的每个阶段都以脚本所在的仓库为准，
 * 从别处调用会静默地门禁另一个仓库（写它的 target/、在它的日志目录里落一轮、替它 git add）。
 * 判据见下方「仓库身份」一节。
 *
 * ## 机械工作自动做完，只读复核显式开启
 *
 * 格式化（`cargo fmt`）与事实文件生成（`facts/current`）是**函数**不是判断，
 * 对同一份输入永远给同一个输出。门禁没有理由因为它们「还没生成」而红：
 *
 * - **本地默认（执行）**：机械改写留在工作区并当场暂存，修复与本次提交是同一份内容。
 * - **本地 `--check`（只读）**：跑完修复动作、用内容哈希比对；有改写就还原并判红。
 * - **CI / pre-push（`--ci`，隐含只读）**：CI 无法提交，有改写就还原并判红。
 *
 * 真正的生成失败（工具坏了 / 输入不可解析）在三种模式下都红灯。`--write` 是执行模式的
 * 显式写法，`gen.mjs` 用它只跑格式化与生成链；它不能覆盖 `--check` / `--ci`。
 * 见 `gate.d/_shared.autoWork`（单步）与 `autoChain`（有中间态的生成链：只在末态判一次差异）。
 */

import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { spawn, spawnSync } from 'node:child_process'

// 本机开发 sysroot：desktop 壳要的 webkit/gtk 系统 dev 包可能不在系统 pkg-config
// 搜索路径里，而装在 ~/.local/pkgconfig（.so 在 ~/.local/sysroot，运行时库系统里
// 本来就有）。目录存在且未显式给 PKG_CONFIG_PATH 时注入——与 rust-fast-env 的
// mold 探测同一意图：门禁不因环境缺件变红；没有这个目录的机器（CI / Windows）
// 什么都不改。所有 cargo 子进程经 `{ ...process.env, ...env }` 继承这份注入。
if (process.platform === 'linux' && !process.env.PKG_CONFIG_PATH) {
  const localPkgConfig = path.join(os.homedir(), '.local', 'pkgconfig')
  if (fs.existsSync(localPkgConfig)) process.env.PKG_CONFIG_PATH = localPkgConfig
}
import { fileURLToPath, pathToFileURL } from 'node:url'
import { red, green, yellow, dim, bold, stripAnsi } from './color.mjs'
import { machine, describe, budget, recordRun, measuredMs, stageWallMs, setBatchLanes, setTaskKeyScope } from './gate.d/_machine.mjs'
import { resolveScope, skipReason } from './gate.d/_scope.mjs'
import { prepareGateTmp } from './gate-tmp.mjs'
import { GATE_LOGS } from './repo-tmp.mjs'
import { PRESETS, presetIds } from './gate.d/_presets.mjs'
import {
  LOGS_DIR_NAME,
  KEEP_RUNS,
  FAIL_TAIL_LINES,
  makeRunId,
  pruneOldRuns,
  writeRunPointer,
  logFileName,
  failureDetail,
} from './gate.d/_logs.mjs'

/**
 * 默认并发度（阶段可用 `concurrency` 覆盖）。**由机器档案决定，不是常量**。
 *
 * **只用于「互不干扰」的任务**：同一 `target/` 目录的 cargo 命令**必须串行**
 * （cargo 自己会争 `.cargo-lock`，并发跑只会排成 `Blocking waiting for file
 * lock`，白等一轮还扰乱日志）。因此并发是**按任务声明**（`parallel: true`）的，
 * 不是全局默认——没标的照旧一个一个跑。
 *
 * 这里的 `7` 只是「`machine()` 还没算出来之前」的占位值（`--list` 之类不跑任务
 * 的路径用不到它）。真正的值在 banner 之前由 `applyMachine()` 覆盖成
 * `slots.io`——任务级并发的绝大多数是审计脚本与回归测试，那是 IO 密集，
 * 超订有益（见 `_machine.mjs::derive`）。CPU 密集的阶段自己声明 `concurrency`。
 *
 * ⚠️ **不要在这里写死一个数**。上一版写的是 `min(核数-1, 8)`，看上去像自适应，
 * 其实上限 8 是「当时那台机器」的核数，换到 16/32 核机器上就是白丢一半并行度。
 */
let CONCURRENCY = 7

/** 机器档案；在 banner 处 `await machine()` 后填充。 */
let MACHINE = null

// realpathSync.**native** 规范化盘符大小写：启动 cwd 可能以小写盘符传入；
// JS 版 realpathSync 与 libuv 一致地**保留**输入大小写，只有
// native 版走 GetFinalPathNameByHandle 返回 NTFS 真实大小写）。小写路径若一路
// 传给子任务，vitest v4 的 root 与模块真实路径大小写不一致 ⇒ 同一模块被当两个
// 副本，worker 单例失效，全部 spec 报「failed to find the runner」。
const scriptDir = fs.realpathSync.native(path.dirname(fileURLToPath(import.meta.url)))
const repoRoot = path.resolve(scriptDir, '..')

// ── 日志落点：**每轮一个目录** ────────────────────────────────────────────
//
// 早先一律写日志根下平铺的 `<任务名>.log`，每轮以 `w` 覆盖。后果不是
// 「旧日志没了」这么轻：失败之后**再跑一次门禁就会把失败证据冲掉**，而门禁一轮
// 7 分钟——「再跑一遍才能看到底哪错了」于是成了这里最贵的动作，且常常白跑
// （下一次跑的时候那个错误已经不出现 / 已经被覆盖）。
//
// 现在每轮一个 `<runId>` 目录，根下只留一份 `latest-run.txt` 指针（门外读者
// 定位用）。只保留最近 `KEEP_RUNS` 轮：失败可以活到下一轮，但不无限堆积。
//
// ## 为什么目录**懒建**（第一次真要写日志时才建）
//
// 早先这四行在模块作用域就跑，于是 `gate.mjs --help`、被拒绝的未知参数、
// 跨仓库拒绝——**每一次启动都留下一个空目录**。空目录不只是脏：门内的回归测试
// 会 spawn 门禁（`--help` / `--list` / 拼错 id），于是一次测试跑出一串空目录，
// 而「哪个目录有日志」从此不能靠列目录回答。懒建之后：没有落笔就没有目录。
//
// ## 为什么 mkdir 要带 EEXIST 重试
//
// `makeRunId` 的查重与建目录不是原子的：同一秒内两个门禁进程（门内测试 spawn 的
// 那个与正在跑的门禁本身）会拿到同一个 id。`fs.mkdirSync` 不带 recursive 时
// EEXIST 是**原子**信号，据此换后缀即可；若用 `recursive: true` 则永远不报错，
// 两个进程会写进同一个目录、日志互相覆盖——正是本轮改掉的那个病，换了个形态回来。
const logRoot = path.join(repoRoot, GATE_LOGS)
const runId = makeRunId(new Date())
// 嵌套门禁（测试里 spawn 的）只读父门禁的日志根：**不得按本轮再剪枝**，
// 否则父门禁自己那一轮会被推到保留线之外，失败处反而无日志可读。
let nestedGate = false
let logDir = path.join(logRoot, runId)
let ensured = false
/** 确保本轮日志目录存在并写下指针；返回该目录（同一轮内是稳定的）。 */
function ensureLogDir() {
  if (ensured) return logDir
  fs.mkdirSync(logRoot, { recursive: true })
  let id = runId
  for (let n = 2; ; n++) {
    try {
      fs.mkdirSync(path.join(logRoot, id))
      break
    } catch (e) {
      if (e?.code !== 'EEXIST') throw e
      id = `${runId}-${n}`
    }
  }
  logDir = path.join(logRoot, id)
  writeRunPointer(logRoot, id)
  if (!nestedGate) pruneOldRuns(logRoot)
  ensured = true
  return logDir
}

const argv = process.argv.slice(2)
const hasFlag = (n) => argv.includes(n)
const valOf = (p) => {
  const a = argv.find((x) => x.startsWith(p))
  return a ? a.slice(p.length).trim() : null
}
const splitIds = (s) => s.split(',').map((x) => x.trim()).filter(Boolean)
const CI = hasFlag('--ci')
const CHECK = hasFlag('--check')
/** 本地默认执行机械修复；只有显式只读模式或 CI 才还原并判红。 */
const WRITE = !CI && !CHECK
const profile = valOf('--profile=')
/**
 * 输出粒度开关：`GATE_VERBOSE=1` 恢复「逐条目实时刷输出」的旧行为。
 *
 * 默认是**统计式输出**：通过的任务不逐条打印（条目级明细全部
 * 落在各任务日志与本轮 `_summary.md`），控制台在阶段尾给一行统计、汇总给一张
 * 阶段统计表；**失败项不受影响**——攒下的输出与条目名、日志路径一起当场印出。
 * 理由：全绿时逐条 `✓` 刷屏，真正要找的那一行红反而被淹没；而「成功了
 * 不需要看过程，失败了必须看现场」是两种不同的阅读需求，用同一个输出流伺候
 * 只会两头都不好读。
 */
const VERBOSE = process.env.GATE_VERBOSE === '1'
// `--only=` 给空值时解析成 `[]`（而不是 null）——**空清单与「没给开关」是两件事**，
// 前者是「一个阶段都不要跑」，必须被下面的校验拦下，不能静默退化成「跑全部」。
const onlyRaw = valOf('--only=')
const presetRaw = valOf('--preset=')
const skipRaw = valOf('--skip=')
const only = presetRaw === null
  ? onlyRaw === null
    ? null
    : splitIds(onlyRaw)
  : presetIds(presetRaw)
const skip = skipRaw === null ? [] : splitIds(skipRaw)
const listOnly = hasFlag('--list')

const USAGE = `用法：node scripts/gate.mjs [选项]

  （无参数）            跑全部阶段
  --only=id1,id2        只跑指定阶段（id 见 --list；拼错会报错，不会静默跑 0 个阶段）
  --preset=<name>       只跑一个命名档位（组合在 gate.d/_presets.mjs；名字由 --list 列出）
  --skip=id1,id2        跳过指定阶段（id 同上）
  --ci                  CI 对齐模式（只读复核；**恒全跑**，不看范围）
  --check               本地只读复核：机械改写还原并报红，不改工作区与索引
  --write               显式声明允许机械修复写回工作区并暂存（本地默认已允许）
  --profile=<p>         附加构建档位（语义由各任务模块自行解释）
  --base=<ref>          棘轮基准版本（只对 baseline / baseline-scope 阶段有意义）；**同时是本轮变更范围的基准**
  --full                强制全跑，不看变更范围（范围不可得时本来就全跑）
  --list                只列出阶段与任务，不执行
  --help, -h            打印本用法并退出（**不跑任何阶段**）

  输出粒度：默认**统计式**——通过的任务不逐条打印（阶段尾一行统计，汇总一张
  阶段表；条目级明细在每份任务日志与本轮 _summary.md 里），失败项当场印出条目名、
  攒下的输出与日志路径。环境变量 GATE_VERBOSE=1 恢复逐条目实时刷输出。

  默认行为是「按本次改动收窄」：只有 crates/ 变了才跑 cargo，只有 apps/desktop/ 变了才跑前端，
  只有 scripts/ 变了才跑那些**检查器自己的回归测试**。范围求不出（浅克隆 / 无上游 /
  拼错 --base）时一律全跑——少跑的代价是假绿，多跑的代价是几分钟。
  被跳过的阶段在汇总上是一行 ⊘ 加理由，不是消失（）。
  只想跑某几段时仍然用 --only= / --skip=，两者与范围判断**叠加**：--only= 先圈候选，
  范围再决定候选里哪些这一轮不必跑。

  查用法一律用 --help。本脚本的默认动作是**全量门禁**（10+ 分钟），所以
  **未识别的参数一律拒绝**（退出码 2）：在默认动作昂贵的脚本上「未知参数不报错、
  照常跑默认动作」是最坏的组合——--only backend（漏了 =）会静默变成一次全量门禁，
  白等七分钟还以为只跑了一个阶段。

  从**别的仓库**调用会被拒绝（退出码 2）：门禁的每个阶段都以本脚本所在的仓库为准，
  从别处调用会静默门禁另一个仓库。要门禁本仓库就 cd 到它下面。`

// `--help` / `-h`：**在任何副作用之前**退出。
//
// 补它的理由：脚本原先不认 `--help`，于是 `node scripts/gate.mjs --help` 会**真的跑一遍
// 全量门禁**（10+ 分钟）——想查用法，代价是七分钟。与 `commit.mjs` 的 `--help`
// 同类陷阱（那里更贵：会真的提交一次）。判据 = `gate.test.mjs`：退出 0、打印用法、**不跑任何阶段**。
if (hasFlag('--help') || hasFlag('-h')) {
  console.log(USAGE)
  process.exit(0)
}

// ── 参数白名单：**未识别的参数一律拒绝** ────────────────────────────────────
//
// 这个脚本的默认动作是**全量门禁**（10+ 分钟）。在这样一个脚本上「未知参数不报错、
// 照常跑默认动作」是最坏的组合：`--only backend`（漏了 `=`）或 `--fix`（早已删除的
// 开关）都会静默变成一次全量门禁——而人以为自己只跑了一个阶段，白等七分钟。
// 所以未知参数在这里就停住，不进入任何阶段。
//
// `--base=<ref>` 由 `35-baseline.mjs` 与 `36-baseline-scope.mjs` 直接读 `process.argv`
// （棘轮基准的显式覆盖口，见那两份文件），它不经过本文件的解析，但**是**合法参数，
// 故一并放行并登记进用法。
const KNOWN_FLAGS = new Set(['--ci', '--check', '--list', '--help', '-h', '--full', '--write'])
const KNOWN_PREFIXES = ['--only=', '--preset=', '--skip=', '--profile=', '--base=']
const unknownArgs = argv.filter(
  (a) => !KNOWN_FLAGS.has(a) && !KNOWN_PREFIXES.some((p) => a.startsWith(p)),
)
if (unknownArgs.length) {
  console.error(red(`✗ 无法识别的参数：${unknownArgs.join(' ')}`))
  console.error('')
  console.error(USAGE)
  process.exit(2)
}
if (presetRaw !== null && only === null) {
  console.error(red(`✗ 未知档位：--preset=${presetRaw}`))
  console.error(dim(`  可用档位：${Object.keys(PRESETS).join(' / ')}（见 --list）。`))
  process.exit(2)
}
if (presetRaw !== null && onlyRaw !== null) {
  console.error(red('✗ `--preset=` 与 `--only=` 是两种写法，二选一'))
  console.error(dim('  档位就是常用组合的别名；要自定义组合请直接写 `--only=`。'))
  process.exit(2)
}
if ((CI || CHECK) && hasFlag('--write')) {
  console.error(red('✗ `--write` 不能与 `--check` / `--ci` 同时使用'))
  console.error(dim('  本地默认就会自动修复并暂存；只读复核请单独使用 --check 或 --ci。'))
  process.exit(2)
}
if (onlyRaw !== null && only.length === 0) {
  console.error(red('✗ `--only=` 是空清单（一个阶段都没有）'))
  console.error(dim('  要跑全部就不要给这个开关；要跑指定阶段就写 id（见 --list）。'))
  process.exit(2)
}

// ── 仓库身份：拒绝在**别的仓库**上跑 ────────────────────────────────────────
//
// 门禁的每个阶段都以**脚本所在的仓库**为准：各阶段模块自己解析 `repoRoot`
// （`path.resolve(scriptDir, '..', '..')`），docs 的守卫也各自锚定自己所在的位置。
// 所以从另一个仓库调用它，跑的是**另一个仓库**的门禁——而且会真的写它的
// `target/`、在它的临时区日志根里留下本轮日志，本地模式还会替它
// `git add`。
//
// 这不是「参数用错了」，是**静默作用在错误的仓库上**，所以这里拒绝而不是照跑。
// 失败形态：`commit.test.mjs` 的 `--gate` 用例在一个临时 git 仓库里
// 跑 `commit.mjs --dry-run --gate`，于是门禁在 symbio 上真的跑了起来——不但白跑，
// 它起的 cargo 还**抢走了 `.cargo-lock`**，让**正在跑的门禁**的 `cargo test -p symbio`
// 卡在 `Blocking waiting for file lock` 上。回归测试替被测系统制造锁争用，
// 是这一条要断掉的。
//
// 判据 = 调用方 cwd 的 git 根 ≠ 本脚本所在仓库根。调用方**不在任何 git 仓库里**时
// 不判（没有「另一个仓库」可言，且此时不存在「静默门禁错仓库」这个失败模式）。
const callerRoot = (() => {
  const r = spawnSync('git', ['rev-parse', '--show-toplevel'], {
    cwd: process.cwd(),
    encoding: 'utf8',
    shell: false,
  })
  return r.status === 0 && r.stdout.trim() ? r.stdout.trim() : null
})()
/** 路径等价：realpath 规范化 + Windows 下大小写不敏感（`d:\` 与 `D:\` 是同一个目录）。 */
const samePath = (a, b) => {
  const norm = (p) => {
    let q = p
    try {
      q = fs.realpathSync.native(p)
    } catch {
      /* 路径不存在也照比，只是少一层规范化 */
    }
    q = path.resolve(q).replace(/\\/g, '/')
    return process.platform === 'win32' ? q.toLowerCase() : q
  }
  return norm(a) === norm(b)
}
if (callerRoot && !samePath(callerRoot, repoRoot)) {
  console.error(red('✗ 门禁拒绝执行：调用方在**别的仓库**里'))
  console.error(`    调用方仓库：${callerRoot}`)
  console.error(`    本门禁属于：${repoRoot}`)
  console.error('')
  console.error('  门禁的每个阶段都以**脚本所在的仓库**为准（阶段模块自己解析仓库根，')
  console.error('  docs 的守卫也各自锚定自己所在的位置），所以从这里跑它，跑的是上面')
  console.error('  那个仓库的门禁——会真的写它的 target/、在它的临时区')
  console.error('  gate-logs/ 里留下本轮日志，本地模式还会替它 git add。')
  console.error('')
  console.error('  要门禁本仓库：cd 到它下面再跑；要门禁别的仓库：那个仓库得有自己的')
  console.error('  scripts/gate.mjs。')
  process.exit(2)
}

const NOISE =
  /^(?:\s*$|.*\r$|\s*(Compiling|Checking|Downloading|Downloaded|Updating|Locking|Adding|Removing|Finished|Blocking|Waiting|Fresh|Documenting|Building)\b)/

const fmtDuration = (ms) => {
  const s = Math.round(ms / 1000)
  return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`
}

/**
 * 命令型任务的默认超时。**没有超时才是卡死的成因**：cargo 等 `.cargo-lock`
 * （持有者可能是一个早已没人看、也没退出的构建进程）、前端工具等 stdin、网络
 * 下载挂住——这些都不产生任何输出，门禁于是永远不出结论，而台上看起来和「正在跑」
 * 一模一样。30 分钟是冷编译 + 最慢单例的宽松上界；`GATE_TASK_TIMEOUT_MS` 可覆盖。
 */
const DEFAULT_TASK_TIMEOUT_MS = (() => {
  const raw = Number(process.env.GATE_TASK_TIMEOUT_MS)
  return Number.isFinite(raw) && raw > 0 ? Math.floor(raw) : 30 * 60 * 1000
})()

/** 心跳间隔：长任务每这么久报一次「还在跑、最近看到了什么」。 */
const HEARTBEAT_MS = (() => {
  const raw = Number(process.env.GATE_HEARTBEAT_MS)
  return Number.isFinite(raw) && raw >= 0 ? Math.floor(raw) : 30_000
})()

/** 静默多久算「可能卡住」——心跳行从这一档起换告警语气。 */
const STALL_WARN_MS = 120_000

/**
 * 回收**整棵进程树**。只杀直接子进程会留下孙进程（cargo → rustc / rustdoc、
 * npm → node）继续持有 `.cargo-lock` 与 `target/` 写入权——一次超时就变成接下来
 * 每一轮都卡在 `Blocking waiting for file lock` 上。Windows 用 `taskkill /T`，
 * 其余平台退回 `SIGKILL`（本仓的卡死样本全部出自 Windows 的 cargo 锁）。
 */
function killTree(child) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return
  if (process.platform === 'win32') {
    spawnSync('taskkill', ['/pid', String(child.pid), '/T', '/F'], { stdio: 'ignore', windowsHide: true })
  }
  try {
    child.kill('SIGKILL')
  } catch {
    /* 已经退出 */
  }
}

/**
 * 本轮**正在跑**的子进程。存在的唯一理由是中断时要能收掉整棵树（见 SIGINT 段）。
 *
 * 不收的代价是**跨轮**的：e2e 用例起的 `symbio-cli.exe` 活过了父进程，下一轮 cargo
 * 在链接期报 `failed to remove file ... 拒绝访问`（运行中的 exe 不可替换）。那条失败
 * 会先占住 `.cargo-lock` 让别的构建排队，再被每个用例重试一遍——一次 Ctrl+C
 * 于是变成「下一轮门禁 9 分钟且全红」。所以中断必须与超时一样做整树回收。
 */
const liveChildren = new Set()

function run(o) {
  const {
    label,
    cmd,
    args = [],
    cwd = repoRoot,
    timeoutMs = DEFAULT_TASK_TIMEOUT_MS,
    echo = 'filtered',
    env,
    quiet = false,
  } = o
  // `quiet`：并发批里**不往 stdout 写任何东西**——多个任务同时 echo 会交错成
  // 不可读的乱码（`▸ a … ▸ b … ok (1s) ok (2s)`）。详情仍完整落在各自的日志
  // 文件里，批跑完由调用方按原顺序打印一行结论。单任务（非并行）行为不变。
  // 统计式输出（默认）下串行任务也不再印起跑标记——通过的任务连一行都不占，
  // 「现在在跑什么」由心跳行（带任务名）与阶段统计行回答。
  if (!quiet && VERBOSE) process.stdout.write(`  ▸ ${label} … `)

  return new Promise((resolve) => {
    const started = Date.now()
    // 输出**先攒成块、收尾时一次 join**：`output += text` 在长任务（冷编译、
    // `cargo test --workspace` 的 MB 级 stdout）上是**平方级**的复制量——每来一块就要
    // 把已有全文重抄一遍。消费方（各阶段对全文做正则、求和用例数）要的是完整字符串，
    // 所以这里省的是复制，不是保留量。
    const chunks = []
    // **惰性 join**：`output` 做成 getter——只有真去读全文的任务（对输出做正则、求和用例数
    // 的那些）才付这一次拼接。绝大多数 `cmd` 型任务只看退出码，整轮的 MB 级 stdout
    // 从头到尾不该被拼成字符串。
    let outputCache = null
    const fullOutput = () => (outputCache === null ? (outputCache = chunks.join('')) : outputCache)
    let timedOut = false

    // **流式落盘**：边跑边写，进程被 kill / 超时 / Ctrl+C 时该任务的日志也已完整。
    // 早先只在 close 时一次性写，于是「跑挂了」恰恰等于「没有日志」——最需要它的
    // 那一刻它不存在（只能重跑一遍）。
    const dir = ensureLogDir()
    const logFile = path.join(dir, `${logFileName(label)}.log`)
    const sink = fs.createWriteStream(logFile, { flags: 'w' })
    // resolve 必须等 `sink` 刷完盘（见 `settle`）。`WriteStream` 的 `write()` 只是入队，
    // 而汇总的「失败详情」段是**再读那个文件**——满载时（冷编译抢盘）队尾还没落盘，
    // 读到的就是缺了末几行的半份日志，于是 `gate.test.mjs` 的「失败处必须有正文」判据
    // 在并发批次里随机假红。证据文件没写完就说「跑完了」，等于把最要紧的那份证据丢掉。
    let settled = false
    let pending = null
    const settle = (result) => {
      if (settled) return
      settled = true
      pending = result
      let resolved = false
      const done = () => {
        if (resolved) return
        resolved = true
        resolve(result)
      }
      sink.end(done)
      // 日志句柄卡住（磁盘满 / 文件被占）不该让整轮门禁陪它一起挂死：
      // 结论先出来，缺的那段证据由 `failureDetail` 的「读不到」分支如实呈现。
      setTimeout(done, 2000).unref()
    }
    // 日志文件本身写不进去（本机实测过：批量删除守卫 / 文件被占用）不能让整轮门禁吊死，
    // 也不能让一个没人接的 `error` 事件把门禁炸掉——带结果返回，缺的那段证据由
    // `failureDetail` 的「读不到」分支如实呈现。
    sink.on('error', () => {
      if (pending) resolve(pending)
    })

    const child = spawn(cmd, args, { cwd, shell: false, env: { ...process.env, ...env } })
    liveChildren.add(child)
    child.on('close', () => liveChildren.delete(child))
    let timer = null
    if (timeoutMs > 0) {
      timer = setTimeout(() => {
        timedOut = true
        const mark = quiet ? `      ⚠ [${label}] ` : '      '
        console.log(yellow(`${mark}超过 ${fmtDuration(timeoutMs)} 未结束，回收进程树…`))
        killTree(child)
      }, timeoutMs)
    }

    // **心跳**：三分钟的 `cargo doc` 与「卡死」在台上长得一模一样——两者都只有
    // 一行 `▸ label …` 之后再无动静。心跳把「还在跑」与「在等某个东西」分开：
    // 持续有输出 ⇒ 正常；长时间静默 ⇒ 标出来，并指认最常见的那个原因（cargo 锁）。
    // 并发批里也照打：行首带任务名，交错也能对上号。
    let lastLine = ''
    let lastActivity = Date.now()
    // **echo 攒下不刷**（统计式输出）：通过的任务不需要它的输出（全文在日志里），
    // 失败的任务需要它的**现场**——失败那一刻把攒下的行随条目名一起印出，让人
    // 不用开日志文件就能看到正文（`GATE_VERBOSE=1` 恢复实时逐行）。
    const echoed = []
    const beat =
      HEARTBEAT_MS > 0
        ? setInterval(() => {
            const silent = Date.now() - lastActivity
            if (silent < HEARTBEAT_MS) return
            const elapsed = fmtDuration(Date.now() - started)
            const tail = lastLine ? `，最近输出：${lastLine.slice(0, 100)}` : '，至今没有任何输出'
            if (silent >= STALL_WARN_MS) {
              console.log(
                yellow(
                  `      ⚠ [${label}] 已静默 ${fmtDuration(silent)}（总 ${elapsed}）${tail}` +
                    '——若这是 cargo，多半在等 `.cargo-lock`（日志里会出现 Blocking waiting for file lock）',
                ),
              )
            } else {
              console.log(dim(`      ⏳ [${label}] 已运行 ${elapsed}，静默 ${fmtDuration(silent)}${tail}`))
            }
          }, Math.max(1000, Math.min(HEARTBEAT_MS, 30_000)))
        : null
    const stopBeat = () => {
      if (beat) clearInterval(beat)
    }

    const consume = (chunk) => {
      const text = chunk.toString()
      chunks.push(text)
      sink.write(text)
      lastActivity = Date.now()
      for (const raw of text.split('\n')) {
        const line = raw.replace(/\r/g, '').trimEnd()
        if (!line) continue
        lastLine = line
        if (echo !== 'none' && !(echo === 'filtered' && NOISE.test(line))) {
          echoed.push(line)
          if (VERBOSE) console.log(`      ${dim(line)}`)
        }
      }
    }

    child.stdout?.on('data', consume)
    child.stderr?.on('data', consume)

    child.on('error', (err) => {
      if (timer) clearTimeout(timer)
      stopBeat()
      if (!quiet) {
        console.log(red('启动失败'))
        console.log(red(`      ${err.message}`))
      }
      sink.write(err.message)
      settle({
        ok: false,
        code: null,
        signal: null,
        get output() {
          return fullOutput() + err.message
        },
        timedOut,
        logFile,
        ms: Date.now() - started,
      })
    })

    child.on('close', (code, signal) => {
      if (timer) clearTimeout(timer)
      stopBeat()
      const ok = code === 0 && signal === null && !timedOut
      const ms = Date.now() - started
      if (!quiet) {
        if (ok) {
          if (VERBOSE) console.log(green(`ok (${fmtDuration(ms)})`))
        } else {
          // 失败现场随条目走：攒下的输出先印（VERBOSE 下已实时刷过，不重复），
          // 紧跟结果行——不必开日志文件就能看到正文。
          if (!VERBOSE) for (const l of echoed) console.log(`      ${dim(l)}`)
          if (timedOut) console.log(yellow(`超时（已 kill，${fmtDuration(ms)}）`))
          else console.log(red(`失败 (exit=${code}${signal ? `, ${signal}` : ''}, ${fmtDuration(ms)})`))
        }
      }
      settle({ ok, code, signal, get output() { return fullOutput() }, timedOut, logFile, ms })
    })
  })
}

/**
 * 本轮**变更范围**（`gate.d/_scope.mjs`）——「这一轮该不该跑某个阶段」的唯一来源。
 *
 * **惰性求值**：`--help` / `--list` / 被拒绝的参数都走不到阶段执行，却都会构造 `ctx`；
 * 在那里白跑两条 git 命令既没必要，也让「只看清单」这类只读动作带上副作用面
 * （与日志目录懒建同一条理由）。第一次真问 `ctx.scope` 时才去算。
 */
let SCOPE = null
const scopeOf = () => (SCOPE ??= resolveScope({ repoRoot, base: valOf('--base='), full: hasFlag('--full') || CI }))

const ctx = {
  repoRoot,
  scriptDir,
  logDir,
  ci: CI,
  write: WRITE,
  profile,
  /** 本轮变更范围；阶段用 `needs: [...]` 声明自己吃哪个面（见 `runStage`）。 */
  get scope() {
    return scopeOf()
  },
  // 棘轮向上自动上调：仅本地门禁写回并暂存（CI 无法提交，只亮绿灯）。见 `_shared.ratchetOrBump`。
  autoBump: !CI,
  run,
  /** 手写日志（自定义任务自己产出的文本）。返回落盘路径，便于结果里带回去。 */
  log(name, text) {
    const dir = ensureLogDir()
    const file = path.join(dir, `${logFileName(name)}.log`)
    fs.writeFileSync(file, text, 'utf8')
    return file
  },
}

// 阶段来源 = `scripts/gate.d/`，外加 `GATE_EXTRA_STAGES` 指向的目录（**测试注入口**）。
//
// 为什么需要这个口：`gate.test.mjs` 有两条判据要跑一个**必然失败**的阶段，才能端到端
// 验到「失败详情」与「每轮一个日志目录」。它原先直接把演示阶段写进 `scripts/gate.d/`
// ——那等于让测试**改门禁自己的活配置**，两个后果都实测到了：
//   ① 任何扫这个目录的判据（`gate-wiring-audit` 的 GW-005）会扫到它，红得毫无道理，
//      而且**随机**——谁先跑谁看见，串行时不显形，一并发就显形；
//   ② 清理失败（批量删除守卫 / 文件被占用）就把一个未登记的阶段**永久**留在仓里，
//      此后每一轮门禁都红，而红的原因早就不在场了。
// 注入口把「测试要一个坏阶段」与「仓里有哪些阶段」分开：临时目录里的阶段用完即弃，
// `scripts/gate.d/` 始终只包含**真的**阶段。
//
// ⚠️ 它是**注入**不是**豁免**：合并进来的阶段照常参与文件名排序、`--only` 校验、
// 并发分批，没有任何一条判据因为它的存在而放宽。不设它时行为与从前逐字一致。
const gateDir = path.join(scriptDir, 'gate.d')
const extraStageDir = process.env.GATE_EXTRA_STAGES
const stagePaths = new Map()
for (const dir of [gateDir, ...(extraStageDir ? [extraStageDir] : [])]) {
  for (const f of fs.readdirSync(dir).filter((f) => f.endsWith('.mjs') && !f.startsWith('_'))) {
    stagePaths.set(f, path.join(dir, f)) // 同名时后者（注入目录）覆盖前者
  }
}
const stages = []
// 来自注入目录的阶段 id：**它们不进校准文件**（见 `report()` 里 `recordRun` 的调用）。
// 测试夹具不是「这台机器跑门禁的真实成本」，把它记进历史会污染两件事：
// ① 超时预算（一个 300ms 的演示阶段会把同名任务的历史拉低）；
// ② LPT 起跑顺序（演示阶段有实测后，人工 `long` 标注就被实测覆盖——实测本该优先，
//    但那份「实测」测的是夹具，不是被测任务）。
const injectedStageIds = new Set()
for (const f of [...stagePaths.keys()].sort()) {
  const file = stagePaths.get(f)
  const mod = await import(pathToFileURL(file).href)
  if (mod.default?.id) {
    stages.push(mod.default)
    if (extraStageDir && path.resolve(path.dirname(file)) === path.resolve(extraStageDir)) {
      injectedStageIds.add(mod.default.id)
    }
  }
}

const enabled = (id) => (only ? only.includes(id) : true) && !skip.includes(id)

// ── 阶段 id 必须真的存在 ────────────────────────────────────────────────────
//
// **这是「静默假绿」唯一的入口**：`--only=backedn`（拼错）会让 `enabled()` 对每个
// 阶段都返回 false ⇒ 0 个阶段 ⇒ 报告「通过 0 / 0 全部通过」并退出 0。CI 上等于
// 悄悄少跑一整个 job，而日志里一片绿。同理 `--only=`（空清单，上面已拦）。
// 判据 = `gate.test.mjs`：拼错的 id 退出 2，且**不进入门禁主流程**。
const stageIds = new Set(stages.map((s) => s.id))
const unknownIds = [...new Set([...(only ?? []), ...skip])].filter((id) => !stageIds.has(id))
if (unknownIds.length) {
  console.error(red(`✗ --only / --skip 里的阶段 id 不存在：${unknownIds.join(', ')}`))
  console.error(dim(`  已知阶段：${stages.map((s) => s.id).join(', ')}`))
  console.error(dim('  拼错的 id 不会自己报错——它会让 0 个阶段「全部通过」，这正是这里要断掉的。'))
  process.exit(2)
}

// 结果按**阶段分组缓冲**，report 时按阶段顺序摊平。并发泳道下各阶段的完成时刻
// 交错，直接 push 会让汇总变成「谁快谁在前」；分组缓冲让中途（SIGINT）的汇总
// 也保持「按阶段归组、组内按任务序」。
const stageBuffers = new Map()
function bufferOf(stageId) {
  let buf = stageBuffers.get(stageId)
  if (!buf) stageBuffers.set(stageId, (buf = []))
  return buf
}
/**
 * 阶段 → **墙钟**耗时（ms）。`report` 据此给出「哪个阶段是瓶颈」。
 *
 * 为什么需要它：逐任务耗时在并发批里是相互争用后的数（同一批里 cargo 与 30 份
 * `node --test` 抢 CPU），加起来既不等于阶段耗时也不等于门禁耗时；而**阶段墙钟**
 * 才是可比的量。此前没有这一层，想回答「门禁的时间花在哪」只能重跑一遍并手工掐表
 * ——「重跑一遍才看得到」正是这份清单要消掉的东西（与失败日志同一条理由）。
 */
const stageMs = new Map()
// 每条结果都记下自己的日志文件（可能为 null：跳过项没跑命令），失败汇总据此
// 直接列出**这一项的文件名**——早先只给目录，68 个文件里要自己猜是哪个。
const record = (stageId, r) => bufferOf(stageId).push(r)
const collectedResults = () =>
  stages.filter((s) => stageBuffers.has(s.id)).flatMap((s) => stageBuffers.get(s.id))

function normalize(outcome) {
  if (outcome === 'skipped') return { pass: 'skipped', note: '' }
  if (outcome == null || outcome === true) return { pass: true, note: '' }
  if (typeof outcome === 'boolean') return { pass: outcome, note: '' }
  return { pass: outcome.ok !== false, note: outcome.note ?? '', logFile: outcome.logFile ?? null }
}

/**
 * 执行单个任务并**返回**结果（由调用方经 `record` 落入所属阶段的缓冲）——并发批要按**原顺序**
 * 落结果，只能由调用方统一 `record`。`quiet` 透传给 `run`（见其说明）。
 */
async function executeTask(stageId, t, { quiet = false } = {}) {
  if (t.when && !t.when(ctx)) {
    return {
      stage: stageId,
      label: t.label,
      pass: 'skipped',
      note: t.skipNote ?? '条件不满足',
      logFile: null,
      ms: null,
    }
  }
  if (t.cmd) {
    const r = await run({ ...t, env: t.env, quiet })
    return {
      stage: stageId,
      label: t.label,
      pass: r.ok,
      note: r.timedOut ? '超时终止' : r.ok ? '' : `exit=${r.code}${r.signal ? `, ${r.signal}` : ''}`,
      logFile: r.logFile,
      ms: r.ms,
    }
  }
  const started = Date.now()
  const outcome = normalize(await t.run(ctx))
  return {
    stage: stageId,
    label: t.label,
    pass: outcome.pass,
    note: outcome.note,
    logFile: outcome.logFile ?? null,
    ms: Date.now() - started,
  }
}

function stageHeader(index, title) {
  console.log()
  console.log(bold(`── 阶段 ${index}/${stages.length} · ${title} ${'─'.repeat(Math.max(0, 44 - title.length))}`))
}

const materialize = (s) => Array.from(typeof s.tasks === 'function' ? s.tasks(ctx) : s.tasks)

/**
 * 把启用的阶段切成「串行段 / 并发批」。
 *
 * **调度与打印共用这一份**：两处各推一遍的话，打印出来的编排会和实际跑的悄悄分叉，
 * 而分叉不会报错——`facts-write` 夹在批中间那次就是这样：本文件头写着「一整批」，
 * 实际跑成两段，白等一个 docs 的墙钟（6m25s）且没有任何信号。
 * 判据 = `gate.test.mjs`「阶段级并发必须连成一批」。
 */
function planLanes(list) {
  const groups = []
  for (let i = 0; i < list.length; ) {
    if (list[i].s.parallel) {
      const batch = []
      while (i < list.length && list[i].s.parallel) batch.push(list[i++])
      groups.push({ parallel: true, lanes: batch })
    } else {
      groups.push({ parallel: false, lanes: [list[i++]] })
    }
  }
  return groups
}
/** 编排的一行渲染：并发批包在 `[...]` 里、组内用 `∥`，串行段用 `→` 连接。 */
const renderPlan = (groups) =>
  groups
    .map((g) => (g.lanes.length > 1 ? `[${g.lanes.map((l) => l.s.id).join(' ∥ ')}]` : g.lanes[0].s.id))
    .join(' → ')

if (listOnly) {
  for (const [name, ids] of Object.entries(PRESETS)) {
    console.log(`${bold(`--preset=${name}`)} — ${ids.join(', ')}`)
  }
  console.log('')
  for (const [i, s] of stages.entries()) {
    const tasks = materialize(s)
    console.log(`${i + 1}. ${bold(s.id)} — ${s.title}（${tasks.length} 项）`)
    for (const t of tasks) console.log(`   · ${t.label}`)
  }
  process.exit(0)
}

// 临时落点在**开跑前**清空：所有子进程（`node --test` / e2e / cargo）继承
// `TMPDIR` / `TMP` / `TEMP`，所以系统临时区不再一轮叠一轮地留测试夹具。
// 嵌套门禁（`gate.test.mjs` 里 spawn 的）继承标记，复用父门禁的落点、不清空。
const gateTmp = prepareGateTmp()
nestedGate = !gateTmp.cleaned
if (gateTmp.cleaned) {
  console.log(dim(`  临时目录：${gateTmp.root}（本轮开始已清空）`))
}

// 泳道计划在**打印之前**就算出来：下面那行编排与真正的调度共用同一个 `lanePlan`
// （两处各推一遍必然分叉，而分叉不报错——见 `planLanes` 的注释）。
const lanes = stages.map((s, idx) => ({ s, idx })).filter(({ s }) => enabled(s.id))
const lanePlan = planLanes(lanes)

console.log(bold('══ 门禁 ══'))
console.log(dim(`  仓库根：${repoRoot}`))
console.log(
  dim(
    `  模式：${
      CI
        ? '--ci（不能提交 ⇒ 自动执行后有差异即报红）'
        : CHECK
          ? '--check（本地只读复核 ⇒ 有差异即还原并报红）'
          : '本地（自动执行 fmt / 事实文件生成，并把改写当场暂存）'
    }${profile ? ` · --profile=${profile}` : ''}`,
  ),
)
console.log(dim(`  阶段：${renderPlan(lanePlan)}`))
// 范围要在**跑之前**说出来：被跳过的阶段在汇总里只有一行 ⊘，而「为什么这轮这么短」
// 是读者看到的第一个问题。放在阶段行之后，是因为它解释的是那条编排里哪些会被跳过。
console.log(dim(`  范围：${scopeOf().reason}`))

// ── 机器能力档案：并发度与超时预算的唯一来源（`gate.d/_machine.mjs`） ──────
//
// **打印是机制的一部分，不是装饰**。自适应机制最大的风险不是算错，而是**没人
// 知道它在算**：慢机器上看到 `并发 cpu 2`，才知道门禁确实降级了（而不是「还是
// 那么慢，优化没用」）；快机器上看到 `并发 cpu 15`，才知道升级没白升。
// 不打印的话，两种机器上的体验都是「一个黑盒，反正要等」。
//
// 放在这里（而不是文件头）是为了让 `--help` / `--list` / 被拒绝的调用**不付**
// 那 170ms 的探测成本——它们走不到这一行。
MACHINE = await machine()
CONCURRENCY = MACHINE.slots.io
console.log(dim(`  机器：${describe(MACHINE)}`))
{
  const rounds = Math.max(0, ...Object.values(MACHINE.calibration.tasks ?? {}).map((t) => t.ms?.length ?? 0))
  if (MACHINE.discardedFingerprint) {
    console.log(
      dim(`  校准：机器指纹已变（上一份来自 ${MACHINE.discardedFingerprint}），历史作废、按本机重新起算`),
    )
  } else if (rounds > 0) {
    console.log(dim(`  校准：沿用本机历史（最多 ${rounds} 轮）⇒ 超时预算取实测中位数 × 2.5，长任务按实测耗时排序`))
  } else {
    console.log(
      dim(`  校准：本机首跑，暂无实测 ⇒ 超时预算按静态值 × ${MACHINE.cpuScale.toFixed(2)}（单核探针）`),
    )
  }
}
// 校准文件的剪枝判据 = **本轮的当前任务清单**（见 `setTaskKeyScope`）：文件里属于
// 已消失任务的键不会自己消失，而它们在 `describe()` 的统计里和活键长得一模一样。
// 所以起跑前把每个阶段的 `tasks()` 物化一遍收键（这一遍不跑任何东西，只是读清单）。
//
// 误删的缓冲由 `recordRun` 那边承担，不靠这里猜：宽限期 7 天 + 「只在本轮真跑过的
// 阶段里剪」，因此 `--only=`、Ctrl+C 中断、以及改名的新键（当轮就盖上 `seenAt`）
// 都碰不到。唯一多付的是各阶段 `tasks()` 被物化两遍（这里与 `runStage` 各一遍）——
// 它们是纯读路径，其中 msrv 那遍要跑一次 `cargo metadata`，已在该阶段内记忆化。
{
  const planned = new Set()
  for (const { s } of lanes) for (const t of materialize(s)) planned.add(`${s.id}::${t.label}`)
  setTaskKeyScope(planned)
}

// 到这里参数已全部校验通过、阶段即将开跑 ⇒ 这一轮**真的会发生**，此时建目录、
// 写指针都名实相符（`--help` 与被拒绝的调用走不到这里，所以不会留空目录）。
const relLog = (path.relative(repoRoot, ensureLogDir()) || '.').replace(/\\/g, '/')
console.log(dim(`  本轮日志：${relLog}/（每轮一个目录，留最近 ${KEEP_RUNS} 轮；失败项的末 ${FAIL_TAIL_LINES} 行会直接印在汇总里）`))

/**
 * 并发跑一批任务（连续标记 `parallel: true` 的那些），并发度 `limit`。
 *
 * **结果按原顺序落**：`out` 预分配 + worker 从共享游标取任务，因此汇总表的顺序
 * 恒等于任务声明顺序，不受完成先后影响（否则「谁快谁排前面」，两次运行的日志
 * 顺序都不同，对比就白费力气）。
 *
 * 批内强制 `quiet`：多个子进程同时往 stdout 写会交错成乱码，详情改由各自日志
 * 承载（失败时当场点名条目 + 日志路径），控制台只保留一行结论。
 *
 * **`summary: true` 的任务只在失败时补印结论行**（见 `lastLogLine`）：「N 条规则
 * 全部通过」这类最后一行在统计式输出下不逐条占行（通过的看阶段统计行即可）；
 * 失败时它就是那条判据自己的结论，印在条目名下面。批内静音是为了不交错，
 * 不是为了丢掉结论——此前守卫本体因为要保住这一行而被排除在并发之外，整段串行
 * 32s；「结论行」与「并发」从来不是二选一。
 *
 * **`long: true` 的任务先起**（LPT：最长者先做）。并发池按声明序发任务，于是长杆
 * 排在中间就得等前几波短任务跑完才开工——而它的时长往往比其余全部任务加起来
 * 还长，那几波等待是纯加项。先起之后这段等待消失。
 * **只影响起跑顺序，不影响判定、不影响汇总顺序**（`out`
 * 仍按声明序落）。它是个**时长提示**不是判据：写错了最多白排一次序。
 */
function lastLogLine(file) {
  if (!file) return null
  try {
    const lines = stripAnsi(fs.readFileSync(file, 'utf8'))
      .split('\n')
      .map((l) => l.trim())
      .filter(Boolean)
    return lines.length ? lines[lines.length - 1] : null
  } catch {
    return null // 日志读不到不该改变判定，只是少一行提示
  }
}

/**
 * 任务的「起跑权重」：越大越先起（LPT，最长者先做）。
 *
 * 两个来源，**实测优先**：
 *
 * 1. **本机上一轮的实测耗时**（`_machine.mjs::measuredMs`，中位数窗口 5 轮）。
 *    这是最准的——「谁慢」本来就是一个只有跑过才知道的问题。
 * 2. 没有实测时退回**人工标注** `long: true`。它只在**首跑**（或换机后的首跑）
 *    有用，是冷启动的拐杖：新加一个慢测试时，标注能立刻让它在第一批就起，
 *    而不必先慢一轮、下一轮才被排对。
 *
 * 为什么不是「只用实测」：换机器后历史被丢弃，那一刻没人知道谁慢，若不给人工
 * 标注留位置，新机器上的**每一轮首跑**都会退化成「按声明序」，而声明序里长杆
 * 往往排在中间——那正是这一轮要修掉的浪费。
 *
 * 为什么不是「只用标注」：标注会过时。慢测试被优化掉之后，标注还挂着，于是它
 * 一直抢第一批的位子；反过来，某个测试变慢了而没人补标注，就永远排不上。
 * 实测会自己跟上。
 */
function taskWeight(stageId, t) {
  const measured = measuredMs(MACHINE, stageId, t.label)
  if (measured != null) return measured
  return t.long ? 1e9 : 0
}

async function runConcurrent(stageId, tasks, limit) {
  const out = new Array(tasks.length)
  // 起跑顺序：按 `taskWeight` 降序（见上）。**只是取任务的下标顺序变了**，
  // `out` 仍按原下标落 ⇒ 汇总表的顺序与判定完全不受影响。`sort` 在 V8 里是稳定的，
  // 所以同权重任务的相对次序仍是声明序。
  const order = tasks
    .map((_, i) => i)
    .sort((a, b) => taskWeight(stageId, tasks[b]) - taskWeight(stageId, tasks[a]))
  let cursor = 0
  const worker = async () => {
    for (;;) {
      if (cursor >= order.length) return
      const idx = order[cursor++]
      out[idx] = await executeTask(stageId, tasks[idx], { quiet: true })
    }
  }
  await Promise.all(Array.from({ length: Math.min(limit, tasks.length) }, worker))

  for (const [i, r] of out.entries()) {
    record(stageId, r)
    // 统计式输出：通过的只计数（阶段尾一行统计），不逐条占行；失败 / 跳过
    // 当场点名（条目名 + 理由 + 日志路径），失败现场的正文由两处承载：
    // 此刻的失败详情段（末 N 行）与那份完整日志。
    if (r.pass === true) continue
    printResult(r)
    if (tasks[i].summary && r.pass !== 'skipped') {
      const file = Array.isArray(r.logFile) ? r.logFile[0] : r.logFile
      const line = lastLogLine(file)
      if (line) console.log(dim(`      ${line}`))
    }
  }
}

/**
 * 一个**非通过**结果的当场点名：条目名、耗时、理由、日志路径。
 * 串行分支与并发批共用同一形状——失败在阶段段里就能定位到条目，不必等汇总。
 */
function printResult(r) {
  const mark = r.pass === 'skipped' ? yellow('⊘') : red('✗')
  const took = r.ms != null ? dim(` (${fmtDuration(r.ms)})`) : ''
  console.log(`  ${mark} ${r.label}${took}${r.note ? yellow(` — ${r.note}`) : ''}`)
  const list = Array.isArray(r.logFile) ? r.logFile : r.logFile ? [r.logFile] : []
  const logs = list.map((f) => path.relative(repoRoot, f).replace(/\\/g, '/')).join(', ')
  if (logs) console.log(dim(`      日志：${logs}`))
}

/** 一个阶段的统计行：全绿时 `✓ N/N（墙钟）`，有失败 / 跳过时三分项都列出来。 */
function stageStatsLine(rows, wallMs) {
  const fail = rows.filter((r) => r.pass === false).length
  const skip = rows.filter((r) => r.pass === 'skipped').length
  const ok = rows.length - fail - skip
  const wall = wallMs != null ? dim(`（${fmtDuration(wallMs)}）`) : ''
  if (fail === 0 && skip === 0) return console.log(green(`  ✓ ${ok}/${rows.length}${wall}`))
  console.log(
    `  ${green(`✓ ${ok}`)}${fail ? ` · ${red(`✗ ${fail}`)}` : ''}${skip ? ` · ${yellow(`⊘ ${skip}`)}` : ''}${wall}`,
  )
}

/**
 * 阶段声明的并发度 → 具体数字。
 *
 * 阶段模块是**同步 import** 的（加载时就要求 `concurrency` 是个数），而机器档案
 * 是异步探测的（要等 120ms 的负载采样）。所以阶段不能直接写数字，只能声明
 * **任务类型**，由这里在运行期解析：
 *
 * - `concurrency: <number>` —— 写死的数，仅用于「这个阶段的并发与机器无关」的
 *   极少数情形（目前没有）。**不要用它来表达「我实测过 8 挺好」**——那正是这次
 *   要清掉的东西：8 是某台机器的快照，不是性质。
 * - `concurrencyKind: 'cpu'` —— 吃满每个核（rustc / cargo / vitest worker）。
 * - `concurrencyKind: 'io'`  —— 大部分时间在等文件系统，超订有益（审计脚本）。
 * - 都不写 —— 用默认值（`slots.io`，任务级并发绝大多数是审计与测试）。
 */
function resolveConcurrency(s) {
  if (typeof s.concurrency === 'number') return s.concurrency
  if (!MACHINE) return CONCURRENCY
  if (s.concurrencyKind === 'cpu') return MACHINE.slots.cpu
  if (s.concurrencyKind === 'io') return MACHINE.slots.io
  return CONCURRENCY
}

async function runStage(s, index) {
  stageHeader(index + 1, s.title)
  const stageStart = Date.now()
  // ── 阶段级「按变更范围跳过」 ──────────────────────────────────────────────
  //
  // 阶段用 `needs: ['rust']` 声明**它的判据吃哪个面**（各阶段在自己的文件头写清
  // 为什么是这几个面）。本轮改动一个都没碰到 ⇒ 记一条 `⊘` 并写明理由，不是静默消失
  // ——`` 的判据是「没跑」必须与「跑过且绿」在输出上可区分，`⊘` 行就是那个区分。
  //
  // 三条边界：
  // ① **范围不可得时 `hits()` 恒真**，所以这里不会因为算不出范围而少跑（fail-open 在
  //    `_scope.mjs` 里，不在调用点——调用点若自己兜底，两处判据必然分叉）；
  // ② `needs` 缺省 = 无条件跑。**新增阶段默认全跑**，要收窄必须显式声明：写错一个
  //    数组的代价是白跑几分钟，漏写一个的代价是假绿；
  // ③ 本判定**不改变任何一条判据的内容**，只改变它这一轮要不要执行。
  if (Array.isArray(s.needs) && s.needs.length > 0) {
    const scope = scopeOf()
    if (!scope.hits(s.needs)) {
      const note = skipReason(scope, s.needs)
      console.log(yellow(`  ⊘ ${note}`))
      record(s.id, {
        stage: s.id,
        label: '（本阶段按变更范围跳过）',
        pass: 'skipped',
        note,
        logFile: null,
        ms: 0,
      })
      stageMs.set(s.id, (stageMs.get(s.id) ?? 0) + (Date.now() - stageStart))
      stageStatsLine(bufferOf(s.id), Date.now() - stageStart)
      return
    }
  }
  const tasks = materialize(s)
  // **一个阶段产出 0 项 = 这条判据这一轮没人跑**，而汇总表上它连一行都没有——
  // 「跑过了」与「没得跑」看起来一模一样。实测的现成例子是 msrv：阶段写死了  之前
  // 那两个顶层目录，拆成 crate 之后路径不存在，于是每一轮都只产出 0 项，`rust-version`
  // 又变回「没人验证的一句话」，而 CI 那个 job 一直绿。
  // 判据在 `gate-wiring-audit`（GW-006，静态同一形状）；这里管**真跑的那一轮**。
  // 确实允许为空的阶段自声明 `mayBeEmpty: '<为什么>'`，空则记一条 skipped（可见，不隐身）。
  if (tasks.length === 0) {
    const reason = typeof s.mayBeEmpty === 'string' && s.mayBeEmpty.trim() ? s.mayBeEmpty.trim() : null
    record(s.id, {
      stage: s.id,
      label: '（本阶段产出 0 项）',
      pass: reason ? 'skipped' : false,
      note: reason ?? '阶段没有产出任何检查项 ⇒ 判据空转（GW-006）：要么修派生，要么声明 `mayBeEmpty`',
      logFile: null,
      ms: 0,
    })
    stageMs.set(s.id, (stageMs.get(s.id) ?? 0) + (Date.now() - stageStart))
    stageStatsLine(bufferOf(s.id), Date.now() - stageStart)
    return
  }
  const limit = resolveConcurrency(s)
  let i = 0
  while (i < tasks.length) {
    // 连续标记 `parallel` 的任务合成一批并发跑；其余照旧串行——cargo 命令
    // **必须**串行（同 target 目录会争 `.cargo-lock`，见 CONCURRENCY 处说明）。
    if (tasks[i].parallel) {
      const batch = []
      while (i < tasks.length && tasks[i].parallel) batch.push(tasks[i++])
      await runConcurrent(s.id, batch, limit)
    } else {
      const r = await executeTask(s.id, tasks[i++])
      record(s.id, r)
      // 统计式输出：失败 / 跳过当场点名，不等到汇总（失败现场与条目同屏）。
      if (r.pass !== true) printResult(r)
    }
  }
  // 阶段**墙钟**耗时（不是任务耗时之和）：瓶颈定位要的是「这一阶段占了多少墙钟」。
  // 并发批下逐任务耗时是相互争用后的数，加起来没有意义；阶段墙钟才是可比的量。
  stageMs.set(s.id, (stageMs.get(s.id) ?? 0) + (Date.now() - stageStart))
  // 阶段统计行：通过的任务不逐条占行，这一行是本阶段的全部结论。
  stageStatsLine(bufferOf(s.id), Date.now() - stageStart)
}

/**
 * 并发跑一批「相互无数据依赖」的阶段（连续标 `parallel: true` 的那些）。
 * 与任务级批同构：worker 从共享游标取泳道。
 *
 * 并发度**不按核数线性给**：每个阶段内部自己有限流（docs 的 io 路数、backend 的
 * 单路 cargo、msrv 的独立 target），阶段之间再乘一遍就是重复放大。实测本机
 * （8 逻辑核）整批各条泳道同时开是有效的，所以 `mid`/`high` 不限制。
 *
 * **低配机器要限制**：`low` 档（≤4 核 或 ≤8GB）上整批同时跑，等于把各阶段
 * 已经降过一轮的并发再叠数层，swap 与调度开销会把「并发」吃回去。这类机器上
 * 批内只放 2 条泳道，剩下的排队——总墙钟反而更短（排队次序见 `runStageBatch`
 * 里的泳道级 LPT）。
 */
async function runStageBatch(batch) {
  const cap = MACHINE?.tier === 'low' ? 2 : Math.max(2, CONCURRENCY)
  const limit = Math.min(batch.length, cap)
  // 批内**泳道级 LPT**（与任务级同构）：按上一轮实测阶段墙钟降序起跑，没有历史
  // 时保持声明序。为什么必要：`cap < 批长` 的机器（low 档 6 条泳道只开 2 条）上，
  // 起跑序就是「谁排队」——warm 轮里 backend 只要 25s，把 200s+ 的 docs 排到第二波
  // 就是白等一个 backend。`record` 仍按阶段归组、批结束各自打印，起跑序不影响判定。
  const order = [...batch].sort(
    (a, b) => (stageWallMs(MACHINE, b.s.id) ?? -1) - (stageWallMs(MACHINE, a.s.id) ?? -1),
  )
  // 批内争用进超时预算：按**实际同时跑的泳道数**分机器来算（见 `_machine.setBatchLanes`）。
  // 为什么是实际并发而不是批长：low 档 cap=2 时后 4 条泳道在排队，不在抢机器——
  // 按批长放大是在为不存在的争用付预算（更晚才发现挂死）。独占时（批后串行段）为 1。
  setBatchLanes(limit)
  let cursor = 0
  const worker = async () => {
    for (;;) {
      const i = cursor++
      if (i >= order.length) return
      await runStage(order[i].s, order[i].idx)
    }
  }
  await Promise.all(Array.from({ length: limit }, worker))
}

const gateStarted = Date.now()
// 泳道调度：连续标 `parallel` 的阶段合成一批并发，其余照旧串行。
// `parallel` 语义见文件头「阶段级同构」一节；哪些阶段标了、为什么（以及为什么
// 某些阶段**不能**标），判据在各阶段自己的文件头。
// 泳道调度：连续标 `parallel` 的阶段合成一批并发，其余照旧串行。
// `parallel` 语义见文件头「阶段级同构」一节；哪些阶段标了、为什么（以及为什么
// 某些阶段**不能**标），判据在各阶段自己的文件头。计划在打印处已算出（`lanePlan`）。
for (const group of lanePlan) {
  if (group.lanes.length > 1) await runStageBatch(group.lanes)
  else {
    // 单泳道 = 独占机器：预算回到「不乘任何争用系数」的原点。不重置的话，
    // 批后那些串行阶段（vite build / e2e / facts）会继承批内放大系数。
    setBatchLanes(1)
    await runStage(group.lanes[0].s, group.lanes[0].idx)
  }
}

/** 汇总并给退出码。**中断时也走这里**（见下方 SIGINT/SIGTERM）——已跑完的结果、
 *  各自日志文件、失败归属都不该因为按了一次 Ctrl+C 就丢掉。 */
function report(interrupted = false) {
  const results = collectedResults()
  const failed = results.filter((r) => r.pass === false)
  const skipped = results.filter((r) => r.pass === 'skipped')
  const passed = results.length - failed.length - skipped.length

  // 阶段耗时（墙钟）：瓶颈定位的第二层。逐任务耗时在并发批里是**争用后**的数，
  // 加起来没有意义；阶段墙钟才是可比的量。并发批里的阶段相互重叠，故合计可能
  // 大于总耗时——这一点写在表头，免得读者拿它去加。
  const stageRows = [...stageMs.entries()].sort((a, b) => b[1] - a[1])

  // 把本轮实测并进 per-machine 校准文件：**下一轮的超时预算与起跑顺序靠它**。
  // 中断路径也记——已经跑完的那些任务耗时是真实数据，没有理由因为按了 Ctrl+C 丢掉。
  // 写失败不抛（见 `recordRun`）：记不下这次多快，不该改变这次的结论。
  //
  // **注入的阶段（`GATE_EXTRA_STAGES`）不记**：那是测试夹具，不是这台机器跑门禁的
  // 真实成本。实测踩过——`gate.test.mjs` 的 LPT 判据第二轮起就红，因为演示阶段的
  // 两个任务已经攒出了「实测耗时」，于是「人工标了 long 的先起」被实测覆盖了，
  // 而那份实测测的是 `-e "appendFileSync"`，与真实长杆毫无关系。
  if (MACHINE) {
    const measured = injectedStageIds.size ? results.filter((r) => !injectedStageIds.has(r.stage)) : results
    const wall = Object.fromEntries([...stageMs].filter(([id]) => !injectedStageIds.has(id)))
    const { stalePruned } = recordRun(MACHINE, measured, { stageWall: wall })
    // 剪了什么必须说出来（同上「打印是机制的一部分」）：一个键消失了是判据变了形状，
    // 读的人要靠这一行去对「那个任务是被删了还是改名了」。
    if (stalePruned.length) {
      const shown = stalePruned.slice(0, 4).join('、')
      console.log(
        dim(
          `  校准：剪掉 ${stalePruned.length} 个连续 7 天没再出现的任务键（${shown}${stalePruned.length > 4 ? ' …' : ''}）`,
        ),
      )
    }
  }

  // 运行清单落盘：终端的滚动缓冲会丢，文件不会。**中断路径也写**——正是那条
  // 路径最可能只剩这一个物证。逐项带日志文件名，供事后核对。
  //
  // 失败项**连末 N 行一起落盘**：清单是给人事后读的，只给路径等于让人再跑一次
  // （这正是 `_logs.mjs` 要治的病②）。清单与终端的失败详情同源同文。
  const failTailLines = Number(process.env.GATE_FAIL_TAIL) || FAIL_TAIL_LINES
  try {
    const lines = [
      `# 门禁运行清单${interrupted ? '（中断，未跑完）' : ''}`,
      `时间：${new Date().toISOString()}`,
      `轮次目录：${relLog}/`,
      `结论：通过 ${passed} / ${results.length}${skipped.length ? `（另有 ${skipped.length} 项未判定）` : ''}`,
      `总耗时：${fmtDuration(Date.now() - gateStarted)}`,
      '',
      ...results.map((r) => {
        const mark = r.pass === true ? '✓' : r.pass === 'skipped' ? '⊘' : '✗'
        // 耗时进清单：瓶颈定位只看这一个文件就够，不必重跑（控制台会滚动丢失）。
        const took = r.ms != null ? ` (${fmtDuration(r.ms)})` : ''
        const list = Array.isArray(r.logFile) ? r.logFile : r.logFile ? [r.logFile] : []
        const logs = list.map((f) => path.relative(repoRoot, f).replace(/\\/g, '/')).join(', ')
        return `${mark} [${r.stage}] ${r.label}${took}${r.note ? ` — ${r.note}` : ''}${logs ? `\n    日志：${logs}` : ''}`
      }),
      '',
      ...(failed.length
        ? [
            '## 失败详情（各失败项日志的末 ' + failTailLines + ' 行）',
            '',
            ...failed.flatMap((r) => {
              const { header, body } = failureDetail(r, { repoRoot, lines: failTailLines })
              return [header, ...body, '']
            }),
          ]
        : []),
      ...(stageRows.length
        ? [
            '## 阶段耗时（墙钟，降序）',
            '',
            '| 阶段 | 墙钟 |',
            '|---|---|',
            ...stageRows.map(([id, ms]) => `| ${id} | ${fmtDuration(ms)} |`),
            '',
            '> 并发批里的阶段相互重叠，故合计可能大于总耗时；逐任务耗时在批内是争用后的数。',
            '',
          ]
        : []),
    ]
    fs.writeFileSync(path.join(ensureLogDir(), '_summary.md'), lines.join('\n'), 'utf8')
  } catch {
    /* 清单只是副产品：写不进去也不该改变门禁结论 */
  }

  console.log()
  console.log(bold('══ 汇总 ══'))
  // 统计式汇总：每阶段一行统计（通过的条目不逐条占行——条目级明细全部在
  // `_summary.md`，那里逐项带耗时与日志路径）。失败 / 跳过随后逐条点名。
  for (const s of stages) {
    if (!stageBuffers.has(s.id)) continue
    const rows = stageBuffers.get(s.id)
    const fail = rows.filter((r) => r.pass === false).length
    const skip = rows.filter((r) => r.pass === 'skipped').length
    const ok = rows.length - fail - skip
    const wall = stageMs.get(s.id)
    const mark = fail > 0 ? red('✗') : ok === 0 ? yellow('⊘') : green('✓')
    const counts =
      fail === 0 && skip === 0 ? `${ok}/${rows.length}` : `${green(`✓ ${ok}`)}${fail ? ` · ${red(`✗ ${fail}`)}` : ''}${skip ? ` · ${yellow(`⊘ ${skip}`)}` : ''}`
    console.log(`  ${mark} ${s.id}：${counts}${wall != null ? dim(`（${fmtDuration(wall)}）`) : ''}`)
  }
  // 失败项逐条点名：阶段 + 条目 + 理由 + 日志路径——确切定位，不必重跑也不必翻目录。
  if (failed.length) {
    console.log()
    console.log(red(`  失败 ${failed.length} 项：`))
    for (const r of failed) printResult(r)
  }
  if (skipped.length) {
    console.log()
    for (const r of skipped) printResult(r)
  }
  console.log()
  console.log(
    `  通过 ${passed} / ${results.length}${skipped.length ? `（另有 ${skipped.length} 项未判定）` : ''}${interrupted ? '（中断，未跑完）' : ''}`,
  )
  console.log(dim(`  总耗时 ${fmtDuration(Date.now() - gateStarted)}`))
  // 阶段墙钟（降序）：一眼看出瓶颈在哪，不必重跑。与清单里那张表同源。
  if (stageRows.length) {
    console.log(
      dim(
        `  阶段耗时（墙钟，降序）：${stageRows.map(([id, ms]) => `${id} ${fmtDuration(ms)}`).join(' · ')}`,
      ),
    )
  }

  // 失败逐项：**日志末 N 行直接印在这里**，路径一并给出。
  //
  // 早先这里只列一行「· 任务 → 路径」，正文要自己去那个文件里翻——而门禁一轮
  // 7 分钟，人的下一个动作往往是「再跑一遍看看」（最坏：日志已被下一轮覆盖，
  // 白跑）。失败处的信息量与文件里的信息量之间不该隔一次重跑。
  //
  // 截断额度的三个旋钮都在 `gate.d/_logs.mjs`，`GATE_FAIL_TAIL` 覆盖行数。
  if (failed.length) {
    const lines = Number(process.env.GATE_FAIL_TAIL) || FAIL_TAIL_LINES
    console.log()
    console.log(bold('══ 失败详情 ══'))
    console.log(dim(`  以下取各失败项日志的末 ${lines} 行（GATE_FAIL_TAIL=<行数> 可调；完整输出在路径指向的文件里）`))
    for (const r of failed) {
      const { header, body } = failureDetail(r, { repoRoot, lines })
      console.log()
      console.log(red(`  ${header}`))
      for (const l of body) console.log(dim(l))
    }
  }

  console.log(dim(`  本轮日志目录：${path.relative(repoRoot, logDir).replace(/\\/g, '/') || '.'}/`))
  console.log(
    dim(
      `  完整清单（逐项耗时、日志路径与失败详情，无需重跑）：${relLog}/_summary.md（GATE_VERBOSE=1 可恢复逐条输出）`,
    ),
  )
  if (interrupted) {
    console.log(yellow('  已中断——以上为已跑完部分；本次运行日志已落盘，无需重跑即可查看。'))
    process.exit(130)
  }
  if (failed.length > 0) {
    console.log(red(`  失败 ${failed.length} 项。`))
    process.exit(1)
  }
  // **「全部跳过」不是「全部通过」。** 范围收窄（）之后，一轮门禁完全可能
  // 一个检查项都没跑（`--base=HEAD`、或改动只落在没有任何阶段声明输入面的路径上）。
  // 那时打「全部通过」与  判的是同一个病：`通过 0 / 5（5 项未判定）` 的下一行
  // 写着「全部通过」，读者记住的是后一行。这里改成如实说「没判定」，退出码仍是 0
  // ——没跑不是失败，但它也不是绿。
  if (passed === 0 && skipped.length > 0) {
    console.log(yellow(`  本轮没有执行任何检查项（${skipped.length} 项全部跳过）⇒ 未判定，不是「通过」`))
    process.exit(0)
  }
  console.log(green('  全部通过'))
  process.exit(0)
}

// 中断兜底：Ctrl+C / 被 kill 时把已有结果与日志归属打出来，别让人重跑一遍才看得到。
for (const sig of ['SIGINT', 'SIGTERM']) {
  process.on(sig, () => {
    console.log(yellow(`\n  收到 ${sig}，收尾中…`))
    // 先收子进程树再出汇总：`report()` 以 `process.exit` 收尾，会把仍在跑的子进程
    // 变成孤儿。孤儿里最贵的是 e2e 起的 `symbio-cli.exe`——它占着被链接的产物，
    // 让下一轮构建死在「换不掉文件」上（见 `liveChildren` 的说明）。
    for (const child of liveChildren) killTree(child)
    liveChildren.clear()
    report(true)
  })
}

report()
