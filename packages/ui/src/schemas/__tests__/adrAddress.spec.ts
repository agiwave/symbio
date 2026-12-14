/**
 * VAP 地址换算 — 「浏览器地址 ↔ 数据地址」单测（node 环境）
 *
 * 数据地址（`<根>/<rel>`，如 `<方案>://agent/abc`）与浏览器地址（`/<rel>`，
 * 如 `/agent/abc`）是两个概念：后者就是前者去掉 scheme，首页 `/` = 方案根。
 * 换算是路由宿主（`views/AdrView.vue`）唯一的数据职责。它原先内联在宿主里
 * ——那里依赖 vue-router / store / 子组件，规则测不到，只能靠注释守。抽到
 * `schemas/adrAddress` 后这里钉住它。
 *
 * 钉住的三条：
 * 1. `:dir(.*)*` 的三种形态（多级数组 / 单级字符串 / 缺省空串）都能收口成
 *    「相对路径」，**空段不产生空路径段**（`['agent','']` ≠ `<根>/agent/`）。
 * 2. 非虚拟地址**一律兜底 `/`**：拼错的地址会静默打开一个空页面，
 *    宁可回首页也不能拼进 URL。前缀陷阱（`<根>XXX`）与根未引导同样落到兜底。
 * 3. 地址形态判定只看「是否首页」：`/` 是首页，其余 `/...` 都是深地址。
 * 4. 返回键 `shouldShowBack` 在深地址**之外**还要 `hasBackSource` 与「深过一级
 *    类别页」——冷启动 `replace` 落点（智能体目录）地址虽深却无来源；左栏切类别
 *    得到的 `/<挂载名>` 虽有来源却是平级页，两者都不显示（bug 回归）。
 */

import { describe, expect, it } from 'vitest'
import {
  isAdrDeepPage,
  shouldShowBack,
  adrAddrOf,
  adrBindingOf,
  adrBrowserPathOf,
  isAdrEntryAddr,
  ADR_HOME_PATH,
} from '../adrAddress'
import { setAdrRoot, resetAdrRoot } from '../adrRoot'

// 合成根：与根名无关（见 schemas/__tests__/adr.spec.ts 的说明）
const ROOT = '@vfs'
setAdrRoot(ROOT)

describe('adrAddrOf — 路由参数 → 数据地址', () => {
  it('缺省 / 空串 → 根', () => {
    expect(adrAddrOf(undefined)).toBe(ROOT)
    expect(adrAddrOf('')).toBe(ROOT)
    expect(adrAddrOf(null)).toBe(ROOT)
    expect(adrAddrOf([])).toBe(ROOT)
  })

  it('单级字符串', () => {
    expect(adrAddrOf('agent')).toBe('@vfs/agent')
  })

  it('多级数组（:dir(.*)* 的实际形态）', () => {
    expect(adrAddrOf(['agent', 'abc123'])).toBe('@vfs/agent/abc123')
    expect(adrAddrOf(['agent', 'abc123', 'workdir'])).toBe('@vfs/agent/abc123/workdir')
  })

  it('空段不产生空路径段（尾部空串被丢弃）', () => {
    expect(adrAddrOf(['agent', ''])).toBe('@vfs/agent')
    expect(adrAddrOf(['', 'agent'])).toBe('@vfs/agent')
  })

  it('空白串视为缺省', () => {
    expect(adrAddrOf('   ')).toBe(ROOT)
  })
})

describe('adrBrowserPathOf — 数据地址 → 浏览器地址', () => {
  it('根 → /', () => {
    expect(adrBrowserPathOf(ROOT)).toBe('/')
  })

  it('根之下 → /<rel>（多级原样保留，就是 VAP 地址去掉 scheme）', () => {
    expect(adrBrowserPathOf('@vfs/agent')).toBe('/agent')
    expect(adrBrowserPathOf('@vfs/agent/abc123/workdir')).toBe('/agent/abc123/workdir')
  })

  it('非虚拟地址一律兜底首页（不把外来地址拼进 URL）', () => {
    expect(adrBrowserPathOf('some/other/place')).toBe('/')
    expect(adrBrowserPathOf('')).toBe('/')
    expect(adrBrowserPathOf('/etc/passwd')).toBe('/')
  })

  it('null / undefined 也兜底首页（路由参数可能整体缺失）', () => {
    expect(adrBrowserPathOf(null as unknown as string)).toBe('/')
    expect(adrBrowserPathOf(undefined as unknown as string)).toBe('/')
  })

  it('前缀陷阱：根名加后缀不算在根之下', () => {
    expect(adrBrowserPathOf('@vfssomething')).toBe('/')
    expect(adrBrowserPathOf('@vfs2/agent')).toBe('/')
  })

  /**
   * ★ 根**未引导**（`adrRoot()` 为空串）时的退化。
   *
   * 此时前缀判据 `${root}/` 正好是 `/`，而 `/` 开头是**浏览器地址自己的形状**：
   * 不挡住就会把 `/symbio-root/agent` 这类地址当成虚拟地址再接成
   * `/symbio-root/agent`——一个打不开的空页面，且没有任何报错。
   * 「已换算过的地址」被二次换算正是它的来源（冷启动落点就吃过这个亏）。
   */
  it('根未引导 ⇒ 一律兜底首页（判不出虚拟就不是虚拟）', () => {
    resetAdrRoot()
    try {
      expect(adrBrowserPathOf('/symbio-root/agent')).toBe('/')
      expect(adrBrowserPathOf('@vfs/agent')).toBe('/')
      expect(adrBrowserPathOf('agent')).toBe('/')
    } finally {
      setAdrRoot(ROOT)
    }
  })

  it('往返一致：地址 → 路径 → 地址', () => {
    for (const rel of ['agent', 'agent/abc123', 'a/b/c']) {
      const addr = adrAddrOf(rel)
      const path = adrBrowserPathOf(addr)
      expect(path).toBe(`/${rel}`)
      expect(adrAddrOf(path.slice(1))).toBe(addr)
    }
  })

  it('方案根（`test://`）：地址、浏览器地址与往返一致', () => {
    setAdrRoot('test://')
    try {
      expect(adrAddrOf('agent')).toBe('test://agent')
      expect(adrAddrOf('agent/abc')).toBe('test://agent/abc')
      expect(adrAddrOf(undefined)).toBe('test://')
      expect(adrBrowserPathOf('test://')).toBe(ADR_HOME_PATH)
      expect(adrBrowserPathOf('test://agent/abc')).toBe('/agent/abc')
      expect(adrBrowserPathOf('test://agentx')).toBe('/agentx')
      for (const rel of ['agent', 'agent/abc', 'a/b/c']) {
        const addr = adrAddrOf(rel)
        expect(adrAddrOf(adrBrowserPathOf(addr).slice(1))).toBe(addr)
      }
    } finally {
      setAdrRoot(ROOT)
    }
  })
})

describe('isAdrDeepPage — 是否 push 出来的地址页', () => {
  it('/ 是首页，不是深页面', () => {
    expect(isAdrDeepPage('/')).toBe(false)
  })

  it('任意非首页的 /... 都是深页面（路径就是资源地址）', () => {
    expect(isAdrDeepPage('/agent')).toBe(true)
    expect(isAdrDeepPage('/agent/abc123')).toBe(true)
    expect(isAdrDeepPage('/settings')).toBe(true)
  })

  it('路径缺失时不炸、也不算深页面', () => {
    expect(isAdrDeepPage(null as unknown as string)).toBe(false)
    expect(isAdrDeepPage(undefined as unknown as string)).toBe(false)
  })

  it('query / hash 不改变首层判定', () => {
    expect(isAdrDeepPage('/?select=x')).toBe(false)
    expect(isAdrDeepPage('/agent?select=x')).toBe(true)
  })
})

describe('shouldShowBack — 返回键「深地址 + 有来源 + 深过一级类别」三条件', () => {
  it('冷启动落点：深地址但无 push 来源（replace 进去）⇒ 不显示', () => {
    // 这正是 bug 现场：冷启动落到智能体目录，地址是 /agent，却没有上一页。
    expect(shouldShowBack('/agent', false)).toBe(false)
  })

  it('★ 左栏切类别：一级页即便有 push 来源也不显示（平级导航不是钻入）', () => {
    // 回归现场：冷启动在 /agent，点左栏「模型」push 到 /model，
    // history.state.back 非空 ⇒ 旧判据误显返回键。类别页恒是一级地址。
    expect(shouldShowBack('/model', true)).toBe(false)
    expect(shouldShowBack('/agent', true)).toBe(false)
    expect(shouldShowBack('/plugin_manager', true)).toBe(false)
  })

  it('尾斜杠与 query 不改变「一级类别页」的判定', () => {
    expect(shouldShowBack('/model/', true)).toBe(false)
    expect(shouldShowBack('/model?select=x', true)).toBe(false)
  })

  it('用户 push 进子页：深地址、有来源且深过一级 ⇒ 显示', () => {
    expect(shouldShowBack('/agent/abc123', true)).toBe(true)
  })

  it('首页即便有来源也不显示', () => {
    expect(shouldShowBack('/', true)).toBe(false)
  })

  it('一级地址即便误带来源也不显示', () => {
    expect(shouldShowBack('/settings', true)).toBe(false)
  })

  it('带 query 的深地址仍按段数判定（route.fullPath 可直接传入）', () => {
    expect(shouldShowBack('/agent/abc123?select=x', true)).toBe(true)
    expect(shouldShowBack('/agent/abc123?select=x', false)).toBe(false)
  })
})

describe('adrBindingOf — 地址页绑定（打开的就是那个节点）', () => {
  it('★ 条目地址 → 父目录 + 选中这一项（/agent/<id> 要出对话页，不是它的第一个子目录）', () => {
    expect(adrBindingOf('@vfs/agent/abc123')).toEqual({ addr: '@vfs/agent', select: 'abc123' })
    expect(adrBindingOf('@vfs/model/Strata')).toEqual({ addr: '@vfs/model', select: 'Strata' })
    expect(adrBindingOf('@vfs/chat/room-1')).toEqual({ addr: '@vfs/chat', select: 'room-1' })
  })

  it('?dir=1 → 浏览它的内部（open-container 的「进入下一级」）', () => {
    expect(adrBindingOf('@vfs/agent/abc123', { dir: true })).toEqual({
      addr: '@vfs/agent/abc123',
      select: null,
    })
  })

  it('深链已给选中项时以它为准', () => {
    expect(adrBindingOf('@vfs/agent', { select: 'abc123' })).toEqual({
      addr: '@vfs/agent',
      select: 'abc123',
    })
    // 两者同时出现：选中项属于绑定地址的直接子项，地址本身不再被当作条目。
    expect(adrBindingOf('@vfs/agent/abc123', { select: 'definition' })).toEqual({
      addr: '@vfs/agent/abc123',
      select: 'definition',
    })
  })

  it('根 / 一级类别页 / 更深的内部地址 → 绑定地址自身', () => {
    expect(adrBindingOf('@vfs')).toEqual({ addr: '@vfs', select: null })
    expect(adrBindingOf('@vfs/agent')).toEqual({ addr: '@vfs/agent', select: null })
    expect(adrBindingOf('@vfs/agent/abc123/workdir')).toEqual({
      addr: '@vfs/agent/abc123/workdir',
      select: null,
    })
  })

  it('空选中项不算选中', () => {
    expect(adrBindingOf('@vfs/agent', { select: '  ' })).toEqual({ addr: '@vfs/agent', select: null })
  })

  it('isAdrEntryAddr 只认恰好两级', () => {
    expect(isAdrEntryAddr('@vfs/agent/abc123')).toBe(true)
    expect(isAdrEntryAddr('@vfs/agent/abc123/')).toBe(true)
    expect(isAdrEntryAddr('@vfs/agent')).toBe(false)
    expect(isAdrEntryAddr('@vfs')).toBe(false)
    expect(isAdrEntryAddr('@vfs/agent/abc123/workdir')).toBe(false)
  })
})
