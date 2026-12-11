// @vitest-environment happy-dom
/**
 * Icon — 四形态图标字符串的唯一渲染件
 *
 * 钉住的是「调用方不用关心解析」：同一个组件吃 SVG 片段 / 内置标识 / emoji /
 * `vap` 地址，输出是 `<svg>` 或一个 emoji 字符；非法值什么都不画。异步那一支
 * 还要证明**过期结果不覆盖新值**——图标在列表里会被复用，地址连续变化是常态。
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'

vi.mock('@/services/adr', () => ({ readAdr: vi.fn() }))

import { readAdr } from '@/services/adr'
import { ICON_VAP_PREFIX, clearIconCache } from '@/icons'
import Icon from '../Icon.vue'

/** 夹具经常量拼方案根——不写第二份根名（判据 S-010）。 */
const REMOTE = `${ICON_VAP_PREFIX}model/icon.svg`
const REMOTE_SVG = '<circle cx="12" cy="12" r="10"/>'
const OTHER = `${ICON_VAP_PREFIX}agent/icon.svg`
const OTHER_SVG = '<rect x="1" y="1" width="4" height="4"/>'

const content = (text: string) => ({ text, binary: false, size: text.length })

describe('Icon — 同步形态', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    clearIconCache()
  })

  it('SVG 片段：按白名单重建后画出来', () => {
    const w = mount(Icon, { props: { value: `<path d='M1 1L2 2'/>` } })
    expect(w.element.tagName.toLowerCase()).toBe('svg')
    expect(w.find('path').attributes('d')).toBe('M1 1L2 2')
    expect(readAdr).not.toHaveBeenCalled()
  })

  it('内置标识：查内置图元表', () => {
    const w = mount(Icon, { props: { value: 'folder' } })
    expect(w.find('path').attributes('d')).toContain('M22 19a2 2 0 0 1-2 2H4')
  })

  it('emoji：当文本画（后端可以只给 emoji，不要求每个插件都出 SVG）', () => {
    const w = mount(Icon, { props: { value: '💭' } })
    expect(w.find('svg').exists()).toBe(false)
    expect(w.find('.icon-emoji').text()).toBe('💭')
    expect(readAdr).not.toHaveBeenCalled()
  })

  it('非法 / 空值：什么都不画（由调用方决定兜底）', () => {
    for (const value of ['', '   ', 'agent', 'AI', undefined, null, 42]) {
      const w = mount(Icon, { props: { value } })
      expect(w.find('svg').exists(), String(value)).toBe(false)
      expect(w.find('.icon-emoji').exists(), String(value)).toBe(false)
    }
  })

  it('尺寸不写死：容器 class 直接落在根 svg 上，宽高由 CSS 定', () => {
    const w = mount(Icon, { props: { value: 'folder' }, attrs: { class: 'card-icon' } })
    expect(w.element.classList.contains('card-icon')).toBe(true)
    expect(w.attributes('width')).toBeUndefined()
    expect(w.attributes('height')).toBeUndefined()
    expect(w.attributes('viewBox')).toBe('0 0 24 24')
  })

  it('描边宽度可调（默认 2）', () => {
    expect(mount(Icon, { props: { value: 'folder' } }).attributes('stroke-width')).toBe('2')
    expect(
      mount(Icon, { props: { value: 'folder', strokeWidth: 2.4 } }).attributes('stroke-width'),
    ).toBe('2.4')
  })
})

describe('Icon — vap 异步取图', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    clearIconCache()
  })

  it('首帧不画，取回后补上', async () => {
    vi.mocked(readAdr).mockResolvedValue(content(REMOTE_SVG))

    const w = mount(Icon, { props: { value: REMOTE } })
    expect(w.find('svg').exists()).toBe(false)

    await flushPromises()
    expect(w.find('circle').attributes('r')).toBe('10')
    expect(readAdr).toHaveBeenCalledTimes(1)
  })

  it('地址连续变化：只有最后一次的结果算数（慢的那次不许覆盖新值）', async () => {
    // 用一个可变盒子而非裸 `let`：赋值发生在闭包里，`let` 会被 TS 收窄成 `never`。
    const gate: { release?: () => void } = {}
    vi.mocked(readAdr).mockImplementation((async (_reason: string, addr: string) => {
      if (addr === REMOTE) {
        await new Promise<void>((resolve) => {
          gate.release = resolve
        })
        return content(REMOTE_SVG)
      }
      return content(OTHER_SVG)
    }) as never)

    const w = mount(Icon, { props: { value: REMOTE } })
    await w.setProps({ value: OTHER })
    await flushPromises()
    expect(w.find('rect').attributes('width')).toBe('4')

    gate.release?.()
    await flushPromises()
    // 旧地址的结果晚到，但已经过期：不覆盖当前图
    expect(w.find('circle').exists()).toBe(false)
    expect(w.find('rect').attributes('width')).toBe('4')
  })

  it('取不到 / 内容非法 ⇒ 不画（不报错、不占位）', async () => {
    vi.mocked(readAdr).mockResolvedValue(null)
    const w = mount(Icon, { props: { value: REMOTE } })
    await flushPromises()
    expect(w.find('svg').exists()).toBe(false)

    vi.mocked(readAdr).mockResolvedValue(content('<script>alert(1)</script>'))
    const w2 = mount(Icon, { props: { value: OTHER } })
    await flushPromises()
    expect(w2.find('svg').exists()).toBe(false)
  })
})
