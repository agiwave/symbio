#!/usr/bin/env node
// @gate lib
/**
 * 仓库内临时区的**唯一 owner**。
 *
 * 门禁逐轮日志、MSRV / verify 的独立 cargo target、E2E 失败全文与耗时表、机器校准档案
 * 都是「本机工具链的账」：不是源码，`.gitignore` 只留一条 `tmp/`。落点若由各脚本各自
 * 拼字符串，改一次名字要搜全仓、注释里还会留下过期路径——所以这里同时拥有
 * **目录名**、**有哪些落点**和**拼接方式**，使用方只引用具名常量。
 *
 * ## 为什么导出的是「具名位置」而不是一个通用的 `tmpPath(...)`
 *
 * 通用拼接会把「临时区里有哪些子目录」重新散回各调用点：调用方仍要写
 * `tmpPath('gate-logs')` 这种字符串，搬家时照样要全仓搜索。具名导出把这份结构
 * 也收在本文件里，`grep -rn "tmp" scripts/` 不再命中业务脚本。
 *
 * ## 为什么是「相对仓根」而不是绝对路径
 *
 * 若干使用方（`e2e-order.mjs` 的读写、回归测试）要往**注入的** root 下落盘，
 * 绝对路径会把它们钉死在真实仓根上。故常量一律是相对仓根的路径，由持有 root 的
 * 调用方 `path.join(root, …)`；扫描口径用 {@link TMP_DIR_NAME}。
 */
import path from 'node:path'

/** 临时区目录名——`.gitignore` 里的同一条规则。 */
export const TMP_DIR_NAME = 'tmp'

/** 临时区内的相对路径（相对仓根）。 */
export const tmpRel = (...parts) => path.join(TMP_DIR_NAME, ...parts)

/** 门禁逐轮日志根（`gate.mjs` 写，门外读者按同一位置取）。 */
export const GATE_LOGS = tmpRel('gate-logs')

/** MSRV 阶段的独立 cargo target（不与日常 `target/` 争锁）。 */
export const MSRV_TARGET = tmpRel('msrv-target')

/** verify 阶段的独立输出目录。 */
export const VERIFY_TARGET = tmpRel('verify-target')

/** E2E 失败用例全文的落点（其下按 runId 分目录）。 */
export const E2E_FAILURES = tmpRel('e2e-failures')

/** E2E 实测耗时表（下一轮起跑顺序与并发度的输入）。 */
export const E2E_TIMES = tmpRel('e2e-case-times.json')

/** 机器校准档案（per-machine）。 */
export const GATE_CALIBRATION = tmpRel('gate-calibration.json')

/** 提示词 A/B 实验报告的落点。 */
export const PROMPT_AB = tmpRel('prompt-ab')
