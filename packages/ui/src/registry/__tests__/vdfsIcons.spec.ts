// @vitest-environment happy-dom
/**
 * VDFS 图标注册表 — 前端纯 UI 映射单测（happy-dom，覆盖 DOMParser 剪枝）
 *
 * 注册表只登记两件事：
 * - kind（或 kind:ext）→ 图标组件
 * - 动作 icon 名 / 动作 id → SVG path
 *
 * 资源的**存在 / 能力 / 寻址 / 顺序 / 标签**一律来自后端（VDFS 挂载点与节点），
 * 前端不硬编码类型清单；详情组件的装配在 `registry/vdfsRenderers.ts`，不在此断言。
 */
import { describe, expect, it, vi } from 'vitest'
import { defineComponent } from 'vue'
import { getActionIcon, iconForNode, iconFromSvg, registerVdfsIcon } from '../vdfsIcons'

const Dummy = defineComponent({ template: '<div />' })

/**
 * 图标登记与查找。
 *
 * ⚠️ 查找一律走 `iconForNode`（**唯一实现**）。从前还有 `getVdfsIcon(kind)` /
 * `getVdfsIconFor({kind, config_type})` 两个中间层，它们各自带一条「回退到
 * `icons[kind]`」的尾巴——那条尾巴会在第一步就用笼统的 kind（挂载点的 `dir`）
 * 把名字查询挡死。两个辅助函数已删除，**别再引入**：多一个入口就多一处能写错
 * 回退顺序的地方，而顺序正是本次事故的成因。
 */
describe('registerVdfsIcon / iconForNode（登记与查找）', () => {
  it('未登记的 kind 返回 undefined（走默认图标）', () => {
    expect(iconForNode({ kind: 'unknown-type' })).toBeUndefined()
  })

  it('主导航的六类资源均登记了独立图标', () => {
    for (const kind of ['model', 'mcp', 'subagent', 'skill', 'session', 'plugin_manager']) {
      expect(iconForNode({ kind }), `${kind} 缺图标`).toBeTruthy()
    }
  })

  it('ui_prefs 的 kind 级图标已登记（「界面」入口的真实节点不带 config_type）', () => {
    expect(iconForNode({ kind: 'ui_prefs', name: 'appearance' })).toBeTruthy()
  })

  it('会话内部各区段的 kind 均有独立图标（不然侧栏四个文件夹长得一样）', () => {
    // 后端声明的协议词：messages / inbox 在 `plugin/words.rs`，
    // subsession / dir 在 `workdir/mod.rs`。图标缺失只会退成文件夹兜底，
    // 不会有任何测试变红——因此这里逐个钉住。
    const kinds = ['messages', 'inbox', 'subsession', 'dir']
    for (const kind of kinds) {
      expect(iconForNode({ kind }), `${kind} 缺图标`).toBeTruthy()
    }
    // 互不相同：同一张图出现在四个区段上，等于没有导航
    const seen = new Set(kinds.map((kind) => iconForNode({ kind })))
    expect(seen.size).toBe(kinds.length)
  })

  it('可动态登记图标', () => {
    registerVdfsIcon('demo-icon-kind', Dummy)
    expect(iconForNode({ kind: 'demo-icon-kind' })).toBe(Dummy)
  })
})

describe('iconForNode 的项级分发（kind:config_type）', () => {
  it('插件管理清单的项级图标齐备（界面入口 + 各插件配置目录）', () => {
    // 清单 = 「界面」入口（appearance 归属 ui_prefs）+ 各插件条目（kind = plugin_manager）。
    // 「关于」不是插件，已从清单移除；市场不是清单节点。
    for (const ext of ['appearance']) {
      expect(
        iconForNode({ kind: 'ui_prefs', name: ext, config_type: ext }),
        `${ext} 项级图标缺失`,
      ).toBeTruthy()
    }
    for (const ext of ['session', 'local', 'web', 'gateway', 'telegram']) {
      expect(
        iconForNode({ kind: 'plugin_manager', name: ext, config_type: ext }),
        `${ext} 项级图标缺失`,
      ).toBeTruthy()
    }
  })

  it('项级键（kind:ext）优先于配置键与名字', () => {
    registerVdfsIcon('demo-kind', svgStub())
    registerVdfsIcon('demo-kind:demo-ext', Dummy)
    expect(iconForNode({ kind: 'demo-kind', name: 'demo-ext', config_type: 'demo-ext' })).toBe(Dummy)
  })

  it('非 string 的 config_type 被忽略（节点顶层扩展字段可能是任意类型）', () => {
    registerVdfsIcon('demo-kind-2', Dummy)
    const icons = [
      iconForNode({ kind: 'demo-kind-2', name: 'x', config_type: 42 }),
      iconForNode({ kind: 'demo-kind-2', name: 'x', config_type: '' }),
      iconForNode({ kind: 'demo-kind-2', name: 'x' }),
    ]
    expect(icons[0], '非 string 不得被当作配置键').toBe(Dummy)
    expect(icons[1], '空串不得被当作配置键').toBe(Dummy)
    expect(new Set(icons).size, '三种写法必须落同一张图').toBe(1)
  })

  it('未登记图标的类型返回 undefined', () => {
    expect(iconForNode({ kind: 'unknown-type' })).toBeUndefined()
  })
})

/** 造一个与 Dummy 不同的图标组件（用于断言「优先命中哪一个」） */
function svgStub() {
  return defineComponent({ template: '<svg />' })
}

/**
 * `iconForNode` —— **取图标这件事的唯一实现**。
 *
 * 这组用例锁定的是**一个真实缺陷**，不是形式检查。
 *
 * ## 事故经过
 *
 * `<根>` 的挂载点节点由后端 `composite/vdfs.rs::dir_node` 用 `VdfsNode::dir(...)`
 * 产出 —— 它的 `kind` 恒为 **`"dir"`**（`VDFS_KIND_DIR`），且**不带 `config_type`**；
 * 身份只有 name / title / description / access。而挂载点图标是登记在**裸名字**上的
 * （`session` / `model` / `subagent` / …）。
 *
 * 侧栏原先写的是「只按名字查一级」，能命中；卡片写的是「项级 → kind → 名字」三级。
 * 我为了「kind 优先」把侧栏第一跳改成 `kind`，却没保留**名字兜底**——`kind="dir"`
 * 查不到、`config_type` 又没有，于是主界面左栏的「会话 / 模型 / 子智能体 / MCP /
 * 技能 / 插件管理」整排退成了同一个默认图标。
 *
 * ## 这组用例为什么必须存在
 *
 * 该缺陷**类型检查抓不到**（`kind` 是 `string`，任何取值都合法），而 `iconForNode`
 * 返回 `undefined` 时调用方只是「不画图标」，不抛错、不报红——**静默退化**。
 * 唯一能钉住它的是把「真实后端形状」喂进来断言。
 *
 * ⚠️ 夹具里的 `kind` **必须是 `"dir"`**，不能图省事写成空串：后端从不发空 kind，
 * 拿一个不存在的形状做夹具，真回归来了照样是绿的。
 */
describe('iconForNode（按节点取图标的唯一实现）', () => {
  /** 后端 `composite/vdfs.rs::dir_node` 的真实形状：`kind = "dir"`、无 `config_type` */
  const ROOT_MOUNTS = [
    { name: 'session', title: '会话' },
    { name: 'model', title: '模型' },
    { name: 'subagent', title: '子智能体' },
    { name: 'mcp', title: 'MCP' },
    { name: 'skill', title: '技能' },
    { name: 'plugin_manager', title: '插件管理' },
  ]

  it('**主界面六个挂载点各得一张不同的图**（回归：kind=dir 时它们曾整排退成默认图）', () => {
    const icons = ROOT_MOUNTS.map((d) => iconForNode({ name: d.name, kind: 'dir' }))
    const detail = ROOT_MOUNTS.map((d, i) => `${d.name}=${icons[i] ? 'ok' : 'MISSING'}`).join(', ')
    expect(icons.every(Boolean), `有一项取不到图标：${detail}`).toBe(true)
    expect(new Set(icons).size, `图标重复（退成同一个默认图）：${detail}`).toBe(ROOT_MOUNTS.length)
  })

  it('kind 字段整个缺失（undefined）时同样按 name 出图', () => {
    for (const d of ROOT_MOUNTS) {
      expect(iconForNode({ name: d.name }), `${d.name} 取不到图标`).toBeTruthy()
    }
  })

  it('kind 为空串（后端不发，但形状合法）时也按 name 出图', () => {
    for (const d of ROOT_MOUNTS) {
      expect(iconForNode({ name: d.name, kind: '' }), `${d.name} 取不到图标`).toBeTruthy()
    }
  })

  it('项级键命中：plugin_manager 的分区靠 config_type 出图', () => {
    // 分区节点的 name 是插件名（如 telegram），kind 也不是分区名——
    // **只有 config_type 能命中**。只查 name 或只查 kind 都会退成默认图标。
    expect(
      iconForNode({ kind: 'plugin_manager', name: 'telegram', config_type: 'telegram' })
    ).toBeTruthy()
  })

  it('kind 级命中：会话内部区段按协议 kind 出图', () => {
    for (const kind of ['messages', 'inbox', 'subsession', 'dir']) {
      expect(iconForNode({ kind, name: 'whatever' }), `${kind} 取不到图标`).toBeTruthy()
    }
  })

  it('全未命中 → undefined（由调用方决定兜底，而不是在这里随便画一个）', () => {
    expect(iconForNode({ kind: 'no-such-kind', name: 'no-such-name' })).toBeUndefined()
  })

  it('空节点不炸（缺 kind / name 时按 undefined 处理）', () => {
    expect(iconForNode({})).toBeUndefined()
  })
})

describe('插件自报图标（SVG 内容即图标，前端零字典）', () => {
  const PATH_A = '<path d="M1 1L9 9"/>'
  const PATH_B = '<circle cx="12" cy="12" r="10"/>'

  it('iconFromSvg 把插件给的 SVG 内容包成组件，同串缓存复用', () => {
    const a = iconFromSvg(PATH_A)
    expect(a).toBeTruthy()
    expect(iconFromSvg(PATH_A), '同一串 SVG 应复用同一组件实例').toBe(a)
  })

  it('非字符串 / 空串按未自报处理（返回 undefined）', () => {
    expect(iconFromSvg(42)).toBeUndefined()
    expect(iconFromSvg('')).toBeUndefined()
    expect(iconFromSvg('   ')).toBeUndefined()
    expect(iconFromSvg(undefined)).toBeUndefined()
  })

  it('不同 SVG 内容得到不同组件——图标长什么样全由插件决定', () => {
    expect(iconFromSvg(PATH_A)).not.toBe(iconFromSvg(PATH_B))
  })

  it('节点自报 plugin_icon 优先于 name/kind 登记（内容即权威）', () => {
    const gear = iconForNode({ kind: 'plugin_manager', name: 'some-unregistered-plugin' })
    const declared = iconForNode({
      kind: 'plugin_manager',
      name: 'some-unregistered-plugin',
      plugin_icon: PATH_B,
    })
    expect(declared).toBeTruthy()
    expect(declared, '自报 SVG 不应与齿轮兜底相同').not.toBe(gear)
    expect(declared, '渲染的就是插件给的那一串 SVG').toBe(iconFromSvg(PATH_B))
  })

  it('plugin_icon 非字符串时回退到既有登记链，不留空白', () => {
    const fallback = iconForNode({ kind: 'plugin_manager', name: 'session' })
    expect(iconForNode({ kind: 'plugin_manager', name: 'session', plugin_icon: 42 })).toBe(fallback)
  })

  it('★ 旧版图标名不是 SVG 内容：不画空图，回退到既有登记链', () => {
    // 回归现场：老 manifest 里是 `plugin_icon: session` / `terminal`，前端曾把它
    // 当图元包进 <svg>，结果插件卡片的图标位整排空白。
    expect(iconFromSvg('session')).toBeUndefined()
    expect(iconFromSvg('terminal')).toBeUndefined()
    const fallback = iconForNode({ kind: 'plugin_manager', name: 'session' })
    expect(iconForNode({ kind: 'plugin_manager', name: 'session', plugin_icon: 'session' })).toBe(
      fallback
    )
  })

  it('多个插件各报不同 SVG ⇒ 各得互不相同的图标（整排齿轮回归）', () => {
    const svgs = [PATH_A, PATH_B, '<rect x="1" y="1" width="8" height="8"/>']
    const icons = svgs.map((svg) => iconForNode({ kind: 'plugin_manager', name: 'p', plugin_icon: svg }))
    expect(icons.every(Boolean)).toBe(true)
    expect(new Set(icons).size).toBe(svgs.length)
  })

  it('合法片段按白名单顺序与 XML 转义重建，再缓存组件', () => {
    const raw = `<rect ry='2' x='1' width = "4" height="5" rx = '3' y='2' /> <path d='M1 &amp; 2'/>`
    const canonical = '<rect x="1" y="2" width="4" height="5" rx="3" ry="2"/><path d="M1 &amp; 2"/>'
    expect(iconFromSvg(raw)).toBe(iconFromSvg(canonical))
    expect(iconFromSvg(` \n${raw}\t `)).toBe(iconFromSvg(canonical))
  })

  it('全部允许的图元与几何属性均可渲染', () => {
    const svg =
      '<path d="M1 1h2"/><circle cx="1" cy="2" r="3"/>' +
      '<ellipse cx="1" cy="2" rx="3" ry="4"/><rect x="1" y="2" width="3" height="4" rx="5" ry="6"/>' +
      '<line x1="1" y1="2" x2="3" y2="4"/><polyline points="1,2 3,4"/><polygon points="1,2 3,4 5,6"/>'
    expect(iconFromSvg(svg)).toBeTruthy()
  })

  it.each([
    ['事件属性', '<path d="M1 1" onload="alert(1)"/>'],
    ['javascript 引用', '<path d="M1 1" href="javascript:alert(1)"/>'],
    ['外部 src', '<path d="M1 1" src="https://example.invalid/x.png"/>'],
    ['foreignObject', '<foreignObject><div xmlns="http://www.w3.org/1999/xhtml">x</div></foreignObject>'],
    ['嵌套 svg', '<svg><path d="M1 1"/></svg>'],
    ['重复属性', '<path d="M1 1" d="M2 2"/>'],
    ['命名空间前缀', '<svg:path d="M1 1"/>'],
    ['命名空间声明', '<path xmlns="http://www.w3.org/2000/svg" d="M1 1"/>'],
    ['script', '<script>alert(1)</script>'],
    ['image', '<image href="https://example.invalid/x.png"/>'],
    ['use', '<use href="#x"/>'],
    ['style / class / id', '<path d="M1 1" style="fill:red" class="x" id="x"/>'],
    ['animate', '<animate attributeName="href" values="javascript:alert(1)"/>'],
    ['文本', '<path d="M1 1">not-a-shape</path>'],
    ['注释', '<!-- hidden --><path d="M1 1"/>'],
    ['CDATA', '<path d="M1 1"><![CDATA[x]]></path>'],
    ['DOCTYPE', '<!DOCTYPE svg><path d="M1 1"/>'],
    ['解析失败', '<path d="M1 1">'],
  ])('拒绝 %s', (_label, svg) => {
    expect(iconFromSvg(svg)).toBeUndefined()
  })

  it('拒绝超过 16KiB、64 个元素或深度 4 的片段', () => {
    expect(iconFromSvg(`<path d="${'x'.repeat(16 * 1024)}"/>`)).toBeUndefined()
    expect(iconFromSvg(`<path d="${'é'.repeat(9000)}"/>`)).toBeUndefined()
    expect(iconFromSvg('<circle cx="1" cy="1" r="1"/>'.repeat(65))).toBeUndefined()
    expect(
      iconFromSvg('<path><circle><rect><line><polyline><polygon/></polyline></line></rect></circle></path>')
    ).toBeUndefined()
    expect(iconFromSvg('<circle cx="1" cy="1" r="1"/>'.repeat(64))).toBeTruthy()
  })

  it('DOMParser 不可用时按未声明处理', () => {
    vi.stubGlobal('DOMParser', undefined)
    try {
      expect(iconFromSvg(PATH_A)).toBeUndefined()
    } finally {
      vi.unstubAllGlobals()
    }
  })

  it('非法 plugin_icon 回退到既有登记链', () => {
    const fallback = iconForNode({ kind: 'plugin_manager', name: 'session' })
    expect(
      iconForNode({ kind: 'plugin_manager', name: 'session', plugin_icon: '<path onclick="x()"/>' })
    ).toBe(fallback)
  })
})

describe('getActionIcon（动作图标）', () => {
  it('语义动作 id 自带默认图标', () => {
    for (const id of ['save', 'test', 'delete', 'set-default', 'open-container']) {
      expect(getActionIcon({ id })).toBeTruthy()
    }
  })

  it('icon 名优先于动作 id（区分同 id 多形态，如「跳过校验保存」）', () => {
    expect(getActionIcon({ id: 'save', icon: 'save-skip' })).toBe(
      getActionIcon({ id: 'save-skip' })
    )
  })

  it('无映射 → undefined（渲染器回落为文字按钮）', () => {
    expect(getActionIcon({ id: 'whatever' })).toBeUndefined()
    expect(getActionIcon({ id: 'whatever', icon: 'nope' })).toBeUndefined()
  })
})
