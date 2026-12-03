import { test } from 'node:test'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { GATE_TMP_DIR, GATE_TMP_MARKER, prepareGateTmp } from './gate-tmp.mjs'

const withSystemTmp = (fn) => {
  const systemTmp = fs.mkdtempSync(path.join(os.tmpdir(), 'gate-tmp-test-'))
  try {
    return fn(systemTmp)
  } finally {
    fs.rmSync(systemTmp, { recursive: true, force: true })
  }
}

test('standalone 门禁：先清空旧落点，再让子进程共用同一个临时根', () => {
  withSystemTmp((systemTmp) => {
    const root = path.join(systemTmp, GATE_TMP_DIR)
    fs.mkdirSync(path.join(root, 'stale'), { recursive: true })
    fs.writeFileSync(path.join(root, 'stale', 'old.txt'), '上一轮的残留')

    const env = {}
    const out = prepareGateTmp({ env, systemTmp })

    assert.equal(out.cleaned, true)
    assert.equal(out.root, root)
    assert.equal(fs.existsSync(path.join(root, 'stale')), false, '旧落点必须被清空')
    assert.equal(fs.existsSync(root), true, '清空后必须重建临时根')
    assert.equal(env[GATE_TMP_MARKER], root)
    assert.equal(env.TMPDIR, root)
    assert.equal(env.TMP, root)
    assert.equal(env.TEMP, root)
  })
})

test('嵌套门禁：复用父门禁的临时根，不得清掉正在用的夹具', () => {
  withSystemTmp((systemTmp) => {
    const root = path.join(systemTmp, GATE_TMP_DIR)
    const live = path.join(root, 'live')
    fs.mkdirSync(live, { recursive: true })
    fs.writeFileSync(path.join(live, 'fixture.txt'), '父门禁正在用')

    const env = { [GATE_TMP_MARKER]: root }
    const out = prepareGateTmp({ env, systemTmp })

    assert.equal(out.cleaned, false)
    assert.equal(out.root, root)
    assert.equal(fs.readFileSync(path.join(live, 'fixture.txt'), 'utf8'), '父门禁正在用')
    assert.equal(env.TMPDIR, root)
    assert.equal(env.TMP, root)
    assert.equal(env.TEMP, root)
  })
})
