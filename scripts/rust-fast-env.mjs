// 快速 Rust 编译环境：并行前端 + mold 链接器，供门禁里的 cargo 编译任务共用。
//
// 本仓固定 1.93.1 稳定版，而并行前端在这一版仍是 -Z 选项，需要 RUSTC_BOOTSTRAP
// 解锁。本机 20 核实测：并行前端（20 线程）+ mold + -j20 的 clean build 从
// 13.30s 降到 9.46s（约 1.41x）；单独换链接器或单独开并行前端都只有约 4%。
//
// 只在本机真的能跑 `ld.mold` 时才加 mold 参数——没装链接器的机器退回默认
// LLD，门禁不会因为环境缺件而变红。release 构建保留 bitcode：release 默认
// 带 thin LTO，`-C embed-bitcode=no` 与 LTO 互斥。
// @gate lib

import os from 'node:os'
import { spawnSync } from 'node:child_process'

let moldAvailable = null

function hasMold() {
  if (moldAvailable !== null) return moldAvailable
  if (process.platform !== 'linux') return (moldAvailable = false)
  const probe = spawnSync('ld.mold', ['--version'], { encoding: 'utf8', shell: false, stdio: 'ignore' })
  moldAvailable = probe.status === 0
  return moldAvailable
}

/**
 * 返回注入 cargo 任务的 env 片段。非 Linux 环境不改任何东西，避免把只在
 * Linux 验证过的参数带进 Windows CI。
 */
export function fastRustEnv({ release = false } = {}) {
  if (process.platform !== 'linux') return {}
  const threads = Math.max(1, Math.min(os.availableParallelism?.() ?? os.cpus().length, 32))
  const rustflags = [`-Zthreads=${threads}`]
  if (hasMold()) rustflags.push('-C', 'linker=cc', '-C', 'link-arg=-fuse-ld=mold')
  if (!release) rustflags.push('-C', 'embed-bitcode=no')
  return { RUSTC_BOOTSTRAP: '1', RUSTFLAGS: rustflags.join(' ') }
}
