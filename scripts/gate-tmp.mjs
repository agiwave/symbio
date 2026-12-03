// @gate lib
// 门禁临时目录：**一轮只有一个落点**（系统临时区下的 `symbio-gate-log/`）。
//
// 此前各回归测试与 e2e 通过 `os.tmpdir()` 在系统临时区各建各的临时目录，
// 门禁跑完从不回收，于是 `C:\tmp\ad-audit-*` 一类目录一轮叠一轮。这里把门禁
// 及其子进程的 `TMPDIR` / `TMP` / `TEMP` 都指到同一目录，并在本轮开跑前
// 清空；下轮只删这一棵树，不碰系统临时区里别的进程的目录。
//
// **必须留在仓外**：审计回归测试把夹具根当「一个独立仓库」扫，落在仓内时
// 向上找仓根会扫到真实仓库（假红）。所以统一在系统临时区，只收敛目录数。
//
// 门禁测试会再 spawn 门禁（`gate.test.mjs`）：子门禁继承标记，**不得再清空**，
// 否则会删掉父门禁正在使用的夹具。标记只在本进程树内传递，standalone 门禁
// 没有标记，照常清自己的落点。

import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

export const GATE_TMP_MARKER = 'SYMBIO_GATE_TMP_ROOT'
export const GATE_TMP_DIR = 'symbio-gate-log'

/**
 * 准备本轮门禁临时根。
 *
 * @param {{ env?: NodeJS.ProcessEnv, systemTmp?: string }} [opts]
 * @returns {{ root: string, cleaned: boolean }} `cleaned=false` 表示嵌套门禁复用了父根
 */
export function prepareGateTmp({ env = process.env, systemTmp = os.tmpdir() } = {}) {
  const inherited = env[GATE_TMP_MARKER]
  const root = inherited || path.join(systemTmp, GATE_TMP_DIR)
  if (!inherited) {
    fs.rmSync(root, { recursive: true, force: true })
    fs.mkdirSync(root, { recursive: true })
  } else {
    fs.mkdirSync(root, { recursive: true })
  }
  env[GATE_TMP_MARKER] = root
  env.TMPDIR = root
  env.TMP = root
  env.TEMP = root
  return { root, cleaned: !inherited }
}
