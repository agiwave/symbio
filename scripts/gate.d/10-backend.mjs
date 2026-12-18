// backend 阶段：根 workspace（仓库根的 `Cargo.toml`）统一检查链。
//
// 仓库根现在有一个 `Cargo.toml` `[workspace]`，成员为 `symbio`、`cli` 与 `apps/desktop`（Tauri 原生窗口壳），
// 共用一个 `target/`。因此 `cargo … --workspace` 一次就能覆盖全部，不必再像
// 从前那样分多个独立 workspace 各跑一遍（A 下跑不到 B 的测试）。
//
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import fs from 'node:fs'
import { cargoTestRun } from './_shared.mjs'
import { fastRustEnv } from '../rust-fast-env.mjs'

const scriptDir = path.dirname(fileURLToPath(import.meta.url))
const repoRoot = path.resolve(scriptDir, '..', '..')
// 根 workspace：所有 cargo 命令都从仓库根发起，靠 `--workspace` 覆盖全部成员。
const backendDir = repoRoot

export default {
  id: 'backend',
  title: '后端（cargo，根 workspace）',
  // 输入面：`rust`（`crates/**` 与 `apps/cli/**`、`apps/desktop/**` 的非 `.md` 文件、各 `Cargo.*`、
  // 工具链 / lint 档位）。**判据**是「编译与测试」，而它的输入里没有一个 `.md`
  // ——改文档时跑 `cargo test --workspace` 是纯代价（实测冷 1m24s、clippy 3m34s），
  // 得到的结论与上一轮逐字相同。范围求不出时 `needs` 不生效（全跑），见 `_scope.mjs`。
  needs: ['rust'],
  // 阶段级并发：本阶段只写 `target/`，与批内其他泳道无数据依赖——docs 守卫只读
  // 源码与 scripts，baseline 只读 git 历史与 scripts，msrv 用独立的
  // 临时区里的独立 target（不与 backend 争 `.cargo-lock`）。fmt 已拆到
  // `05-fmt.mjs` 屏障阶段（rustfmt 就地重写非原子，必须先于一切读 `.rs` 的泳道）。
  // ⚠️ frontend-build 不能进这批：编译 CLI 时 `build.rs` 在编译期内嵌
  //    `packages/ui/dist`，而 vite build 会重写它——见 `56-frontend-build.mjs`。前端另外三个
  //    任务不碰 `dist`，故拆到 `20-frontend-static.mjs` 进批（上面那句「只写 `target/`」
  //    对它同样成立）。
  parallel: true,
  tasks(ctx) {
    const tasks = []
    if (!fs.existsSync(path.join(backendDir, 'Cargo.toml'))) return tasks

    // 格式化在 `05-fmt.mjs`（屏障阶段）：它必须先于本阶段与 docs 守卫完成，
    // 而本阶段现在与 docs 并发，fmt 若还留在这里就等于和读方赛跑。

    // ⚠️ 这里**刻意没有** `cargo check --tests --workspace`——它曾是本阶段的第一步。
    //
    // 它被当成「比 clippy 快的类型检查」放在最前，但两者的产物**互不复用**：clippy
    // 走 `clippy-driver`，fingerprint 带 lint 标记，`check` 编出来的缓存一律不命中。
    // 实测（2026-10-08，本机 Windows / 20 核，改一处 symbio 源码后）：
    //   cargo check  -p symbio --tests       → 13.3s
    //   cargo clippy -p symbio --all-targets → 19.1s（**完全重新 Checking**，非复用）
    // 而 `clippy --all-targets` 的 target 集合是 `check --tests` 的**超集**
    // （lib + bins + tests + examples + benches ⊇ lib + bins + tests），且 clippy
    // 本身含完整类型检查 ⇒ check 那一遍是纯冗余。删掉它，workspace 级每次少一整遍
    // 编译（实测约 31s）。
    //
    // 需要「只要类型错误、不要 lint」的快速档时，正确做法是**单独跑** `cargo check`，
    // 而不是把它塞回门禁的必跑链里。

    // 测试只判执行结果；通过数随用例整理自由增减，不作为质量指标。
    tasks.push(
      cargoTestRun(ctx, {
        label: 'cargo test --workspace（全量）',
        cwd: backendDir,
        args: ['test', '--workspace'],
        env: fastRustEnv(),
      }),
    )

    // `dead_code` 的豁免与销账归 `scripts/audits/agent-dead-code-audit.mjs`（ / SD-001）：
    // clippy 只判其余 lint，`-A dead_code` 让开这一族，否则「B 类待接入能力」会把
    // `-D warnings` 变成一张永远红的清单。这不是放宽——新死码仍由 SD-001 按台账判红，
    // 台账外的死码过不了门禁。
    tasks.push({
      label: 'cargo clippy --all-targets --workspace -- -D warnings',
      cmd: 'cargo',
      args: ['clippy', '--all-targets', '--workspace', '--', '-D', 'warnings', '-A', 'dead_code'],
      cwd: backendDir,
      env: fastRustEnv(),
    })

    // B 类死码台账（）：源码里每一条 `dead_code` 都必须在册，台账里每一行也都
    // 必须仍然成立（已有消费者 / 符号不存在 / 批次已落地 ⇒ 红）。与 clippy 同泳道串行。
    tasks.push({
      label: 'agent 死码台账（ / SD-001）',
      cmd: process.execPath,
      args: [path.join(scriptDir, '..', 'audits', 'agent-dead-code-audit.mjs')],
      cwd: repoRoot,
    })

    // rustdoc 的两条 lint（断链 / 伪码块）**已废弃**（）：`cargo doc --no-deps
    // --workspace` 一次 core 改动实测 4m04s，是 backend 整阶段（clippy 8s + 测试构建
    // 17s + 测试运行 39s）的 4 倍，而它守的只是文档里的断链。判据降级为**一条命令**，
    // 需要时手跑，见 `docs/003-design/016-工程落地与验证.md` 的 。

    // cli release 二进制在本泳道尾部重建（e2e 的被测件）。放在这里的理由：
    // - `58-e2e` 的用例只等这份产物；原先构建在批后串行——改 Rust 的那一轮，
    //   一整遍 release 编译直接加在总墙钟上。放进泳道尾部，它与其他泳道的
    //   墙钟重叠，且沿用本泳道的 `.cargo-lock` 串行序（不新增跨泳道争用）。
    // - **无条件执行**，判「要不要重建」的是 `cli-binary.mjs` 的内容指纹，不是这里的
    //   `when`（判据同 `58-e2e`，两处共用同一条命令与同一份构建戳）。新鲜时它只是一次
    //   ~10ms 的指纹比对、不启动 cargo——而**这是一次通过，不是未判定**：这一项的判据是
    //   「本轮用的产物对得上源码」，不需要重建恰恰说明它成立。用 `when` 把它记成 ⊘
    //   会让每一轮绿灯都挂着一项「未判定」，而天天看见的红点/灰点最后就是没人看。
    // - CI 跳过（整项不进名单，而不是记一条 ⊘）：e2e job（`--only=e2e`）自备构建；
    //   把 release 加进 backend job 只会让那条 job 白多一遍编译。`58-e2e` 仍保留同一
    //   任务，`--only=e2e` / `--skip=backend` 的路线照旧自足。
    if (!ctx.ci) {
      tasks.push({
        label: 'cli: release 二进制（指纹过期 ⇒ 批内重建）',
        cmd: process.execPath,
        args: [path.join(scriptDir, '..', 'cli-binary.mjs')],
        cwd: repoRoot,
      })
    }

    if (ctx.profile) {
      // 仅构建后端（symbio + cli）；桌面原生窗口壳单独在 release 打包。
      tasks.push({
        label: `cargo build --profile ${ctx.profile} -p symbio -p symbio-cli`,
        cmd: 'cargo',
        args: ['build', '--profile', ctx.profile, '-p', 'symbio', '-p', 'symbio-cli'],
        cwd: backendDir,
        env: fastRustEnv({ release: ctx.profile === 'release' }),
      })
    }
    return tasks
  },
}
