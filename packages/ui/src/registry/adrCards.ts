/**
 * VDFS 列表卡片呈现注册表 —— 「节点 → 状态点 / 状态文案 / 徽标 / 标签 / 图标」
 * 的**唯一来源**（前端纯 UI 映射）
 *
 * 动机：这五条映射原先内联在 `components/adr/AdrWorkbench.vue` 里，各自带一段
 * 「不许这么改」的注释（徽标只给目录、状态文案不泄漏后端枚举、不渲染机制字段…）。
 * 注释钉不住回归——它们既不在能直接测的地方，也随组件一起膨胀。搬到这里之后：
 * 规则与规则的实现在同一处，且可单测（见 `registry/__tests__/adrCards.spec.ts`）。
 *
 * ## 分层（与 registry/adrTypes.ts 同一套）
 *
 * - **数据/能力**（存在、访问位、顺序、类型清单）一律来自后端，**不在本模块**；
 * - **机制映射**（`ext` → 渲染器）在 `adrTypes.ts`，**不在本模块**；
 * - **图标**不是映射：节点自报的 `plugin_icon` 是**图标字符串**，本模块只做
 *   「这是不是一个图标」的校验（`icons.iconValueOf`），图形怎么解析归 `icons/`；
 * - 本模块只做最后一跳：**节点 → 卡片上那几个可见元素取什么值**。
 *
 * ## 三条不许回退的约定
 *
 * 1. **徽标只给目录**（子项数）。文件的 `ext` 是**渲染器键**（`form` / `agent`），
 *    属机制细节，不该出现在给用户看的列表里。
 * 2. **状态文案只做文案映射**：后端 `status` 枚举（working / active / …）直接当
 *    tooltip 就是把机制词摆给用户看；未知取值返回**空串**——宁可不提示，
 *    也不要把后端枚举漏出去。文案不参与任何判据（能力判据只认访问位）。
 * 3. **不渲染机制级字段**：访问位（`w` = 可写）是能力判据，决定「能不能保存 /
 *    删除 / 新建」，不是给用户看的标签；`ext` / `path` / `kind` 同理。
 *
 * 规范：../../../../docs/003-design/010-ADR前端页面规范.md · ../../../../docs/003-design/009-VDFS规范.md
 */

import { isAdrDir, type AdrNode } from '@/schemas/adr'
import { formatDateTime, relativeTime } from '@/utils/time'
import { iconValueOf } from '@/icons'

/** 卡片状态点取值（与 `AdrCard` 的 `status` prop 同域） */
export type CardStatus = 'active' | 'working' | 'disabled' | 'warning' | 'error' | 'muted'

/** 卡片标签（`AdrCard` 的 `tags` 元素） */
export interface CardTag {
  label: string
  kind?: 'muted' | 'primary'
  /** 可选原生 tooltip；相对时间标签用它补齐绝对时间 */
  title?: string
}

/**
 * 节点 `status` → 状态点取值。
 *
 * 后端取值是开放枚举（后续可加），故未知一律回落 `muted`（画一个灰点），
 * 而不是不画点——「有状态但认不出」与「没有状态」是两件事：
 * 后者由 `showStatus`（节点 `status` 为空串）单独表达。
 *
 * `failed` 与 `error` **同一个颜色**是刻意的：点只表达「出问题了」这一档，
 * 而「哪一种问题」（会话的一轮以错误结束 / 插件装配失败）由文案与节点描述承担——
 * 把它们挤进颜色里，就等于把两种互不相干的判据绑在一个只有六档的视觉通道上。
 */
const STATUS_OF: Record<string, CardStatus> = {
  working: 'working',
  active: 'active',
  disabled: 'disabled',
  failed: 'error',
  error: 'error',
  warning: 'warning',
}

/**
 * 状态点的 hover 提示（纯 UI 文案）。
 *
 * ⚠️ 未知取值返回**空串**：宁可不显示提示，也不要把后端枚举漏出去。
 * 颜色语义由 `cardStatusOf` 决定，文案不参与任何判据。
 */
const STATUS_TEXT: Record<string, string> = {
  working: '进行中',
  active: '就绪',
  disabled: '已停用',
  failed: '失败',
  error: '出错',
  warning: '需注意',
}

export function cardStatusOf(n: AdrNode): CardStatus {
  return STATUS_OF[n.status] ?? 'muted'
}

export function cardStatusTextOf(n: AdrNode): string {
  return STATUS_TEXT[n.status] ?? ''
}

/**
 * 徽标：**只有目录**给（子项数），文件一律不给。
 *
 * `children` 缺省（后端没给子项数）时也不给——不给徽标好过给出一个错的 `0`。
 */
export function cardBadgeOf(n: AdrNode): string | undefined {
  if (!isAdrDir(n)) return undefined
  return typeof n.children === 'number' ? String(n.children) : undefined
}

/**
 * 标签：后端声明的类型特有标签（`meta_tags`，VDFS 只透传）+ 相对时间。
 *
 * `meta_tags` 是后端决定的语义（会话的工作目录名 / 消息数之类），前端原样渲染、
 * 不加解释；非字符串与空串一律丢弃（脏数据不该变成空白小方块）。
 */
export function cardTagsOf(n: AdrNode, now = Date.now()): CardTag[] {
  const out: CardTag[] = []
  const tags = n.meta_tags
  if (Array.isArray(tags)) {
    for (const label of tags) {
      if (typeof label === 'string' && label) out.push({ label, kind: 'muted' })
    }
  }
  const t = relativeTime(n.updated_at, now)
  if (t) out.push({ label: t, kind: 'muted', title: `更新于 ${formatDateTime(n.updated_at)}` })
  return out
}

/**
 * 图标：读节点自报的 `plugin_icon`，只校验不解析。
 *
 * 返回的是**图标字符串**（SVG 片段 / `vap` 地址），交给 `<Icon>` 去画。
 * 卡片与左栏取同一个来源、同一个校验，因此同一种资源在两处不会长出不同的图
 * ——过去两处各写一遍「项级 → kind → 名字」，漏改一处就退化成整排同款文件夹。
 *
 * 非法 / 未声明 → `undefined`，由 `AdrCard` 决定此时不画图标。
 */
export function cardIconOf(n: AdrNode): string | undefined {
  return iconValueOf(n.plugin_icon)
}
