// @vitest-environment happy-dom
/**
 * 图标字符串语法与剪枝 —— 四形态判定 / 白名单重建 / 业务图标不许走内置标识
 *
 * 这里锁的是**机制边界**，不是某张图长什么样：
 * 1. 一个字符串只有四种合法形态，其余一律按「没有图标」处理；
 * 2. SVG 片段来自线路，必须按白名单重建后才能进 `innerHTML`；
 * 3. 内置标识表里**没有业务词**——后端自报 `agent` / `model` 这类名字不该被
 *    前端字典接住（那正是「前端零业务知识」被破坏的样子）；
 * 4. emoji 是**合法图标**（后端可以只给 emoji），但不是「任意短文本」——否则
 *    「后端漏了图标」会被伪装成「这里有一个图标」。
 */
import { describe, expect, it, vi } from 'vitest'
import {
  ICON_GLYPHS,
  ICON_VAP_PREFIX,
  iconSvgOf,
  iconValueOf,
  isEmojiIcon,
  isRemoteIcon,
  normalizeSvg,
  parseIcon,
} from '../index'

const PATH_A = '<path d="M1 1L9 9"/>'
/** 方案前缀只有一处字面量（`icons/spec`），夹具同样经常量拼——不写第二份根名。 */
const VAP_ADDR = `${ICON_VAP_PREFIX}model/icon.svg`

describe('parseIcon：四形态判定', () => {
  it('SVG 片段 → svg，且已规范化', () => {
    const parsed = parseIcon(`  <rect x='1' y='2' width="4" height="5"/>  `)
    expect(parsed).toEqual({ form: 'svg', text: '<rect x="1" y="2" width="4" height="5"/>' })
  })

  it('vap 地址 → vap（保留原文，大小写不敏感地识别方案前缀）', () => {
    expect(parseIcon(VAP_ADDR)).toEqual({ form: 'vap', text: VAP_ADDR })
    expect(parseIcon(VAP_ADDR.toUpperCase())?.form).toBe('vap')
  })

  it('已登记的内置标识 → builtin', () => {
    expect(parseIcon('folder')).toEqual({ form: 'builtin', text: 'folder' })
    expect(parseIcon('trash')?.form).toBe('builtin')
  })

  it('emoji → emoji（后端可以只给 emoji，含变体选择符与 ZWJ 组合）', () => {
    expect(parseIcon('💭')).toEqual({ form: 'emoji', text: '💭' })
    expect(parseIcon('🗜')).toEqual({ form: 'emoji', text: '🗜' })
    expect(parseIcon('🧠')?.form).toBe('emoji')
    // ZWJ 组合（👨‍💻）与带变体选择符的符号（⚠️）
    expect(parseIcon('👨‍💻')?.form).toBe('emoji')
    expect(parseIcon('⚠️')?.form).toBe('emoji')
    expect(isEmojiIcon('⏰')).toBe(true)
  })

  it('未登记 / 非法值 → null（不猜、不兜底成某个图形）', () => {
    expect(parseIcon('')).toBeNull()
    expect(parseIcon('   ')).toBeNull()
    expect(parseIcon(undefined)).toBeNull()
    expect(parseIcon(42)).toBeNull()
    // 后端旧词（没有图元、也不是 emoji）：宁可没有图标，也不猜一个图形
    expect(parseIcon('agent')).toBeNull()
    expect(parseIcon('judge.intent')).toBeNull()
    expect(parseIcon('save-skip')).toBeNull()
    // 普通短文本不是 emoji——否则「漏了图标」永远发现不了
    expect(parseIcon('AI')).toBeNull()
    expect(parseIcon('↳')).toBeNull()
    expect(parseIcon('⋯')).toBeNull()
  })

  it('vap 地址的形状校验：空段 / `..` / 空白一律拒绝', () => {
    expect(parseIcon(ICON_VAP_PREFIX)).toBeNull()
    expect(parseIcon(`${ICON_VAP_PREFIX}/icon.svg`)).toBeNull()
    expect(parseIcon(`${ICON_VAP_PREFIX}model//icon.svg`)).toBeNull()
    expect(parseIcon(`${ICON_VAP_PREFIX}model/../icon.svg`)).toBeNull()
    expect(parseIcon(`${VAP_ADDR} `)).not.toBeNull()
    expect(parseIcon(`${ICON_VAP_PREFIX}model/a b.svg`)).toBeNull()
  })
})

describe('iconValueOf：只校验、不拆解', () => {
  it('合法图标原样返回（去首尾空白）', () => {
    expect(iconValueOf(`  ${PATH_A} `)).toBe(PATH_A)
    expect(iconValueOf(VAP_ADDR)).toBe(VAP_ADDR)
    expect(iconValueOf('folder')).toBe('folder')
    expect(iconValueOf('📁')).toBe('📁')
  })

  it('非法值 → undefined（调用方据此不画图标）', () => {
    expect(iconValueOf('agent')).toBeUndefined()
    expect(iconValueOf(null)).toBeUndefined()
    expect(iconValueOf('')).toBeUndefined()
  })
})

describe('iconSvgOf：同步可得的两种形态', () => {
  it('svg / builtin 直接给片段，vap / emoji 给 undefined（前者要异步取，后者按文本画）', () => {
    expect(iconSvgOf(PATH_A)).toBe(PATH_A)
    expect(iconSvgOf('folder')).toBe(ICON_GLYPHS.folder)
    expect(iconSvgOf(VAP_ADDR)).toBeUndefined()
    expect(iconSvgOf('💭')).toBeUndefined()
  })

  it('同一语义的不同写法收敛成同一串（缓存按内容命中）', () => {
    const raw = `<rect ry='2' x='1' width = "4" height="5" rx = '3' y='2' /> <path d='M1 &amp; 2'/>`
    const canonical = '<rect x="1" y="2" width="4" height="5" rx="3" ry="2"/><path d="M1 &amp; 2"/>'
    expect(iconSvgOf(raw)).toBe(canonical)
  })

  it('isRemoteIcon 只对 vap 为真', () => {
    expect(isRemoteIcon(`${ICON_VAP_PREFIX}a/b.svg`)).toBe(true)
    expect(isRemoteIcon(PATH_A)).toBe(false)
    expect(isRemoteIcon('folder')).toBe(false)
    expect(isRemoteIcon('💭')).toBe(false)
    expect(isRemoteIcon('agent')).toBe(false)
  })
})

describe('normalizeSvg：线路数据按白名单剪枝', () => {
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
    expect(normalizeSvg(svg)).toBeUndefined()
    expect(iconSvgOf(svg)).toBeUndefined()
  })

  it('拒绝超过 16KiB、64 个元素或深度 4 的片段', () => {
    expect(normalizeSvg(`<path d="${'x'.repeat(16 * 1024)}"/>`)).toBeUndefined()
    expect(normalizeSvg(`<path d="${'é'.repeat(9000)}"/>`)).toBeUndefined()
    expect(normalizeSvg('<circle cx="1" cy="1" r="1"/>'.repeat(65))).toBeUndefined()
    expect(
      normalizeSvg('<path><circle><rect><line><polyline><polygon/></polyline></line></rect></circle></path>'),
    ).toBeUndefined()
    expect(normalizeSvg('<circle cx="1" cy="1" r="1"/>'.repeat(64))).toBeTruthy()
  })

  it('DOMParser 不可用时按未声明处理', () => {
    vi.stubGlobal('DOMParser', undefined)
    try {
      expect(normalizeSvg(PATH_A)).toBeUndefined()
      expect(iconSvgOf(PATH_A)).toBeUndefined()
    } finally {
      vi.unstubAllGlobals()
    }
  })
})

describe('内置图元表：只有通用 UI 词汇', () => {
  it('每个值都是合法图元片段', () => {
    for (const [id, svg] of Object.entries(ICON_GLYPHS)) {
      expect(normalizeSvg(svg), id).toBeTruthy()
    }
  })

  it('键是图形名，不是业务坐标（插件名 / 资源类型 / 动作 id）', () => {
    // 这些名字过去住在前端的「名字 → 图」字典里，正是本机制要消灭的东西。
    for (const business of [
      'agent',
      'model',
      'heartbeat',
      'sandbox',
      'save-skip',
      'set-default',
      'open-container',
      'vdfs.delete',
    ]) {
      expect(ICON_GLYPHS[business], business).toBeUndefined()
    }
  })

  it('表是**小**的：只有机制件自用的图元，不给业务留位置', () => {
    // 数量本身就是判据——这张表长起来的时候，就是有人又把业务图标塞回前端了。
    expect(Object.keys(ICON_GLYPHS).sort()).toEqual([
      'check',
      'folder',
      'gear',
      'info',
      'trash',
      'warning',
      'x',
    ])
  })
})
