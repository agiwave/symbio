// @vitest-environment happy-dom
/**
 * VDFS 节点图标：后端是唯一 owner，前端只剪枝 / 渲染。
 *
 * 这份用例刻意不再出现 `registerVdfsIcon`：前端一旦重新持有「名字 → 图」字典，
 * 后端节点语义变化就不会反映到界面上，而单测仍可能全绿。
 */
import { describe, expect, it, vi } from 'vitest'
import { getActionIcon, iconForNode, iconFromSvg } from '../vdfsIcons'

const PATH_A = '<path d="M1 1L9 9"/>'
const PATH_B = '<circle cx="12" cy="12" r="10"/>'

describe('iconForNode（只读后端 plugin_icon）', () => {
  it('没有 plugin_icon ⇒ undefined（由调用方决定兜底）', () => {
    expect(iconForNode({})).toBeUndefined()
    expect(iconForNode({ plugin_icon: '' })).toBeUndefined()
    expect(iconForNode({ plugin_icon: 42 })).toBeUndefined()
    expect(iconForNode({ plugin_icon: 'session' })).toBeUndefined()
  })

  it('SVG 内容即图标；不同节点声明得到不同组件', () => {
    const a = iconForNode({ plugin_icon: PATH_A })
    const b = iconForNode({ plugin_icon: PATH_B })
    expect(a).toBeTruthy()
    expect(b).toBeTruthy()
    expect(a).not.toBe(b)
    expect(a).toBe(iconFromSvg(PATH_A))
  })

  it('同一串 SVG 复用组件实例', () => {
    expect(iconFromSvg(PATH_A)).toBe(iconFromSvg(PATH_A))
  })

  it('多个插件各报不同 SVG ⇒ 左栏不会整排退化成同一张图', () => {
    const svgs = [PATH_A, PATH_B, '<rect x="1" y="1" width="8" height="8"/>']
    const icons = svgs.map((svg) => iconForNode({ plugin_icon: svg }))
    expect(icons.every(Boolean)).toBe(true)
    expect(new Set(icons).size).toBe(svgs.length)
  })
})

describe('iconFromSvg（线路数据按白名单剪枝）', () => {
  it('非字符串 / 空串按未声明处理', () => {
    expect(iconFromSvg(42)).toBeUndefined()
    expect(iconFromSvg('')).toBeUndefined()
    expect(iconFromSvg('   ')).toBeUndefined()
    expect(iconFromSvg(undefined)).toBeUndefined()
  })

  it('合法片段按白名单顺序与 XML 转义重建后缓存', () => {
    const raw = `<rect ry='2' x='1' width = "4" height="5" rx = '3' y='2' /> <path d='M1 &amp; 2'/>`
    const canonical = '<rect x="1" y="2" width="4" height="5" rx="3" ry="2"/><path d="M1 &amp; 2"/>'
    expect(iconFromSvg(raw)).toBe(iconFromSvg(canonical))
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
})

describe('getActionIcon（动作语义名 → 纯 UI 图标）', () => {
  it('语义动作 id 自带默认图标', () => {
    for (const id of ['save', 'test', 'delete', 'set-default', 'open-container']) {
      expect(getActionIcon({ id })).toBeTruthy()
    }
  })

  it('icon 名优先于动作 id', () => {
    expect(getActionIcon({ id: 'save', icon: 'save-skip' })).toBe(getActionIcon({ id: 'save-skip' }))
  })

  it('无映射 → undefined（渲染器回落为文字按钮）', () => {
    expect(getActionIcon({ id: 'whatever' })).toBeUndefined()
    expect(getActionIcon({ id: 'whatever', icon: 'nope' })).toBeUndefined()
  })
})
