/**
 * VDFS 地址换算 — 「浏览器地址 ↔ 数据地址」单测（node 环境）
 *
 * 数据地址（`<根>/<rel>`）与浏览器地址（`/vdfs/<rel>`）是两个概念，换算是
 * 路由宿主（`views/VdfsView.vue`）唯一的数据职责。它原先内联在宿主里——那里
 * 依赖 vue-router / store / 子组件，规则测不到，只能靠注释守。抽到
 * `schemas/vdfsAddress` 后这里钉住它。
 *
 * 钉住的三条：
 * 1. `:dir(.*)*` 的三种形态（多级数组 / 单级字符串 / 缺省空串）都能收口成
 *    「相对路径」，**空段不产生空路径段**（`['agent','']` ≠ `<根>/agent/`）。
 * 2. 非虚拟地址**一律兜底 `/vdfs`**：拼错的地址会静默打开一个空页面，
 *    宁可回首页也不能拼进 URL。前缀陷阱（`<根>XXX`）与根未引导同样落到兜底。
 * 3. 地址形态判定只看 `/vdfs/` 前缀：`/vdfs` 是首页，`/vdfs/<something>` 是深地址。
 * 4. 返回键 `shouldShowBack` 在深地址**之外**还要 `hasBackSource` 与「深过一级
 *    类别页」——冷启动 `replace` 落点（会话目录）地址虽深却无来源；左栏切类别
 *    得到的 `/vdfs/<挂载名>` 虽有来源却是平级页，两者都不显示（bug 回归）。
 */

import { describe, expect, it } from 'vitest'
import {
  isVdfsDeepPage,
  shouldShowBack,
  vdfsAddrOf,
  vdfsBrowserPathOf,
  VDFS_HOME_PATH,
} from '../vdfsAddress'
import { setVdfsRoot, resetVdfsRoot } from '../vdfsRoot'

// 合成根：与根名无关（见 schemas/__tests__/vdfs.spec.ts 的说明）
const ROOT = '@vfs'
setVdfsRoot(ROOT)

describe('vdfsAddrOf — 路由参数 → 数据地址', () => {
  it('缺省 / 空串 → 根', () => {
    expect(vdfsAddrOf(undefined)).toBe(ROOT)
    expect(vdfsAddrOf('')).toBe(ROOT)
    expect(vdfsAddrOf(null)).toBe(ROOT)
    expect(vdfsAddrOf([])).toBe(ROOT)
  })

  it('单级字符串', () => {
    expect(vdfsAddrOf('agent')).toBe('@vfs/agent')
  })

  it('多级数组（:dir(.*)* 的实际形态）', () => {
    expect(vdfsAddrOf(['agent', 'abc123'])).toBe('@vfs/agent/abc123')
    expect(vdfsAddrOf(['agent', 'abc123', 'workdir'])).toBe('@vfs/agent/abc123/workdir')
  })

  it('空段不产生空路径段（尾部空串被丢弃）', () => {
    expect(vdfsAddrOf(['agent', ''])).toBe('@vfs/agent')
    expect(vdfsAddrOf(['', 'agent'])).toBe('@vfs/agent')
  })

  it('空白串视为缺省', () => {
    expect(vdfsAddrOf('   ')).toBe(ROOT)
  })
})

describe('vdfsBrowserPathOf — 数据地址 → 浏览器地址', () => {
  it('根 → /vdfs', () => {
    expect(vdfsBrowserPathOf(ROOT)).toBe('/vdfs')
  })

  it('根之下 → /vdfs/<rel>（多级原样保留）', () => {
    expect(vdfsBrowserPathOf('@vfs/agent')).toBe('/vdfs/agent')
    expect(vdfsBrowserPathOf('@vfs/agent/abc123/workdir')).toBe('/vdfs/agent/abc123/workdir')
  })

  it('非 VDFS 地址一律兜底首页（不把外来地址拼进 URL）', () => {
    expect(vdfsBrowserPathOf('some/other/place')).toBe('/vdfs')
    expect(vdfsBrowserPathOf('')).toBe('/vdfs')
    expect(vdfsBrowserPathOf('/etc/passwd')).toBe('/vdfs')
  })

  it('null / undefined 也兜底首页（路由参数可能整体缺失）', () => {
    expect(vdfsBrowserPathOf(null as unknown as string)).toBe('/vdfs')
    expect(vdfsBrowserPathOf(undefined as unknown as string)).toBe('/vdfs')
  })

  it('前缀陷阱：根名加后缀不算在根之下', () => {
    expect(vdfsBrowserPathOf('@vfssomething')).toBe('/vdfs')
    expect(vdfsBrowserPathOf('@vfs2/agent')).toBe('/vdfs')
  })

  /**
   * ★ 根**未引导**（`vdfsRoot()` 为空串）时的退化。
   *
   * 此时前缀判据 `${root}/` 正好是 `/`，而 `/` 开头是**浏览器地址自己的形状**：
   * 不挡住就会把 `/symbio-root/agent` 这类地址当成虚拟地址接成
   * `/vdfs/symbio-root/agent`——一个打不开的空页面，且没有任何报错。
   * 「已换算过的地址」被二次换算正是它的来源（冷启动落点就吃过这个亏）。
   */
  it('根未引导 ⇒ 一律兜底首页（判不出虚拟就不是虚拟）', () => {
    resetVdfsRoot()
    try {
      expect(vdfsBrowserPathOf('/symbio-root/agent')).toBe('/vdfs')
      expect(vdfsBrowserPathOf('@vfs/agent')).toBe('/vdfs')
      expect(vdfsBrowserPathOf('agent')).toBe('/vdfs')
    } finally {
      setVdfsRoot(ROOT)
    }
  })

  it('往返一致：地址 → 路径 → 地址', () => {
    for (const rel of ['agent', 'agent/abc123', 'a/b/c']) {
      const addr = vdfsAddrOf(rel)
      const path = vdfsBrowserPathOf(addr)
      expect(path).toBe(`${VDFS_HOME_PATH}/${rel}`)
      expect(vdfsAddrOf(path.slice(VDFS_HOME_PATH.length + 1))).toBe(addr)
    }
  })

  it('方案根（`test://`）：地址、浏览器地址与往返一致', () => {
    setVdfsRoot('test://')
    try {
      expect(vdfsAddrOf('agent')).toBe('test://agent')
      expect(vdfsAddrOf('agent/abc')).toBe('test://agent/abc')
      expect(vdfsAddrOf(undefined)).toBe('test://')
      expect(vdfsBrowserPathOf('test://')).toBe(VDFS_HOME_PATH)
      expect(vdfsBrowserPathOf('test://agent/abc')).toBe('/vdfs/agent/abc')
      expect(vdfsBrowserPathOf('test://agentx')).toBe('/vdfs/agentx')
      for (const rel of ['agent', 'agent/abc', 'a/b/c']) {
        const addr = vdfsAddrOf(rel)
        expect(vdfsAddrOf(vdfsBrowserPathOf(addr).slice(VDFS_HOME_PATH.length + 1))).toBe(addr)
      }
    } finally {
      setVdfsRoot(ROOT)
    }
  })
})

describe('isVdfsDeepPage — 是否 push 出来的地址页', () => {
  it('/vdfs 是首页，不是深页面', () => {
    expect(isVdfsDeepPage('/vdfs')).toBe(false)
  })

  it('/vdfs/<something> 是深页面', () => {
    expect(isVdfsDeepPage('/vdfs/agent')).toBe(true)
    expect(isVdfsDeepPage('/vdfs/agent/abc123')).toBe(true)
  })

  it('路径缺失时不炸、也不算深页面', () => {
    expect(isVdfsDeepPage(null as unknown as string)).toBe(false)
    expect(isVdfsDeepPage(undefined as unknown as string)).toBe(false)
  })

  it('其他路由都不是深页面', () => {
    expect(isVdfsDeepPage('/')).toBe(false)
    expect(isVdfsDeepPage('/settings')).toBe(false)
    expect(isVdfsDeepPage('/vdfsx/agent')).toBe(false)
  })
})

describe('shouldShowBack — 返回键「深地址 + 有来源 + 深过一级类别」三条件', () => {
  it('冷启动落点：深地址但无 push 来源（replace 进去）⇒ 不显示', () => {
    // 这正是 bug 现场：冷启动落到会话目录，地址是 /vdfs/agent，却没有上一页。
    expect(shouldShowBack('/vdfs/agent', false)).toBe(false)
  })

  it('★ 左栏切类别：一级页即便有 push 来源也不显示（平级导航不是钻入）', () => {
    // 回归现场：冷启动在 /vdfs/agent，点左栏「模型」push 到 /vdfs/model，
    // history.state.back 非空 ⇒ 旧判据误显返回键。类别页恒是一级地址。
    expect(shouldShowBack('/vdfs/model', true)).toBe(false)
    expect(shouldShowBack('/vdfs/agent', true)).toBe(false)
    expect(shouldShowBack('/vdfs/plugin_manager', true)).toBe(false)
  })

  it('尾斜杠与 query 不改变「一级类别页」的判定', () => {
    expect(shouldShowBack('/vdfs/model/', true)).toBe(false)
    expect(shouldShowBack('/vdfs/model?select=x', true)).toBe(false)
  })

  it('用户 push 进子页：深地址、有来源且深过一级 ⇒ 显示', () => {
    expect(shouldShowBack('/vdfs/agent/abc123', true)).toBe(true)
  })

  it('首页即便有来源也不显示', () => {
    expect(shouldShowBack('/vdfs', true)).toBe(false)
  })

  it('非深地址即便误带来源也不显示', () => {
    expect(shouldShowBack('/settings', true)).toBe(false)
  })

  it('带 query 的深地址仍按前缀判定（route.fullPath 可直接传入）', () => {
    expect(shouldShowBack('/vdfs/agent/abc123?select=x', true)).toBe(true)
    expect(shouldShowBack('/vdfs/agent/abc123?select=x', false)).toBe(false)
  })
})
