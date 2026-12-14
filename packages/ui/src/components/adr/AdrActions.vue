<!--
  AdrActions — 节点动作按钮统一渲染件（机制内置，唯一实现）

  机制约定（§2.3 统一动作区）：动作 = 图标优先（图标按钮 + tooltip 显示
  动作名 / 进行中文案），**动作没带图标**时回落为文字按钮；同一行内图标与
  文字按钮共用同一套骨架样式，保持与自定义详情页动作区（如聊天头部
  .header-btn）同构的简洁形态。

  图标从哪来：`DetailAction.icon` 是**图标字符串**（SVG 片段 / `vap` 地址 /
  emoji / 通用图元标识），本组件只把它交给 `<Icon>`，不判断形态、不拼 SVG。
  动作**没带** `icon` 就退回文字按钮——组件里没有任何「动作 id → 图」的字典，
  那正是本机制要消灭的第二处真相。

  消费方（全部在详情页内部渲染，页面不得另加外框）：
  - DetailForm（定义驱动）；
  - 自定义渲染器（文本 / 只读 / 智能体：读节点自述的 `schema.actions`）。

  busy / disabled 为与 actions 等长的标记数组（按索引对齐，允许同 id
  多动作各自具备进行中/禁用状态）。忙态由调用方**精确到 id** 给出
  （`busyActionId`），不牵连同排其他按钮。

  ## 「进入下一级」的位置与形态

  `open-container`（进入节点同名目录）是**导航**，不是对资源的操作：访问层在
  `schema.client_action_effects` 里把它标成纯前端动作（`open`），前端直接打开
  地址页，不产生后端往返。这里只负责视觉上把它与操作按钮分开（`is-next-level`
  拉开间距）；「进入」那个图标由后端在动作定义里给——所有渲染器共用，无需各自处理。
-->
<template>
  <template v-for="(a, i) in actions" :key="a.id + ':' + i">
    <span v-if="a.style === 'divider'" class="ea-divider" />
    <button
      v-else
      type="button"
      class="ea-btn"
      :class="[a.style, { 'is-text': !iconOf(a), 'is-next-level': isNextLevel(a) }]"
      :title="tooltip(a, i)"
      :aria-label="tooltip(a, i)"
      :disabled="isDisabled(i)"
      @click="$emit('run', a)"
    >
      <!-- 图标按钮：tooltip = 动作名（进行中显示 busy_label）。
           主要 / 危险动作再补一个文字标签（见 showLabel）——图标猜不出「保存」
           还是「还原」，而这两个是全页最常用、误点代价最大的两个。 -->
      <Icon v-if="iconOf(a)" class="ea-icon" :value="iconOf(a)" />
      <span v-if="showLabel(a)" class="ea-label">{{ label(a, i) }}</span>
      <template v-if="!iconOf(a)">{{ label(a, i) }}</template>
    </button>
  </template>
</template>

<script setup lang="ts">
import type { DetailAction } from '@/schemas/adr'
import { DETAIL_ACTION_OPEN_CONTAINER } from '@/schemas/adr'
import Icon from '@/components/common/Icon.vue'
import { iconValueOf } from '@/icons'

const props = defineProps<{
  /** 动作清单（调用方完成条件求值 / 排序 / 注入合并） */
  actions: DetailAction[]
  /** 进行中标记（按索引对齐；进行中显示 busy_label 并禁用） */
  busy?: boolean[]
  /** 禁用标记（按索引对齐） */
  disabled?: boolean[]
}>()

defineEmits<{ (e: 'run', action: DetailAction): void }>()

/**
 * 本组件根节点是**多根片段**（每个动作一个按钮，另有分隔符），因此 Vue 无法把
 * 外部传入的 `class` / 属性自动合并到某个根元素上——它会报一条
 * `Extraneous non-props attributes (class) were passed to component ...` 的警告，
 * 并把那个 class 丢掉。消费方若需要在外层留一个盒子（如 `ChatMainPanel` 的
 * `.header-actions` 分隔线），请自己套一层 `<div>`，不要把 class 传进来。
 */
defineOptions({ inheritAttrs: false })

/**
 * 「进入下一级」类动作：与「对资源做点什么」的按钮之间隔开一段距离。
 *
 * 位置由 `mergeDetailActions` 保证（恒在最右），这里只负责视觉上把它摘出来——
 * 相邻 0.4rem 的间距会让「进入」读成又一个操作按钮，拉开到 0.75rem 才像导航件。
 */
function isNextLevel(a: DetailAction): boolean {
  return a.id === DETAIL_ACTION_OPEN_CONTAINER
}

/**
 * 是否在图标之外再显示文字。
 *
 * 只给**主要**与**危险**两种语义：动作区的原则仍是图标优先（一长排文字按钮
 * 会把详情头部撑满），但「保存 / 删除」这类高频且不可猜测的动作，图标不足以
 * 让人在点之前确认。其余动作保持纯图标 + tooltip。
 */
/**
 * 这个动作的图标串。
 *
 * **只**取动作自报的 `icon`。动作 id 是契约键（`save` / `delete` /
 * `open-container` …），它不描述图形；过去这里在 id 上查一次「名字 → 图」的
 * 兼容层，结果是新增动作只要忘了声明图标，用户就会看到一排同款图形。现在缺图标
 * 就是文字按钮（见文件头的机制约定），缺口会自己显形。
 */
function iconOf(a: DetailAction): string | undefined {
  return iconValueOf(a.icon)
}

function showLabel(a: DetailAction): boolean {
  return Boolean(iconOf(a)) && (a.style === 'primary' || a.style === 'danger')
}

function isBusy(i: number): boolean {
  return Boolean(props.busy?.[i])
}

/** 文字回落按钮文案：进行中显示 busy_label */
function label(a: DetailAction, i: number): string {
  return isBusy(i) && a.busy_label ? a.busy_label : a.label
}

/** 图标按钮 tooltip：进行中显示 busy_label，否则动作名 */
function tooltip(a: DetailAction, i: number): string {
  return label(a, i)
}

function isDisabled(i: number): boolean {
  return isBusy(i) || Boolean(props.disabled?.[i])
}
</script>

<style scoped>
.ea-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 0.35rem;
  min-width: 2rem;
  height: 2rem;
  padding: 0 0.35rem;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  border-radius: var(--radius-md);
  cursor: pointer;
  font-size: 0.78rem;
  white-space: nowrap;
  transition: background var(--motion-fast) var(--motion-ease), color var(--motion-fast) var(--motion-ease);
}
.ea-btn:hover:not(:disabled) {
  background: var(--surface-hover);
  color: var(--text-primary);
}
.ea-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
/* 语义着色：主要动作 / 危险动作 */
.ea-btn.primary { color: var(--accent); }
.ea-btn.primary:hover:not(:disabled) { background: var(--accent-subtle-bg); color: var(--accent); }
.ea-btn.danger { color: var(--text-secondary); }
.ea-btn.danger:hover:not(:disabled) { background: var(--danger-bg); color: var(--danger-fg); }
/* 文字回落按钮（动作没带图标） */
.ea-btn.is-text { padding: 0 0.55rem; }

/*
 * 图标格子：宽高用 CSS 定而不是 `<svg width>` 属性——同一个位置也可能是一枚
 * emoji（图标字符串的 emoji 形态），属性对 `<span>` 无效，两形态的格子就会不一样大。
 */
.ea-icon {
  width: 15px;
  height: 15px;
  font-size: 14px;
  line-height: 1;
  flex-shrink: 0;
}

/* 图标 + 文字（主要 / 危险动作） */
.ea-label { font-size: 0.75rem; line-height: 1; }

/*
 * 「进入下一级」：位置已恒在行尾（机制重排），这里只把它从操作按钮里摘出来。
 * 用 margin 而非 gap——间距只加在它前面这一侧，行尾不留多余空白。
 */
.ea-btn.is-next-level { margin-left: 0.75rem; }
.ea-btn.is-next-level + .ea-btn { margin-left: 0; }

.ea-divider {
  display: inline-block;
  width: 1px;
  height: 1.125rem;
  background: var(--border-default);
  margin: 0 0.15rem;
  flex-shrink: 0;
}
</style>
