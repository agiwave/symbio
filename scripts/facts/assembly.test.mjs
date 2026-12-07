/**
 * facts/assembly 回归测试
 *
 * 装配清单是**生成物**：它的价值全在「手改 / 漏声明 / 顺序冲突会红」。
 * 只测好输入的话，一个把所有校验都吞掉的生成器也能全绿。
 *
 * 跑法：node --test scripts/facts/assembly.test.mjs
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import assembly from './assembly.mjs'

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..')
const GEN_FILE = path.join(REPO, 'crates', 'symbio-platform', 'src', 'deploy', 'mod.rs')

/**
 * 一棵只有两个插件目录的临时仓库。
 * `overrides` 里的条目整份替换该插件的 `PLUGIN.yml`；值为 `null` 表示不写文件。
 */
function fixtureRepo(overrides = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'assembly-fact-'))
  const plugins = {
    alpha: 'plugin_id: alpha\nplugin_comment: 甲\nplugin_assembly: sub_agent\nplugin_order: 10\n',
    beta: 'plugin_id: beta\nplugin_comment: 乙\nplugin_assembly: sub_agent\nplugin_order: 20\n',
    ...overrides,
  }
  for (const [id, yml] of Object.entries(plugins)) {
    const dir = path.join(root, 'crates', `symbio-plugin-${id}`)
    fs.mkdirSync(dir, { recursive: true })
    if (yml !== null) fs.writeFileSync(path.join(dir, 'PLUGIN.yml'), yml)
  }
  return root
}

// 临时小仓库没有 REQUIRED_IDS 里的那些插件，注入空必装集避免校验误判；
// 「真仓一致性」用例单独用真实写死的必装集（见文件末）。
// 夹具仓库只有假插件，名单校验会因「vdfs 没有目录」判红（那是**真仓**的判据）：
// `strictRouting: false` 只关掉这一条，真仓渲染（gen-facts）走默认 true。
const render = (root, requiredIds = []) => assembly.render({ root, requiredIds, strictRouting: false })

function withRepo(overrides, fn) {
  const root = fixtureRepo(overrides)
  try {
    return fn(root)
  } finally {
    fs.rmSync(root, { recursive: true, force: true })
  }
}

test('两个插件 ⇒ 按 order 排序的子树清单，且**不**产出 id 常量', () => {
  withRepo({}, (root) => {
    const out = render(root)
    // 部署身份归插件自持（`src/lib.rs` 的 `pub(crate) const`）：没有跨 crate 读者的
    // 插件 id 不再进架构面，否则 core 又成了「全部插件名」的字典。
    assert.doesNotMatch(out, /PLUGIN_ID_ALPHA/)
    assert.doesNotMatch(out, /PLUGIN_ID_BETA/)
    const list = out.slice(out.indexOf('ASSEMBLY_SUB_AGENT_PLUGINS'))
    assert.ok(list.indexOf('"alpha"') < list.indexOf('"beta"'), '清单必须按 plugin_order 排序')
  })
})

test('仍是地址根 / 装配拓扑的 id ⇒ 照旧生成常量', () => {
  withRepo(
    {
      home: 'plugin_id: home\nplugin_assembly: none\n',
      alpha: 'plugin_id: alpha\nplugin_assembly: sub_agent\nplugin_order: 10\n',
    },
    (root) => {
      const out = render(root)
      assert.match(out, /pub const PLUGIN_ID_HOME: &str = "home";/)
      assert.doesNotMatch(out, /PLUGIN_ID_ALPHA/)
    },
  )
})

test('plugin_assembly: none ⇒ 不进子树清单', () => {
  withRepo(
    { beta: 'plugin_id: beta\nplugin_assembly: none\n' },
    (root) => {
      const out = render(root)
      const list = out.slice(out.indexOf('ASSEMBLY_SUB_AGENT_PLUGINS'))
      assert.doesNotMatch(list.slice(0, list.indexOf('];')), /"beta"/)
    },
  )
})

test('plugin_undisablable: true ⇒ 进不可停用集', () => {
  withRepo(
    { alpha: 'plugin_id: alpha\nplugin_assembly: sub_agent\nplugin_order: 10\nplugin_undisablable: true\n' },
    (root) => {
      const out = render(root)
      const list = out.slice(out.indexOf('ASSEMBLY_UNDISABLABLE_PLUGINS'))
      assert.match(list, /"alpha"/)
    },
  )
})

test('plugin_optional: true ⇒ 进可选集、不进核心集（）', () => {
  withRepo(
    { beta: 'plugin_id: beta\nplugin_comment: 乙\nplugin_assembly: sub_agent\nplugin_order: 20\nplugin_optional: true\n' },
    (root) => {
      const out = render(root)
      const core = out.slice(out.indexOf('ASSEMBLY_CORE_PLUGINS'), out.indexOf('ASSEMBLY_OPTIONAL_PLUGINS'))
      const optional = out.slice(out.indexOf('ASSEMBLY_OPTIONAL_PLUGINS'), out.indexOf('ASSEMBLY_UNDISABLABLE_PLUGINS'))
      assert.doesNotMatch(core, /"beta"/)
      assert.match(optional, /"beta"/)
      assert.match(optional.slice(0, optional.indexOf('];')), /"beta"/)
    },
  )
})

test('未声明 plugin_optional ⇒ 进核心集（默认装配且不可删除）', () => {
  withRepo({}, (root) => {
    const out = render(root)
    const core = out.slice(out.indexOf('ASSEMBLY_CORE_PLUGINS'), out.indexOf('ASSEMBLY_OPTIONAL_PLUGINS'))
    assert.match(core, /"alpha"/)
    assert.match(core, /"beta"/)
  })
})

test('插件自行声明 plugin_required ⇒ 抛错（必装由系统写死，）', () => {
  assert.throws(
    () =>
      withRepo(
        { beta: 'plugin_id: beta\nplugin_assembly: sub_agent\nplugin_order: 20\nplugin_required: true\n' },
        (root) => render(root),
      ),
    /不得自行声明必装/,
  )
})

test('必装集取自系统 REQUIRED_IDS，不来自插件声明', () => {
  // fixture 里两个插件都没有 required 声明；系统写死的必装 id 是 plugin_manager/agent/
  // loop/model/vdfs/ui_prefs，这个临时仓库一个都没有 ⇒ 必装集应为空，仍正常生成。
  withRepo({}, (root) => {
    const out = render(root)
    const required = out.slice(out.indexOf('ASSEMBLY_REQUIRED_PLUGINS'))
    const block = required.slice(0, required.indexOf('];'))
    assert.doesNotMatch(block, /"alpha"|"beta"/, '必装集不随插件声明变化')
  })
})

test('可选插件同时声明不可停用 ⇒ 抛错（恒空槽位无意义）', () => {
  assert.throws(
    () =>
      withRepo(
        { beta: 'plugin_id: beta\nplugin_assembly: sub_agent\nplugin_order: 20\nplugin_optional: true\nplugin_undisablable: true\n' },
        (root) => render(root),
      ),
    /不能同时是界面底座/,
  )
})

test('缺 PLUGIN.yml ⇒ 抛错（新插件必须带声明）', () => {
  assert.throws(
    () => withRepo({ beta: null }, (root) => render(root)),
    /缺少 crates\/symbio-plugin-beta\/PLUGIN\.yml/,
  )
})

test('plugin_id 与目录名不一致 ⇒ 抛错', () => {
  assert.throws(
    () => withRepo({ beta: 'plugin_id: gamma\nplugin_assembly: sub_agent\nplugin_order: 20\n' }, (root) => render(root)),
    /与目录名 .* 不一致/,
  )
})

test('plugin_order 重复 ⇒ 抛错（顺序不确定的清单不是清单）', () => {
  assert.throws(
    () =>
      withRepo(
        { beta: 'plugin_id: beta\nplugin_assembly: sub_agent\nplugin_order: 10\n' },
        (root) => render(root),
      ),
    /plugin_order 10 同时来自/,
  )
})

test('sub_agent 缺 plugin_order ⇒ 抛错', () => {
  assert.throws(
    () => withRepo({ beta: 'plugin_id: beta\nplugin_assembly: sub_agent\n' }, (root) => render(root)),
    /必须给整数 plugin_order/,
  )
})

test('真仓的生成物与各插件 PLUGIN.yml 一致（手改过它就红）', () => {
  const committed = fs.existsSync(GEN_FILE) ? fs.readFileSync(GEN_FILE, 'utf8') : ''
  assert.equal(committed, assembly.render({ root: REPO }))
})
