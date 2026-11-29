// `35-baseline.mjs` 的 panic 棘轮回归测试。
//
// 为什么要单独一份：panic 面原本挂在通用 `BASELINE` 的 **floor** 棘轮里——
// 那个方向是为「测试数 / 断言数」设计的（`panic-allow panicSites:` 豁免就是为它存在的），
// 用它守「债务存量」会把合法的收紧判成放松，而真正的放松（上调）反倒不红。
// 本次把两格移进独立的 ceiling 棘轮，这里钉住三件事：
//   ① 提取器把 `panicSites` / `appPanicSites` 分别读成 `crates` / `apps` 两格；
//   ② 通用 floor 提取器不再包含它们（否则两边同时判，方向互相抵消）；
//   ③ `panic-sites` 这条清单项确为 ceiling，且 crates / apps 任一格上调都被 `ratchetErosion` 抓住。
//
// 跑法：node --test scripts/gate.d/35-baseline.test.mjs

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { ratchetErosion } from './_shared.mjs'
import { panicBaselineCells, qualityBaselineCells, RATCHETS } from './35-baseline.mjs'

const baselineText = (crates, apps) =>
  `export const BASELINE = {\n  verifyAsserts: 20,\n  coverageLines: 90,\n  panicSites: ${crates},\n  appPanicSites: ${apps},\n}\n`
const base = (text) => [{ ref: 'HEAD', text }]

test('panicBaselineCells：两格分别读成 crates / apps，且是 Number', () => {
  const cells = panicBaselineCells(baselineText(56, 7))
  assert.deepEqual([...cells], [['crates', 56], ['apps', 7]])
  for (const v of cells.values()) assert.equal(typeof v, 'number')
})

test('panicBaselineCells：缺格不猜数（基准早于 appPanicSites 引入时必须读不出 apps）', () => {
  const cells = panicBaselineCells('export const BASELINE = {\n  panicSites: 83,\n}\n')
  assert.deepEqual([...cells], [['crates', 83]])
})

test('qualityBaselineCells：panic 两格已从通用 floor 中排除，其余格保留', () => {
  const cells = qualityBaselineCells(baselineText(56, 7))
  assert.deepEqual([...cells], [['verifyAsserts', 20], ['coverageLines', 90]])
  assert.equal(cells.has('panicSites'), false)
  assert.equal(cells.has('appPanicSites'), false)
})

test('RATCHETS：panic-sites 是 no-waiver 的 ceiling 棘轮，读的是 _shared.mjs', () => {
  const ratchet = RATCHETS.find((r) => r.id === 'panic-sites')
  assert.ok(ratchet, 'RATCHETS 里没有 panic-sites ⇒ 放宽基线没人拦')
  assert.equal(ratchet.dir, 'ceiling')
  assert.equal(ratchet.file, 'scripts/gate.d/_shared.mjs')
  assert.equal(ratchet.cellsOf, panicBaselineCells)
  assert.equal(ratchet.waivers(baselineText(1, 1)).size, 0)
  assert.deepEqual(ratchet.envVar, undefined)
})

test('panic 棘轮：crates / apps 各自上调即放松 ⇒ 红；收紧 ⇒ 绿', () => {
  const oldText = baselineText(56, 7)
  const ratchet = RATCHETS.find((r) => r.id === 'panic-sites')
  const check = (current) =>
    ratchetErosion({ dir: ratchet.dir }, ratchet.cellsOf, current, base(oldText))

  assert.deepEqual(check(baselineText(56, 7)), [], '持平应绿')
  assert.deepEqual(check(baselineText(55, 6)), [], '两格同时收紧应绿')

  const cratesUp = check(baselineText(57, 7))
  assert.deepEqual(cratesUp.map((h) => [h.key, h.from, h.to]), [['crates', 56, 57]])

  const appsUp = check(baselineText(56, 8))
  assert.deepEqual(appsUp.map((h) => [h.key, h.from, h.to]), [['apps', 7, 8]])

  const bothUp = check(baselineText(57, 8))
  assert.deepEqual(bothUp.map((h) => h.key).sort(), ['apps', 'crates'])
})

test('panic 棘轮：删除一格在 ceiling 方向也算放松（`to` 为 null，不是漏掉）', () => {
  const ratchet = RATCHETS.find((r) => r.id === 'panic-sites')
  const hits = ratchetErosion(
    { dir: ratchet.dir },
    ratchet.cellsOf,
    'export const BASELINE = {\n  panicSites: 56,\n}\n',
    base(baselineText(56, 7)),
  )
  assert.deepEqual(hits.map((h) => [h.key, h.to]), [['apps', null]])
})
