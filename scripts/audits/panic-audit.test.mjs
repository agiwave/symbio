/**
 * panic-audit 回归测试
 *
 * 这条守卫的失效形态**只有一种**，而且是最坏的那种：**看不见**。
 *
 * 提取器一坏（正则改了、`stripTestModules` 形状变了、某处 `#[cfg(test)]` 没抹干净），
 * 它不会报错——它会**数出 0 个命中**，然后报「全部已登记」并退出 0。那正是它承诺要
 * 防的静默：守卫绿着，而健壮性面已经没人管。所以第一组用例拿**运行时导出的常量**
 * 做对照，任何提取失配立刻红。
 *
 * 第二组钉 PN-001…003 三个方向，第三组钉那三条「不判范围」的约定。
 *
 * 跑法：node --test scripts/audits/panic-audit.test.mjs
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import fs from 'node:fs'
import path from 'node:path'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { withTempTree } from '../fs-walk.mjs'
import { auditCase, expectAudit } from '../audit-assert.mjs'
import { BASELINE } from '../gate.d/_shared.mjs'

const script = fileURLToPath(new URL('./panic-audit.mjs', import.meta.url))
const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..')

/** 造一棵最小仓库：`files` 是 `相对路径 → 源码`，`regs` 是附在源码尾部的登记 */
function audit ({ files, regs = {}, roots = ['crates', 'apps'] } = {}) {
  return withTempTree({}, (root) => {
    for (const dir of roots) fs.mkdirSync(path.join(root, dir), { recursive: true })
    for (const [rel, body] of Object.entries(files)) {
      const abs = path.join(root, rel)
      fs.mkdirSync(path.dirname(abs), { recursive: true })
      const reg = (regs[rel] ?? [])
        .map(([fn, why]) => `\n// panic-allow ${rel.replace(/\\/g, '/')}::${fn}: ${why}\n`)
        .join('')
      fs.writeFileSync(abs, body + reg, 'utf8')
    }
    const r = spawnSync(process.execPath, [script, `--root=${root}`], {
      env: { ...process.env, NO_COLOR: '1' },
      encoding: 'utf8',
      timeout: 30000,
    })
    assert.ifError(r.error)
    return r
  }, { prefix: 'panic-audit-' })
}

const F = 'crates/x.rs'
const A = 'apps/main.rs'
const unwrapFn = 'pub fn f(a: Option<u32>) -> u32 {\n    a.unwrap()\n}\n'

// ── ① 提取器不许悄悄失配 ─────────────────────────────────────────────

test('真实仓库当前状态通过（防守卫在真仓库上误报）', () => {
  const r = spawnSync(process.execPath, [script], { env: { ...process.env, NO_COLOR: '1' }, encoding: 'utf8', timeout: 120000 })
  assert.equal(r.status, 0, r.stdout + r.stderr)
  const m = /panic-audit 通过：(\d+) 个登记项全部有非空理由，(\d+) 处/.exec(r.stdout)
  assert.ok(m, '通过信息里没有登记项/命中数 ⇒ 提取器可能已失配')
  assert.ok(Number(m[1]) > 0 && Number(m[2]) > 0, '真实仓库里数出 0 ⇒ 提取器与源码形状脱节')
  const roots = /crates (\d+) \/ apps (\d+)/.exec(r.stdout)
  assert.ok(roots && Number(roots[1]) > 0 && Number(roots[2]) > 0, 'crates / apps 必须分别计入审计')
})

auditCase('提取器不许把命中数数成 0：注入一处 unwrap 必须被数到', () => audit({ files: { [F]: unwrapFn }, regs: { [F]: [['f', '测试用登记']] } }), 0, [/1 个登记项全部有非空理由，1 处/])

// ── ② PN-001…003 ─────────────────────────────────────────────────────

auditCase('PN-001 未登记 ⇒ 红', () => audit({ files: { [F]: unwrapFn } }), 1, [/PN-001 crates\/x\.rs::f 有 1 处 panic 面未登记/])

auditCase('PN-001 任一扫描根缺失 ⇒ 红', () => audit({
    roots: ['crates'],
    files: { [F]: unwrapFn },
  }), 2, [/PN-001 审计范围不完整/])

auditCase('PN-002 理由为空 ⇒ 红（空理由的登记等于没有登记）', () => audit({ files: { [F]: unwrapFn }, regs: { [F]: [['f', '']] } }), 1, [/PN-002 crates\/x\.rs::f 的登记理由为空/])

auditCase('PN-003 登记了而代码里已无对应 panic 面 ⇒ 红（防豁免只增不减）', () => audit({
    files: { [F]: 'pub fn g() -> u32 {\n    1\n}\n' },
    regs: { [F]: [['g', '理由']] },
  }), 1, [/PN-003 crates\/x\.rs::g 有登记但代码里已无对应 panic 面/])

auditCase('apps 生产源码同样必须登记', () => audit({
    files: { [A]: unwrapFn },
  }), 1, [/PN-001 apps\/main\.rs::f 有 1 处 panic 面未登记/])

auditCase('apps 已登记 panic 计入独立读数', () => audit({
    files: { [A]: unwrapFn },
    regs: { [A]: [['f', '启动期不变量']] },
  }), 0, [/crates 0 \/ apps 1/])

/** 造 `n` 个各自独立、各自登记的函数，恰好 `n` 处 panic 面——不写死基线数，
 *  基线收紧后这条用例照样钉的是「超过上限那一格红」而不是某个历史数字。 */
function sitesAt(rel, n) {
  const names = Array.from({ length: n }, (_, i) => `site${i}`)
  return audit({
    files: {
      [rel]: names.map((name) => `pub fn ${name}(x: Option<u32>) -> u32 {\n    x.unwrap()\n}\n`).join('\n'),
    },
    regs: { [rel]: names.map((name) => [name, '测试用登记']) },
  })
}

auditCase(`apps panic 面超过独立上限 ⇒ 红（上限 ${BASELINE.appPanicSites}）`,
  () => sitesAt(A, BASELINE.appPanicSites + 1), 1,
  [new RegExp(`apps panic 面 ${BASELINE.appPanicSites + 1} > 基线 ${BASELINE.appPanicSites}`)])

auditCase(`crates panic 面超过独立上限 ⇒ 红（上限 ${BASELINE.panicSites}）`,
  () => sitesAt(F, BASELINE.panicSites + 1), 1,
  [new RegExp(`crates panic 面 ${BASELINE.panicSites + 1} > 基线 ${BASELINE.panicSites}`)])

auditCase('panic 面恰好等于上限 ⇒ 绿（边界不误伤）',
  () => sitesAt(A, BASELINE.appPanicSites), 0,
  [/panic-audit 通过/])

auditCase('登记必须写在同一个文件里（不能靠别处一张表蒙混）', () => audit({
    files: {
      [F]: unwrapFn,
      'crates/y.rs': 'pub fn h() {}\n// panic-allow crates/x.rs::f: 写在别的文件\n',
    },
  }), 1, [/PN-001 crates\/x\.rs::f/])

test('同文件内多个 panic 归并成一个登记项', () => {
  const body = 'pub fn f(a: Option<u32>, b: Option<u32>) -> (u32, u32) {\n    (a.unwrap(), b.expect("x"))\n}\n'
  const r = audit({ files: { [F]: body }, regs: { [F]: [['f', '理由']] } })
  expectAudit(r, 0, [/1 个登记项全部有非空理由，2 处/])
})

// ── ③ 三条「不判范围」的约定 ─────────────────────────────────────────

test('不判测试文件（*.test.rs / tests.rs）', () => {
  const r = audit({
    files: {
      'crates/x.rs': 'pub fn f() {}\n',
      'crates/x.test.rs': unwrapFn,
      'crates/tests.rs': unwrapFn,
    },
  })
  assert.equal(r.status, 0, r.stdout)
})

test('不判内联 #[cfg(test)] mod', () => {
  const r = audit({
    files: {
      [F]: 'pub fn f() {}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn t() {\n        let a: Option<u32> = None;\n        a.unwrap();\n    }\n}\n',
    },
  })
  assert.equal(r.status, 0, r.stdout)
})

auditCase('不判**单独带 #[cfg(test)] 的项**（stripTestModules 抓不到的那一层）', () => audit({
    files: {
      [F]:
        'pub fn f() {}\n\n#[cfg(test)]\npub(crate) fn assert_helper(p: &dyn T) {\n    p.open().expect("本协议应实现增量提取");\n}\n\n#[cfg(test)]\npub(crate) fn assert_other(p: &dyn T) {\n    p.open().expect("同上");\n}\n',
    },
  }), 0, [/0 个登记项/])

auditCase('整文件 #[cfg(test)] 的测试辅助不判（test_support 这类）', () => audit({
    files: { [F]: '#![cfg(test)]\n\n//! 测试辅助\n\npub fn f(a: Option<u32>) -> u32 {\n    a.unwrap()\n}\n' },
  }), 0, [/0 个登记项/])

auditCase('父模块里 #[cfg(test)] mod 声明的文件不判（声明与文件分居两处）', () => audit({
    files: {
      'crates/mod.rs': 'pub fn f() {}\n\n#[cfg(test)]\nmod helper;\n',
      'crates/helper.rs': unwrapFn,
    },
  }), 0, [/0 个登记项/])

auditCase('普通 mod 声明的文件照判（隔离不得误伤生产模块）', () => audit({
    files: {
      'crates/mod.rs': 'pub fn f() {}\n\nmod helper;\n',
      'crates/helper.rs': unwrapFn,
    },
  }), 1, [/PN-001 crates\/helper\.rs::f/])

auditCase('文件级 cfg(test) 之前的普通代码不整篇跳过', () => audit({
    files: { [F]: 'pub fn f(a: Option<u32>) -> u32 {\n    a.unwrap()\n}\n\n#![cfg(test)]\n' },
  }), 1, [/PN-001/])

test('不判注释里提到的形态（写「这里不能用 unwrap」不得自我命中）', () => {
  const r = audit({
    files: { [F]: '// 这里不能用 unwrap()，那会 panic!()\n/* 也不该 todo!() */\npub fn f() {}\n' },
  })
  assert.equal(r.status, 0, r.stdout)
})

auditCase('所属函数取「向上最近的 fn 定义行」', () => audit({
    files: { [F]: 'pub fn a() -> u32 {\n    let x: Option<u32> = None;\n    x.unwrap()\n}\n\npub fn b() {}\n' },
    regs: { [F]: [['a', '理由']] },
  }), 0, [/1 个登记项/])

test('两个 fn 各自的 panic 不许共用一条登记', () => {
  const body = 'pub fn a(x: Option<u32>) -> u32 {\n    x.unwrap()\n}\n\npub fn b(y: Option<u32>) -> u32 {\n    y.unwrap()\n}\n'
  const r = audit({ files: { [F]: body }, regs: { [F]: [['a', '理由']] } })
  expectAudit(r, 1, [/PN-001 crates\/x\.rs::b/])
})