<!--
  ChatOptionBar — 智能体选项栏的唯一渲染件（机制内置）

  智能体输入区下方的一排紧凑按钮：渲染智能体**配置表单**（`DetailDefinition`，
  `binding = "option"`）的字段，按 `DetailField.widget` 分派交互：

  - `select`：点击展开候选菜单（一层；候选 = `field.options`）；
  - `path`  （带 `pick`）：embedded 原生对话框 / browser Server 目录选择器，取值即写入；
  - `form`  ：打开子表单（`OptionFormDialog` → `DetailForm`，同一套方言）；
  - `toggle`：点击翻转布尔值。

  未列出的 widget 在选项栏里是**惰性**的（只显示当前值）——选项栏是「一排紧凑
  按钮」，不是纵向表单；需要完整表单编辑的字段请用 `widget = "form"` 包一层，
  那正是本方言给出的逃生舱（见设计文档 §3）。

  本组件与 `useAgentOptionBar` 组成选项栏的**全部前端实现**：不含任何具体业务
  选项（工作目录 / 智能体 / Model / 风险等级… 全部由后端在定义里声明）。

  定义与值的来源（三条通路，规范见 `crates/symbio-plugin-agent/src/docs/107-agent-options.md`）：
  - 定义：`<根>/agent/<id>` 的 `node.schema`（已落盘）/ `new_type.schema`（草稿）；
  - 值：节点 `attributes.metadata`（键 = 字段 key）；
  - 落库：`vdfs.write(<根>/agent/<id>, {"metadata": {<key>: <值>}})`。
-->
<template>
  <div class="chat-option-bar">
    <button
      v-for="f in visibleFields"
      :key="f.key"
      type="button"
      class="option-btn"
      :class="{
        'is-disabled': isDisabled(f) || busy,
        'is-stale': isStale(f),
        open: openKey === f.key,
        'is-busy': busy && busyKey === f.key,
      }"
      :title="busy && busyKey === f.key ? `保存中…` : tooltip(f)"
      :aria-label="fieldAriaLabel(f)"
      :aria-busy="busy && busyKey === f.key ? 'true' : undefined"
      :aria-expanded="opensMenu(f) ? openKey === f.key : undefined"
      :aria-haspopup="opensMenu(f) ? 'menu' : undefined"
      :disabled="isDisabled(f) || busy"
      @click.stop="onFieldClick(f, $event)"
      @keydown="onFieldKeydown(f, $event)"
    >
      <!-- 保存进行中：当前字段原地转圈。
           此前只在逻辑里 `if (busy) return`：按钮看着完全正常却点不动，用户以为
           「点了没反应」。忙态必须看得见，且只标在那一格上——全部一起转圈就看不出
           是哪次写入在途。 -->
      <span v-if="busy && busyKey === f.key" class="opt-spinner" aria-hidden="true" />
      <Icon v-else class="opt-icon" :value="f.icon ?? DEFAULT_FIELD_ICON" />
      <span class="opt-text">{{ compactFieldText(f, rawValue(f)) }}</span>
      <!-- 选中的值已不在候选里（条目被删除 / 停用）：必须标出来。
           后端对失效地址会回落生效者，但回落是运行期的事——界面上看不出来，
           用户就会以为还在用原来那一项。 -->
      <span v-if="isStale(f)" class="opt-stale">已失效</span>
      <span v-if="opensMenu(f)" class="opt-arrow" :class="{ open: openKey === f.key }">▾</span>
    </button>

    <!-- 候选菜单（一层；`select` 的扁平候选） -->
    <Transition name="dropdown">
      <div
        v-if="openField"
        ref="menuRef"
        class="opt-menu"
        role="menu"
        :aria-label="openField.label"
        :style="{
          left: `${menuLeft}px`,
          top: `${menuTop}px`,
          maxHeight: menuMaxHeight === null ? undefined : `${menuMaxHeight}px`,
        }"
        @click.stop
        @keydown="onMenuKeydown"
      >
        <!-- 候选为空是**可达状态**（还没配模型 / 还没建技能），不是异常。
             只说「暂无可选项」用户会困惑于"那我该做什么"，故补一句去向。

             去向只能指到**配置总入口**，不能指到某个具体目录：字段定义里没有
             「本字段的候选来自哪个挂载点」这一信息（那是后端 provider 的知识，
             前端硬编码字段名 → 目录的映射就会在新增资源类型时悄悄失效）。
             指到根目录 = 把"该去哪一类里找"交还给用户，且永不失效。 -->
        <div v-if="!menuOptions.length" class="menu-hint">
          <p class="hint-title">暂无可选项</p>
          <p class="hint-desc">需要先在「资源」里配置，再来这里选择</p>
          <button class="hint-action" type="button" @click="goConfigure">
            前往资源管理
          </button>
        </div>
        <template v-else>
          <button
            v-for="o in menuOptions"
            :key="o.value"
            type="button"
            role="menuitem"
            class="menu-item"
            :class="{ active: isSelected(openField, o.value) }"
            :aria-current="isSelected(openField, o.value) ? 'true' : undefined"
            :title="o.description || o.label"
            @click.stop="choose(openField, o.value)"
          >
            <Icon class="mi-icon" :value="DEFAULT_FIELD_ICON" />
            <span class="mi-text">
              <span class="mi-label">{{ o.label }}</span>
              <span v-if="o.description" class="mi-desc">{{ o.description }}</span>
            </span>
            <span v-if="isSelected(openField, o.value)" class="mi-check">✓</span>
          </button>
        </template>
      </div>
    </Transition>

    <!-- 表单型字段（结构化子对象；复用体系内唯一的详情渲染器） -->
    <OptionFormDialog
      v-if="formField?.form"
      :definition="formField.form"
      :values="subValuesOf(formField)"
      :saving="busy"
      @close="formField = null"
      @save="onFormSave"
    />

    <DirectoryPicker
      v-if="pickerField"
      :visible="true"
      :title="`选择${pickerField.label}`"
      :initial-path="String(effectiveValue(pickerField) ?? '')"
      :recent-paths="recentPaths"
      @close="pickerField = null"
      @select="onDirectorySelected"
    />
  </div>
</template>

<script setup lang="ts">
/**
 * 智能体选项栏（机制内置，唯一实现）
 *
 * 数据全部由调用方经 props 注入（定义 + 值 + 条件作用域），本组件**不出站**——
 * 出站只在 `useAgentOptionBar.save`（写智能体 metadata）与 `services/nativePick`
 * / `DirectoryPicker`（embedded 原生取值 / browser Server 目录取值）两处。
 */
import { computed, inject, nextTick, onBeforeUnmount, onMounted, ref, watch, type Ref } from 'vue'
import { routerKey } from 'vue-router'
import OptionFormDialog from './OptionFormDialog.vue'
import DirectoryPicker from '@/components/common/DirectoryPicker.vue'
import { useAgentOptionBar } from '@/composables/useAgentOptionBar'
import Icon from '@/components/common/Icon.vue'
import { pickPath } from '@/services/nativePick'
import { getWorkspacePath } from '@/services/home'
import { useToast } from '@/composables/useToast'
import {
  compactFieldText,
  evalDetailCondition,
  type DetailDefinition,
  type DetailField,
  type DetailOption,
  type DetailPick,
} from '@/schemas/adr'

/**
 * 字段没带图标时的兜底（通用齿轮）。
 *
 * 业务图标一律随字段从后端下发（`DetailField.icon` 是图标字符串，不是图标名）；
 * 前端只保留这一个**与业务无关**的兜底，避免某一格忽然空一块。
 */
const DEFAULT_FIELD_ICON = 'gear'

const props = withDefaults(
  defineProps<{
    /** 当前智能体 id；缺省 = 草稿态（新建智能体前，选择缓冲后随创建写入） */
    agentAdr?: string
    /** 选项定义（`node.schema` / `new_type.schema`）；缺省 = 不渲染任何选项 */
    definition?: DetailDefinition | null
    /** 当前字段值（智能体态 = 节点 `attributes.metadata`）；缺省 = 全部按定义缺省值显示 */
    values?: Record<string, unknown> | null
    /** 条件求值的额外键（节点 `attributes`，如 `message_count`） */
    scope?: Record<string, unknown> | null
  }>(),
  { agentAdr: undefined, definition: null, values: null, scope: null },
)

const { fields, busy, draftMetadata, save } = useAgentOptionBar({
  agentAdr: () => props.agentAdr,
  definition: () => props.definition,
})
const { showToast } = useToast()

/**
 * 路由**可选**取用。
 *
 * `useRouter()` 在无 router 时会 `console.warn`，而选项栏是通用机制件，会被单测
 * （无 router）与将来的嵌入式场景直接挂载。为一个「点了空候选才走到」的跳转，
 * 不值得给整个组件加挂载前置条件——故直接按 vue-router 的注入键取，取不到就
 * 静默降级为不跳转，其余功能照常。
 *
 * 键必须用 vue-router 导出的 `routerKey`（`InjectionKey<Router>`）。字符串
 * `'$router'` 是 Vue 2 时代的写法，在 vue-router 5 下取不到值；且因为 `inject`
 * 的泛型被显式断言，类型检查也发现不了——只有运行时才暴露。
 */
const router = inject(routerKey, null)

/**
 * 候选为空的去向：跳资源管理首页（VDFS 根）。
 *
 * 不深链到某个具体目录——字段定义里没有「候选来自哪个挂载点」这条信息，前端
 * 硬编码「模型字段 → /model」会随后端新增资源类型而悄悄失效（而失效形态
 * 是"点了跳到空目录"，最难被发现）。指到根是永远成立的那一档。
 */
function goConfigure() {
  if (router) void router.push('/')
}

/**
 * 供新建智能体（草稿态）流程取用：选项行在无智能体时累积的 metadata 补丁。
 * 创建智能体时作为参数透传给 `createAgentWithFirstMessage`，与后端浅合并语义一致。
 */
defineExpose({ getDraftMetadata: () => ({ ...draftMetadata.value }) })

// ── 取值 ──────────────────────────────────────────────
//
// 作用域规则（设计文档 §3.5）：条件求值模型 = `{ ...节点属性, ...字段值 }`。
// 前者提供「已有历史」这类节点级事实，后者提供字段自身的当前值。

/** 当前字段值 = 注入值 + 草稿缓冲（后者只在无智能体时非空） */
const currentValues = computed<Record<string, unknown>>(() => ({
  ...(props.values ?? {}),
  ...draftMetadata.value,
}))

const rawValue = (f: DetailField): unknown => currentValues.value[f.key]

/** 生效值：未设置时按定义缺省（按钮文本与候选选中态共用，两者必须一致） */
const effectiveValue = (f: DetailField): unknown => rawValue(f) ?? f.default

function scopeOf(key: string): unknown {
  const merged = { ...(props.scope ?? {}), ...currentValues.value }
  return merged[key]
}

// ── 分派 ──────────────────────────────────────────────
const VIEWPORT_PADDING = 8
const MENU_GAP = 8
const MAX_MENU_HEIGHT = 400

const openKey = ref<string | null>(null)
const menuLeft = ref(0)
const menuTop = ref(0)
const menuMaxHeight = ref<number | null>(null)
const formField = ref<DetailField | null>(null)
const pickerField = ref<DetailField | null>(null)
const recentPaths = ref<string[]>([])
/** 打开菜单的触发按钮：关闭时焦点要回到它，而不是丢到 body 上 */
const menuTrigger: Ref<HTMLElement | null> = ref(null)
/** 忙态期间触发器被原生 disabled，保存结束后再尝试还焦点。 */
const pendingMenuTrigger: Ref<HTMLElement | null> = ref(null)
/** 候选菜单容器（键盘导航在它内部移动焦点） */
const menuRef: Ref<HTMLElement | null> = ref(null)
/** 正在保存的字段 key：忙态只标这一格（见模板注释） */
const busyKey = ref<string | null>(null)

/** 隐藏分区（分区级 `visible_when` 不成立）里的字段整组不进选项栏，与 DetailForm 同构 */
const visibleFields = computed(() => {
  const shown = new Set<DetailField>()
  for (const sec of props.definition?.sections ?? []) {
    if (sec.visible_when && !evalDetailCondition(sec.visible_when, scopeOf)) continue
    for (const f of sec.fields ?? []) shown.add(f)
  }
  return fields.value.filter((f) => shown.has(f) && isVisible(f))
})
const openField = computed(() => fields.value.find((f) => f.key === openKey.value) ?? null)
const menuOptions = computed<DetailOption[]>(() => openField.value?.options ?? [])

/** 该字段的编辑入口是「展开菜单」还是「弹出子表单」（决定是否画下拉箭头） */
function opensMenu(f: DetailField): boolean {
  return f.widget === 'select' || f.widget === 'form'
}

function isVisible(f: DetailField): boolean {
  return f.visible_when ? evalDetailCondition(f.visible_when, scopeOf) : true
}

/** 禁用（`disabled_when` 成立才禁用；缺省 = 不禁用，故不可写成 `!eval…`） */
function isDisabled(f: DetailField): boolean {
  return f.disabled_when ? evalDetailCondition(f.disabled_when, scopeOf) : false
}

function isSelected(f: DetailField, value: string): boolean {
  return String(value) === String(effectiveValue(f) ?? '')
}

/**
 * 值已失效：候选字段显式选过一项，而该项不在当前候选清单里
 * （条目被删除 / 停用 / 清单未含它）。缺省值不算——用户没选过就没有失效一说。
 */
function isStale(f: DetailField): boolean {
  if (f.widget !== 'select') return false
  const val = rawValue(f)
  if (val == null || val === '') return false
  const options = f.options ?? []
  if (!options.length) return false
  return !options.some((o) => String(o.value) === String(val))
}

function tooltip(f: DetailField): string {
  const parts = [f.label]
  const val = compactFieldText(f, rawValue(f))
  if (val && val !== f.label) parts.push(`当前：${val}`)
  if (isStale(f)) parts.push('所选条目已不在候选中（可能被删除或停用），请重新选择')
  if (f.description) parts.push(f.description)
  return parts.join('\n')
}

/**
 * 可访问名称 = 字段名 + 当前值。
 *
 * 按钮的可见文字只有**值**（「GPT-4」），读屏听到的会是一个没有上下文的词；
 * 选项栏是紧凑控件，值必须可见，但名称不能只剩它。
 */
function fieldAriaLabel(f: DetailField): string {
  const val = compactFieldText(f, rawValue(f)) || '未设置'
  return isStale(f) ? `${f.label}：${val}（已失效）` : `${f.label}：${val}`
}

function restoreMenuTriggerFocus() {
  const trigger = pendingMenuTrigger.value
  if (!trigger || busy.value) return
  pendingMenuTrigger.value = null
  if (trigger.isConnected && !(trigger as HTMLButtonElement).disabled) trigger.focus()
}

function closeMenu(restoreFocus = false) {
  const trigger = restoreFocus ? menuTrigger.value : null
  openKey.value = null
  menuTrigger.value = null
  menuMaxHeight.value = null
  // 等菜单卸载、按钮解除忙态后再还焦点，避免 disabled 按钮拒绝聚焦。
  if (trigger) {
    pendingMenuTrigger.value = trigger
    void nextTick(restoreMenuTriggerFocus)
  }
}

watch(busy, (saving) => {
  if (!saving) void nextTick(restoreMenuTriggerFocus)
})

/** 菜单仍在选项栏的定位上下文内，只按触发器矩形做轻量夹取与翻转。 */
function positionMenu() {
  const trigger = menuTrigger.value
  if (!trigger) return

  const viewportWidth = window.innerWidth
  const viewportHeight = window.innerHeight
  const triggerRect = trigger.getBoundingClientRect()
  const parent = (trigger.offsetParent as HTMLElement | null) ?? trigger.parentElement
  const parentRect = parent?.getBoundingClientRect()
  const originLeft = (parentRect?.left ?? 0) + (parent?.clientLeft ?? 0)
  const originTop = (parentRect?.top ?? 0) + (parent?.clientTop ?? 0)
  const menu = menuRef.value
  const measuredWidth = menu?.getBoundingClientRect().width ?? 0
  const menuWidth = Math.min(
    measuredWidth || Math.min(352, viewportWidth - VIEWPORT_PADDING * 2),
    Math.max(0, viewportWidth - VIEWPORT_PADDING * 2),
  )

  const minLeft = VIEWPORT_PADDING - originLeft
  const maxLeft = viewportWidth - VIEWPORT_PADDING - menuWidth - originLeft
  const desiredLeft = triggerRect.left - originLeft
  menuLeft.value = minLeft <= maxLeft
    ? Math.min(Math.max(desiredLeft, minLeft), maxLeft)
    : minLeft

  const measuredHeight = Math.max(menu?.scrollHeight ?? 0, menu?.getBoundingClientRect().height ?? 0)
  const preferredHeight = Math.min(measuredHeight || MAX_MENU_HEIGHT, MAX_MENU_HEIGHT)
  const above = triggerRect.top - VIEWPORT_PADDING - MENU_GAP
  const below = viewportHeight - triggerRect.bottom - VIEWPORT_PADDING - MENU_GAP
  // 默认向上；上方放不下且下方更宽裕时翻转，两边都不够时选空间较大的一侧。
  const opensUp = above >= preferredHeight || (above >= below && above > 0)
  const availableHeight = Math.max(0, opensUp ? above : below)
  const menuHeight = Math.min(preferredHeight, availableHeight)
  const desiredTop = opensUp
    ? triggerRect.top - MENU_GAP - menuHeight
    : triggerRect.bottom + MENU_GAP
  const maxTop = Math.max(VIEWPORT_PADDING, viewportHeight - VIEWPORT_PADDING - menuHeight)
  const viewportTop = Math.min(Math.max(desiredTop, VIEWPORT_PADDING), maxTop)

  menuTop.value = viewportTop - originTop
  menuMaxHeight.value = menuHeight
}

/** 结构化子对象的当前值（缺省 = 字段 `default`，即子对象的缺省配置） */
function subValuesOf(f: DetailField): Record<string, unknown> {
  const v = rawValue(f) ?? f.default
  return v && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : {}
}

/** 统一的提交出口：落库失败必须说出来，否则「点了没反应」 */
async function commit(f: DetailField, value: unknown) {
  busyKey.value = f.key
  try {
    await save(f.key, value)
    closeMenu(true)
  } catch (e) {
    // 诊断日志在写入口（`useAgentOptionBar`）已经记过，这里只负责让用户看见
    showToast('error', `${f.label}保存失败：${e instanceof Error ? e.message : String(e)}`)
  } finally {
    busyKey.value = null
  }
}

function focusMenuItem(edge: 'active' | 'first' | 'last') {
  const items = menuItemsOf()
  const active = items.find((el) => el.classList.contains('active')) ?? items[0]
  const target = edge === 'last'
    ? items[items.length - 1]
    : edge === 'first' ? items[0] : active
  target?.focus()
}

function openMenu(f: DetailField, trigger: HTMLElement, edge: 'active' | 'first' | 'last' = 'active') {
  formField.value = null
  openKey.value = f.key
  menuTrigger.value = trigger
  // 展开即把焦点送到候选上：`role=menu` 承诺的就是「用方向键选」。
  void nextTick(() => {
    positionMenu()
    focusMenuItem(edge)
  })
}

/** 原生按钮已负责 Enter / Space 激活；方向键只补菜单的打开与首尾定位。 */
function onFieldKeydown(f: DetailField, e: KeyboardEvent) {
  if (f.widget !== 'select' || isDisabled(f) || busy.value) return
  if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return
  e.preventDefault()
  const trigger = e.currentTarget as HTMLElement
  if (openKey.value === f.key) {
    focusMenuItem(e.key === 'ArrowDown' ? 'first' : 'last')
    return
  }
  openMenu(f, trigger, e.key === 'ArrowDown' ? 'first' : 'last')
}

async function onFieldClick(f: DetailField, ev: MouseEvent) {
  if (isDisabled(f) || busy.value) return

  // ① 统一路径取值：embedded 用原生 dialog，browser 打开 Server 目录选择器。
  //    取值本身也可能失败（权限 / 路径失效 / 接口异常），失败必须说出来。
  if (f.pick) {
    try {
      const picked = await pickPath(f.pick as DetailPick, {
        initialPath: String(effectiveValue(f) ?? ''),
        onBrowserPick: () => {
          pickerField.value = f
          void getWorkspacePath()
            .then((info) => { recentPaths.value = info.recent_workspaces ?? [] })
            .catch(() => undefined)
        },
      })
      if (picked != null) await commit(f, picked)
    } catch (e) {
      showToast('error', `${f.label}取值失败：${e instanceof Error ? e.message : String(e)}`)
    }
    return
  }

  // ② 候选菜单：一层展开（再次点击收起）
  if (f.widget === 'select') {
    if (openKey.value === f.key) {
      closeMenu(true)
      return
    }
    openMenu(f, ev.currentTarget as HTMLElement)
    return
  }

  // ③ 结构化子对象：弹出子表单
  if (f.widget === 'form') {
    closeMenu()
    formField.value = f
    return
  }

  // ④ 开关：就地翻转
  if (f.widget === 'toggle') {
    await commit(f, !rawValue(f))
  }
}

async function choose(f: DetailField, value: string) {
  if (busy.value) return
  await commit(f, value)
}

async function onFormSave(values: Record<string, unknown>) {
  const f = formField.value
  if (!f) return
  formField.value = null
  await commit(f, values)
}

async function onDirectorySelected(path: string) {
  const f = pickerField.value
  pickerField.value = null
  if (f) await commit(f, path)
}

function onDocClick() {
  closeMenu()
}

/** 菜单里可聚焦的候选项（按 DOM 顺序） */
function menuItemsOf(): HTMLElement[] {
  const root = menuRef.value
  if (!root) return []
  return Array.from(root.querySelectorAll<HTMLElement>('[role="menuitem"]'))
}

/**
 * 候选菜单的方向键导航（↑/↓/Home/End）。
 *
 * 只移动焦点，不代按回车：候选是原生 `<button>`，Enter / Space 的激活行为
 * 由浏览器给出，自己再处理一遍会双击。
 */
function onMenuKeydown(e: KeyboardEvent) {
  const items = menuItemsOf()
  if (!items.length) return
  const idx = items.indexOf(document.activeElement as HTMLElement)
  let next: number | null = null
  if (e.key === 'ArrowDown') next = idx < 0 ? 0 : (idx + 1) % items.length
  else if (e.key === 'ArrowUp') next = idx < 0 ? items.length - 1 : (idx - 1 + items.length) % items.length
  else if (e.key === 'Home') next = 0
  else if (e.key === 'End') next = items.length - 1
  if (next === null) return
  e.preventDefault()
  items[next].focus()
}

/** ESC 关闭候选菜单（页面交互规范承诺的关闭键）；只处理自己开着的那一层 */
function onDocKeydown(e: KeyboardEvent) {
  if (e.key !== 'Escape' || !openKey.value) return
  e.stopPropagation()
  closeMenu(true)
}

function onViewportChange() {
  if (openKey.value) void nextTick(positionMenu)
}

onMounted(() => {
  document.addEventListener('click', onDocClick)
  document.addEventListener('keydown', onDocKeydown)
  window.addEventListener('resize', onViewportChange)
  document.addEventListener('scroll', onViewportChange, true)
})
onBeforeUnmount(() => {
  document.removeEventListener('click', onDocClick)
  document.removeEventListener('keydown', onDocKeydown)
  window.removeEventListener('resize', onViewportChange)
  document.removeEventListener('scroll', onViewportChange, true)
})
</script>

<style scoped>
.chat-option-bar {
  position: relative;
  display: flex;
  align-items: center;
  gap: var(--space-1);
  flex-wrap: wrap;
  margin-top: 0.5rem;
}

/* ── 字段按钮 ───────────────────────────────────────── */
.option-btn {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
  min-height: 2rem;
  padding: 0.3rem 0.55rem;
  border: none;
  border-radius: var(--radius-md);
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--font-size-xs);
  cursor: pointer;
  user-select: none;
  transition: background-color var(--motion-fast) var(--motion-ease),
    color var(--motion-fast) var(--motion-ease);
}

.option-btn:hover:not(.is-disabled) {
  background: var(--surface-hover);
  color: var(--text-secondary);
}

.option-btn.open {
  background: var(--surface-selected);
  color: var(--text-primary);
}

.option-btn.is-disabled {
  opacity: 0.55;
  cursor: not-allowed;
}

.opt-icon {
  /* 图标是 `<svg>`：尺寸由容器定（`Icon` 不写死），字号不再参与 */
  width: 0.875rem;
  height: 0.875rem;
  flex-shrink: 0;
}

/* 保存中：一个小转圈占住图标的位置（宽度不变，按钮不抽动） */
.opt-spinner {
  width: 0.75rem;
  height: 0.75rem;
  flex-shrink: 0;
  border: 2px solid var(--border-default);
  border-top-color: var(--accent);
  border-radius: 50%;
  animation: opt-spin 0.7s linear infinite;
}

@keyframes opt-spin {
  to {
    transform: rotate(360deg);
  }
}

.option-btn.is-busy {
  cursor: progress;
}

/* 紧凑形态的主文本（「图标 + 当前值」） */
.opt-text {
  font-weight: var(--font-weight-medium);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 16rem;
}

/* 值已失效：整格转警示色 + 文字后缀，一眼能看出「这一项不作数了」 */
.option-btn.is-stale {
  color: var(--warning-fg);
}

.option-btn.is-stale:hover:not(.is-disabled) {
  color: var(--warning-fg);
}

.opt-stale {
  flex-shrink: 0;
  padding: 0 0.3rem;
  border: 1px solid currentColor;
  border-radius: var(--radius-sm, 0.25rem);
  font-size: 0.625rem;
  line-height: 1.1;
  opacity: 0.9;
}

.opt-arrow {
  font-size: 0.6rem;
  opacity: 0.6;
  transition: transform var(--motion-base) var(--motion-ease);
}

.opt-arrow.open {
  transform: rotate(180deg);
}

/* ── 候选菜单 ───────────────────────────────────────── */
.opt-menu {
  position: absolute;
  top: 0;
  min-width: 13.75rem;
  max-width: min(22rem, 88vw);
  max-height: 25rem;
  overflow-y: auto;
  padding: var(--space-2);
  background: var(--surface-overlay);
  border: 1px solid var(--border-default);
  border-radius: var(--radius-xl);
  box-shadow: var(--shadow-2);
  z-index: var(--z-overlay);
}

.menu-hint {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-2);
  padding: var(--space-4);
  text-align: center;
  color: var(--text-muted);
  font-size: var(--font-size-sm);
}

.hint-title {
  margin: 0;
  color: var(--text-secondary);
}

.hint-desc {
  margin: 0;
  font-size: var(--font-size-xs);
}

.hint-action {
  min-height: 2rem;
  padding: 0.3rem 0.85rem;
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  background: transparent;
  color: var(--text-primary);
  font-size: var(--font-size-sm);
  cursor: pointer;
}
.hint-action:hover {
  background: var(--surface-hover);
  border-color: var(--accent);
}

.menu-item {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  width: 100%;
  padding: var(--space-3);
  border: none;
  border-radius: var(--radius-md);
  background: transparent;
  color: inherit;
  cursor: pointer;
  text-align: left;
  transition: background-color var(--motion-fast) var(--motion-ease);
}

.menu-item:hover {
  background: var(--surface-hover);
}

/* 键盘导航时焦点必须看得见（展开即聚焦第一项，用户要知道当前在哪） */
.menu-item:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}

.menu-item.active {
  background: var(--surface-selected);
}

.mi-icon {
  width: 1.125rem;
  height: 1.125rem;
  flex-shrink: 0;
}

.mi-text {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 0.1rem;
}

.mi-label {
  font-size: var(--font-size-base);
  font-weight: var(--font-weight-medium);
  color: var(--text-primary);
}

.mi-desc {
  font-size: var(--font-size-xs);
  color: var(--text-muted);
  line-height: var(--line-height-tight);
  overflow: hidden;
  text-overflow: ellipsis;
}

.mi-check {
  flex-shrink: 0;
  color: var(--accent);
}

.dropdown-enter-active,
.dropdown-leave-active {
  transition: opacity var(--motion-fast) var(--motion-ease),
    transform var(--motion-fast) var(--motion-ease);
}

.dropdown-enter-from,
.dropdown-leave-to {
  opacity: 0;
  transform: translateY(0.4rem);
}
</style>
