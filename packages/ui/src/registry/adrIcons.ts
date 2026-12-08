/**
 * VDFS 节点图标 —— 后端唯一来源，前端只做剪枝与渲染
 *
 * 图标的 owner 在后端：
 *
 * - 插件在 `PluginMeta.icon` 自报 SVG 图元内容，装配期投影到 `<根>/<插件>` 的
 *   `plugin_icon` 属性；
 * - provider 可以用 `AdrNode::with_icon()` 给挂载点以下的子区段 / 树节点自报
 *   `plugin_icon`。
 *
 * 前端**不维护任何「名字 / kind / ext → 图」字典**，也不提供任何注册入口。
 * 这是刻意的：过去前端登记表里的 `dir` / `agent` / `plugin_manager` 等键与后端
 * 节点语义重复，新增节点时只改前端、后端测试仍然全绿，用户看到的是整排同款
 * 文件夹图标。`iconForNode` 现在只认节点自述的 `plugin_icon`。
 *
 * 线路数据不被信任：`iconFromSvg` 用 `DOMParser` 按与后端一致的白名单剪枝重建后
 * 才进入 `innerHTML`。非法内容按「未声明」处理，调用方决定兜底。
 *
 * 动作按钮图标与详情字段图标仍在同文件末尾，但它们属于**机制语义名 → 纯 UI
 * 资产**的映射（后端只给语义名），与 VDFS 节点图标是两套机制。
 */

import { defineComponent, h, markRaw, type Component } from 'vue'

/**
 * 图标查找目标：唯一可呈现字段是后端声明的 SVG 图元内容。
 *
 * 带索引签名是因为调用方传的是**整个节点**（`AdrNode` 自带
 * `[attr: string]: unknown`）；只声明一个可选字段会让它变成「弱类型」，
 * TS 会以 `has no properties in common` 拒绝整个节点。
 */
export interface AdrIconTarget extends Record<string, unknown> {
  /** 后端声明的 SVG 图元内容（不是图标名） */
  plugin_icon?: unknown
}

/**
 * 取图标这件事的唯一实现（侧栏 / 列表卡片 / 任何按节点出图的地方都调它）。
 *
 * 只读 `plugin_icon`，不再按 `kind` / `name` / `config_type` 猜图。
 */
export function iconForNode(node: AdrIconTarget): Component | undefined {
  return iconFromSvg(node.plugin_icon)
}

// ============ 动作图标（DetailAction icon/id → SVG path，纯 UI 映射） ============

const ACTION_ICONS: Record<string, string> = {
  save:
    '<path d="M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2z"/><polyline points="17 21 17 13 7 13 7 21"/><polyline points="7 3 7 8 15 8"/>',
  'save-skip':
    '<path d="M19.69 14a6.9 6.9 0 0 0 .31-2V5l-8-3-8 3v6c0 5.55 3.84 10.74 9 12 2.43-.61 5.91-4.02 5.91-4"/><line x1="1" y1="1" x2="23" y2="23"/>',
  test: '<polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/>',
  delete:
    '<polyline points="3 6 5 6 21 6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>',
  'vdfs.delete':
    '<polyline points="3 6 5 6 21 6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>',
  'set-default':
    '<polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2"/>',
  // 两个纯导航动作：去定义页 / 去状态页。图标只是 UI 资产，不解释业务。
  edit: '<path d="M12 20h9"/><path d="M16.5 3.5a2.121 2.121 0 1 1 3 3L7 19l-4 1 1-4 12.5-12.5z"/>',
  status: '<path d="M4 19V10M10 19V5M16 19v-7M22 19H2"/>',
  // 语义是「往下钻一层」，与左上角返回键（左向 chevron）是一对逆操作。
  'open-container':
    '<circle cx="12" cy="12" r="9"/><polyline points="10.5 8.5 14 12 10.5 15.5"/>',
}

/** 动作图标 SVG path（icon 名优先于动作 id；无映射返回 undefined → 文字按钮） */
export function getActionIcon(action: { icon?: string; id: string }): string | undefined {
  return (action.icon && ACTION_ICONS[action.icon]) || ACTION_ICONS[action.id]
}

// ============ 详情字段图标（emoji 映射，纯 UI 资产） ============

/** 字段图标名 → 视觉（emoji）；未登记回落默认图标 */
const FIELD_ICONS: Record<string, string> = {
  folder: '📁',
  subagent: '🎭',
  model: '🧠',
  risk: '🎯',
  'run-mode': '💬',
  heartbeat: '⏰',
  play: '▶',
}

export const DEFAULT_FIELD_ICON = '⚙'

export function fieldIcon(name?: string): string {
  if (!name) return DEFAULT_FIELD_ICON
  return FIELD_ICONS[name] ?? DEFAULT_FIELD_ICON
}

// ============ SVG 图元内容 → 组件 ============

/** 用 SVG path 构造轻量图标组件（feather 风格线条图标） */
function svgIcon(inner: string): Component {
  return markRaw(
    defineComponent({
      name: 'AdrSvgIcon',
      render() {
        return h('svg', {
          viewBox: '0 0 24 24',
          // 尺寸交给容器 CSS：同一张图会同时出现在侧栏与列表卡片里。
          fill: 'none',
          stroke: 'currentColor',
          'stroke-width': 2,
          'stroke-linecap': 'round',
          'stroke-linejoin': 'round',
          innerHTML: inner,
        })
      },
    })
  )
}

const svgComponentCache = new Map<string, Component>()

/**
 * 把插件自报的 SVG 图元内容变成图标组件（**内容即图标**，无名字字典）。
 *
 * 解析失败、环境不支持或内容非法均返回 `undefined`；`iconForNode` 据此按未声明
 * 处理。规范串缓存复用，避免同一图标反复建组件。
 */
export function iconFromSvg(value: unknown): Component | undefined {
  if (typeof value !== 'string' || !value.trim().startsWith('<')) return undefined
  const normalized = normalizePluginSvg(value)
  if (!normalized) return undefined
  let comp = svgComponentCache.get(normalized)
  if (!comp) {
    comp = svgIcon(normalized)
    svgComponentCache.set(normalized, comp)
  }
  return comp
}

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

function normalizePluginSvg(value: string): string | undefined {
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
