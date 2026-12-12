/**
 * 图标字符串的**语法**与**渲染前剪枝** —— 全前端唯一实现
 *
 * 一个图标就是一个字符串，只有三种合法形态（判据见 {@link parseIcon}）：
 *
 * | 形态 | 长相 | 谁产出 | 解析 |
 * |---|---|---|---|
 * | `svg` | `<path d="…"/>` 这类 SVG 图元片段 | 插件 / 节点 / 字段 / 动作自报 | 白名单剪枝后直接画 |
 * | `vap` | `vap` 方案地址 `<插件>/<路径>.svg` | 同上（图标作为 VDFS 资源文件） | 经 {@link resolveIcon} 取回文件内容再剪枝 |
 * | `emoji` | `💭` / `🗜` / `⚠` | 同上（emoji 是合法图标） | 原样当文本画 |
 * | `builtin` | `folder` / `trash` / `check` | **前端机制件自己**（无字段可自报的 chrome） | 查 {@link ICON_GLYPHS} |
 *
 * ## 业务图标不许写成 `builtin`
 *
 * 内置标识表是**通用 UI 图元**（文件夹 / 垃圾桶 / 对勾），不是「业务 → 图」的
 * 字典：它的键是图形的名字，不是插件名、资源类型或动作 id。业务图标一律由下发它的
 * 插件在 `icon` 字段里给（`svg` / `vap` / emoji 都行），前端只画不认。这条边界是
 * 刻意的——过去前端维护过 `kind / 动作 id / 字段名 → 图` 的字典，新增资源只改前端、
 * 后端测试仍全绿，用户看到的是整排同款图标。
 *
 * ## 线路数据不被信任
 *
 * `svg` 形态来自后端，仍按与后端同一套白名单重建：只允许
 * `path / circle / ellipse / rect / line / polyline / polygon` 及逐标签几何属性，
 * 拒绝外壳、命名空间、文本、注释、CDATA、DOCTYPE、事件 / 引用 / 样式属性。
 * 输入上限 16KiB、64 个元素、深度 4。`vap` 形态取回的文件内容走同一条剪枝。
 *
 * 非法值一律按「没有图标」处理——调用方决定兜底，本模块不猜。
 */

import { ICON_GLYPHS } from './glyphs'

/** 图标字符串的合法形态 */
export type IconForm = 'svg' | 'vap' | 'emoji' | 'builtin'

/** `parseIcon` 的结果：形态 + 规范化后的原文 */
export interface ParsedIcon {
  form: IconForm
  /** 形态对应的内容：`svg` 是**剪枝后**的片段，`builtin` 是标识，`vap` 是地址 */
  text: string
}

/**
 * 方案前缀（与后端 `kernel::vdfs::path::VAP_SCHEME` 同一字面量）。
 *
 * 全前端**只有这一处**写它：判形态、拼地址、测试夹具都从这里取。方案根是平台
 * 协议常量，散落成字面量后「改个根」就会变成全仓手术（判据 S-010）。
 */
// grep-audit-allow S-010: 后端 VAP_SCHEME 的前端镜像，全前端唯一的方案字面量
export const ICON_VAP_PREFIX = 'vap://'

/** 内置标识的形状：小写开头、只含小写字母 / 数字 / 连字符 */
const BUILTIN_ID_RE = /^[a-z][a-z0-9-]*$/

/**
 * emoji（含变体选择符 / ZWJ 组合 / 键帽 / 区域旗帜）。
 *
 * 只认**表情符号**，不认任意短文本：`AI` / `agent` 这类词若也当图标画，就会把
 * 「后端漏了图标」伪装成「这里有一个图标」，而漏的那一处永远不会被发现。
 */
const EMOJI_RE =
  /^(?:\p{Extended_Pictographic}|\p{Regional_Indicator}|\uFE0F|\u200D|\u20E3)+$/u

/**
 * 解析图标字符串；非法 / 空 / 未知形态 → `null`。
 *
 * 四种形态的判据互不重叠：先看首字符 `<`（SVG 片段），再看方案前缀（{@link ICON_VAP_PREFIX}），
 * 然后认内置标识（必须登记过），最后认 emoji——因此一个恰好叫 `vap` 的内置标识
 * 不会被地址语法抢走，一个单词也不会被当成 emoji。
 */
export function parseIcon(value: unknown): ParsedIcon | null {
  if (typeof value !== 'string') return null
  const raw = value.trim()
  if (!raw) return null
  if (raw.startsWith('<')) {
    const svg = normalizeSvg(raw)
    return svg ? { form: 'svg', text: svg } : null
  }
  if (raw.toLowerCase().startsWith(ICON_VAP_PREFIX)) {
    const addr = normalizeVapAddress(raw)
    return addr ? { form: 'vap', text: addr } : null
  }
  if (BUILTIN_ID_RE.test(raw) && raw in ICON_GLYPHS) return { form: 'builtin', text: raw }
  if (EMOJI_RE.test(raw)) return { form: 'emoji', text: raw }
  return null
}

/**
 * 校验并取回**图标字符串本身**（不解析图形）。
 *
 * 给「只搬运、不渲染」的消费方用（侧栏 / 卡片把节点自报的图标转交给渲染件）：
 * 它们只关心「这是不是一个图标」，不该把字符串拆开。
 */
export function iconValueOf(value: unknown): string | undefined {
  return parseIcon(value) ? (value as string).trim() : undefined
}

/**
 * **同步**解析成可直接画的 SVG 图元片段。
 *
 * `svg` / `builtin` 在这里就有答案；`vap` 需要一次资源读，同步面给不出，
 * 返回 `undefined`——渲染件改用 {@link resolveIcon}。
 */
export function iconSvgOf(value: unknown): string | undefined {
  const parsed = parseIcon(value)
  if (!parsed) return undefined
  if (parsed.form === 'svg') return parsed.text
  if (parsed.form === 'builtin') return ICON_GLYPHS[parsed.text]
  return undefined
}

/** 是否为「按文本画」的 emoji 图标 */
export function isEmojiIcon(value: unknown): boolean {
  return parseIcon(value)?.form === 'emoji'
}

/** 是否为需要异步取图的 `vap` 图标 */
export function isRemoteIcon(value: unknown): boolean {
  return parseIcon(value)?.form === 'vap'
}

/** `vap` 地址的最小校验：有插件段、无空段、无 `..`、无空白 */
function normalizeVapAddress(raw: string): string | undefined {
  const addr = raw.trim()
  if (!addr.toLowerCase().startsWith(ICON_VAP_PREFIX)) return undefined
  const rest = addr.slice(ICON_VAP_PREFIX.length)
  if (!rest || /\s/.test(addr)) return undefined
  const segments = rest.split('/')
  if (segments.some((s) => s === '' || s === '.' || s === '..')) return undefined
  return addr
}

// ==================== SVG 片段白名单剪枝 ====================

const SVG_ICON_MAX_BYTES = 16 * 1024
const SVG_ICON_MAX_ELEMENTS = 64
const SVG_ICON_MAX_DEPTH = 4
const SVG_SHAPE_ATTRIBUTES: Readonly<Record<string, readonly string[]>> = {
  path: ['d'],
  circle: ['cx', 'cy', 'r'],
  ellipse: ['cx', 'cy', 'rx', 'ry'],
  rect: ['x', 'y', 'width', 'height', 'rx', 'ry'],
  line: ['x1', 'y1', 'x2', 'y2'],
  polyline: ['points'],
  polygon: ['points'],
}

function escapeSvgAttribute(value: string): string {
  const escaped: Record<string, string> = {
    '&': '&amp;',
    '<': '&lt;',
    '>': '&gt;',
    '"': '&quot;',
    "'": '&apos;',
  }
  return value.replace(/[&<>"']/g, (char) => escaped[char] ?? char)
}

function hasDuplicateSvgAttributes(value: string): boolean {
  const startTag = /<([A-Za-z_][\w:.-]*)((?:[^<>"']|"[^"]*"|'[^']*')*)>/g
  for (const tag of value.matchAll(startTag)) {
    const seen = new Set<string>()
    const attribute = /([^\s=/>]+)(?:\s*=\s*(?:"[^"]*"|'[^']*'))?/g
    for (const attr of (tag[2] ?? '').matchAll(attribute)) {
      const name = attr[1]
      if (!name) continue
      if (seen.has(name)) return true
      seen.add(name)
    }
  }
  return false
}

function pruneSvgChildren(
  parent: Element,
  depth: number,
  state: { elements: number },
): string | null {
  let out = ''
  for (const node of Array.from(parent.childNodes)) {
    if (node.nodeType === 3) {
      if (!/^[\t\n\r ]*$/.test(node.textContent ?? '')) return null
      continue
    }
    if (node.nodeType !== 1 || depth > SVG_ICON_MAX_DEPTH) return null
    const element = node as Element
    const tag = element.tagName
    const allowed = SVG_SHAPE_ATTRIBUTES[tag]
    if (!allowed || tag.includes(':') || element.namespaceURI !== null) return null

    state.elements += 1
    if (state.elements > SVG_ICON_MAX_ELEMENTS) return null
    const attrs = Array.from(element.attributes)
    if (attrs.length > allowed.length) return null
    const seen = new Set<string>()
    for (const attr of attrs) {
      if (
        attr.namespaceURI !== null ||
        attr.name.includes(':') ||
        !allowed.includes(attr.name) ||
        seen.has(attr.name)
      ) {
        return null
      }
      seen.add(attr.name)
    }

    out += `<${tag}`
    for (const name of allowed) {
      if (!seen.has(name)) continue
      out += ` ${name}="${escapeSvgAttribute(element.getAttribute(name) ?? '')}"`
    }
    const children = pruneSvgChildren(element, depth + 1, state)
    if (children === null) return null
    out += children ? `>${children}</${tag}>` : '/>'
  }
  return out
}

/**
 * 严格剪枝一段 SVG **图元片段**（不是完整 `<svg>` 文档），输出固定属性顺序的规范串。
 *
 * 非法、环境不支持 `DOMParser`、超限一律 `undefined`。同一语义的两种写法
 * （属性顺序 / 引号 / 空白不同）在这里收敛成同一个串——组件缓存因此按内容命中。
 */
export function normalizeSvg(value: string): string | undefined {
  if (
    typeof DOMParser === 'undefined' ||
    typeof TextEncoder === 'undefined' ||
    value.length > SVG_ICON_MAX_BYTES ||
    hasDuplicateSvgAttributes(value) ||
    new TextEncoder().encode(value).byteLength > SVG_ICON_MAX_BYTES
  ) {
    return undefined
  }
  try {
    const doc = new DOMParser().parseFromString(`<svg>${value}</svg>`, 'image/svg+xml')
    if (doc.getElementsByTagName('parsererror').length > 0) return undefined
    const root = doc.documentElement
    if (root.tagName !== 'svg' || root.attributes.length > 0) return undefined
    return pruneSvgChildren(root, 1, { elements: 0 }) || undefined
  } catch {
    return undefined
  }
}
