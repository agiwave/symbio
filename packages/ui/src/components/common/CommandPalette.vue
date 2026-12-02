<!--
  CommandPalette — 全局命令面板（Cmd+K）

  ## 它解决什么

  这款应用里一切都是资源树上的一个节点，而「找到那个节点」目前只有一条路：
  从左栏一类一类点进去。会话多起来之后，这条路是鼠标遍历（P1 的效率天花板）。
  面板给的是**直达**：打两个字 → Enter → 就在那一项上。

  ## 三条口径

  1. **全库搜索归面板，不归中栏筛选**。中栏那个框只在**当前目录已加载的那一页**里
     筛（判据见 `useVdfs` 的筛选一节）；把全库结果混进那里会破坏「点目录即钻入」的
     空间心智。两条入口各有各的话，这里不越界。
  2. **结果按类别分组，组序 = 左栏序**。类别名取自节点 `title`（「会话」「模型」），
     本文件不出现任何类别字面量。
  3. **一次 `vdfs/tree`，筛词在本地**。打字不发请求 ⇒ 面板不会把后端的读放大
     乘上按键次数；被截断时 `truncated` 会说出来，不把「没返回」演成「不存在」。

  「新建 X」与「浏览 X 那一类」是**同一个目的地、两种动作**：前者到站后显式
  发新建请求（已选中某项时也能铺草稿），后者只导航。候选用 `action` 区分，
  不从 key 前缀猜；类别导航标题只露 `title`，新建标题只露 `new_type.title`。
-->
<template>
  <BaseModal
    :visible="visible"
    panel-class="palette"
    labelledby="palette-title"
    @close="emit('close')"
  >
    <h2 id="palette-title" class="pa-sr">命令面板</h2>
    <input
      v-model="query"
      class="pa-input"
      type="text"
      placeholder="搜索资源、设置或命令…"
      aria-label="搜索资源、设置或命令"
      role="combobox"
      aria-controls="palette-results"
      :aria-expanded="true"
      :aria-activedescendant="activeOptionId"
      spellcheck="false"
      @keydown.down="onMove(1, $event)"
      @keydown.up="onMove(-1, $event)"
      @keydown.enter="onEnter"
    />

    <div id="palette-results" ref="listRef" class="pa-list" role="listbox" aria-label="结果">
      <div v-if="loading" class="pa-loading" aria-busy="true">
        <span class="pa-skel" v-for="i in 5" :key="i" />
      </div>
      <div v-else-if="loadError" class="pa-load-error" role="alert">
        <p>{{ loadError }}</p>
        <button type="button" class="pa-retry" @click="load">重试</button>
      </div>
      <template v-else>
        <section v-for="g in groups" :key="g.name" class="pa-group" role="group" :aria-label="g.name">
          <p class="pa-group-name" aria-hidden="true">{{ g.name }}</p>
          <button
            v-for="e in g.entries"
            :id="optionIdOf(e.key)"
            :key="e.key"
            class="pa-row"
            :class="{ 'is-active': e.key === activeKey }"
            type="button"
            role="option"
            :aria-selected="e.key === activeKey"
            @mouseenter="activeKey = e.key"
            @click="activate(e.key)"
          >
            <span class="pa-title" :title="e.title">{{ e.title }}</span>
            <span class="pa-hint" :title="e.hint">{{ e.hint }}</span>
          </button>
        </section>
        <p v-if="flat.length === 0" class="pa-note">
          {{ query.trim() ? '没有匹配的资源或命令' : '没有可导航的类别或可用命令' }}
        </p>
      </template>
    </div>

    <div class="pa-foot">
      <span v-if="truncated" class="pa-warn">清单未取完（还有目录没展开），结果可能不全</span>
      <span v-else-if="limited" class="pa-warn">仅显示前 {{ flat.length }} 条，输入更具体的关键词可继续筛选</span>
      <span class="pa-keys"><kbd>↑↓</kbd> 选择 · <kbd>Enter</kbd> 前往 · <kbd>Esc</kbd> 关闭</span>
    </div>
  </BaseModal>
</template>

<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { isImeComposing } from '@/utils/keyboard'
import BaseModal from './BaseModal.vue'
import { treeVdfs } from '@/services/vdfs'
import { READBACK_REASON } from '@/services/readback'
import { vdfsRoot } from '@/schemas/vdfsRoot'
import { vdfsBrowserPathOf } from '@/schemas/vdfsAddress'
import type { VdfsItem } from '@/schemas/vdfs'
import { buildPalette, flattenGroups, type PaletteEntry } from '@/utils/palette'
import { requestNewResource } from '@/utils/newResource'
import { logger } from '@/utils/logger'

const props = defineProps<{ visible: boolean; commands?: PaletteEntry[] }>()
const emit = defineEmits<{ (e: 'close'): void }>()

const router = useRouter()

const query = ref('')
const nodes = ref<VdfsItem[]>([])
const truncated = ref(false)
const loading = ref(false)
/** 清单读取失败（区别于「真的没有类别」）——失败时给重试，不误报空 */
const loadError = ref('')
const activeKey = ref('')
const listRef = ref<HTMLElement | null>(null)

/** 类别 + 条目两层（再深是会话内部的事，面板不替用户钻进去） */
const DEPTH = 2
const PALETTE_MAX = 40
const PALETTE_PER_GROUP = 12

const groups = computed(() =>
  buildPalette(nodes.value, {
    root: vdfsRoot(),
    query: query.value,
    commands: props.commands,
    perGroup: PALETTE_PER_GROUP,
    max: PALETTE_MAX,
  })
)
const flat = computed(() => flattenGroups(groups.value))
const limited = computed(
  () =>
    flattenGroups(
      buildPalette(nodes.value, {
        root: vdfsRoot(),
        query: query.value,
        commands: props.commands,
        perGroup: Number.MAX_SAFE_INTEGER,
        max: Number.MAX_SAFE_INTEGER,
      })
    ).length > flat.value.length
)

/** 结果行的 DOM id（按摊平序编，避免用路径做 id） */
const optionIds = computed(() => new Map(flat.value.map((e, i) => [e.key, `pa-opt-${i}`])))
const optionIdOf = (key: string): string | undefined => optionIds.value.get(key)
/** 输入框留在原地，用 `aria-activedescendant` 告诉读屏当前高亮的是哪一行 */
const activeOptionId = computed(() => optionIdOf(activeKey.value))

async function load() {
  loading.value = true
  loadError.value = ''
  // treeVdfs 吞错返空清单（服务层口径不变），借观测器把「读不到」与「真没有」
  // 分开——否则后端挂了会被显示成「没有可新建的类别」，用户无从分辨。
  let err: unknown
  const resp = await treeVdfs(
    READBACK_REASON.PALETTE_SEARCH,
    vdfsRoot(),
    { depth: DEPTH },
    (e) => {
      err = e
    }
  )
  nodes.value = resp.nodes ?? []
  truncated.value = Boolean(resp.truncated)
  if (err) loadError.value = `资源清单读取失败：${err instanceof Error ? err.message : String(err)}`
  loading.value = false
}

// 每次打开：清空上一次的词、重取一次清单（焦点由 BaseModal 自动落到输入框）。
//
// 重取而不是缓存：面板回答的是「现在有什么」，一份跨页面的缓存会把用户刚建好的
// 那一项挡在外面；而代价只是一次 `vdfs/tree`，不是每敲一个字一次。
//
// `immediate` 不能省：宿主用条件渲染决定显隐时（与其它弹窗同形），挂载这一拍
// `visible` **已经是 true**、没有"变化"可触发 watch ⇒ 面板开着一份空清单。
watch(
  () => props.visible,
  (v) => {
    if (!v) return
    query.value = ''
    void load()
  },
  { immediate: true }
)

// 结果换了 ⇒ 高亮回到第一格：否则高亮停在一条已经不在屏上的结果上，
// 用户按回车去的是他看不见的地方。
watch(
  flat,
  (list) => {
    activeKey.value = list[0]?.key ?? ''
  },
  { flush: 'post' }
)

/** 高亮格当前在摊平清单里的位置 */
const activeIndex = computed(() => flat.value.findIndex((e) => e.key === activeKey.value))

/**
 * 上下移动高亮。
 *
 * 组合态必须让路：输入法用 ↑↓ 在候选词之间选择，抢走它会让中文/日文用户
 * 只剩鼠标可用。`preventDefault` 也放在判据之后（见 `utils/keyboard`）。
 */
function onMove(step: number, e: KeyboardEvent) {
  if (isImeComposing(e)) return
  e.preventDefault()
  move(step)
}

/** Enter 同理：组合态的回车是选词上屏，不是打开结果 */
function onEnter(e: KeyboardEvent) {
  if (isImeComposing(e)) return
  e.preventDefault()
  activate()
}

function move(step: number) {
  const list = flat.value
  if (list.length === 0) return
  const next = (activeIndex.value + step + list.length) % list.length
  activeKey.value = list[next].key
  void nextTick(() => {
    const el = listRef.value?.querySelector<HTMLElement>('.pa-row.is-active')
    // happy-dom 没有这个函数（真实浏览器才有）：滚动是呈现细节，缺它不影响选择
    if (typeof el?.scrollIntoView === 'function') el.scrollIntoView({ block: 'nearest' })
  })
}

/**
 * 回车 / 点击：把数据地址换成浏览器地址推过去，然后收面板。
 *
 * 只有显式 `action === 'new'` 才在到站后补一条新建请求；类别导航、资源结果与
 * 外壳设置命令一律只路由。key 只是稳定标识，不承担动作语义。
 */
function activate(key?: string) {
  const entry = key ? flat.value.find((e) => e.key === key) : flat.value[activeIndex.value]
  if (!entry) return
  // 带执行体的命令（设置 / 动作）没有目的地可推：自己就是终点。
  if (entry.run) {
    emit('close')
    void Promise.resolve(entry.run()).catch((err) => logger.warn('palette', '命令执行失败', err))
    return
  }
  const isNewCommand = entry.action === 'new'
  emit('close')
  // 测试里的 router.push 桩返回 void，生产里是 Promise——统一包一层再链式。
  const target = entry.path
    ? entry.select
      ? { path: entry.path, query: { select: entry.select } }
      : entry.path
    : entry.select
      ? { path: vdfsBrowserPathOf(entry.addr ?? ''), query: { select: entry.select } }
      : vdfsBrowserPathOf(entry.addr ?? '')
  void Promise.resolve(router.push(target)).then(() => {
    if (isNewCommand && entry.addr) void nextTick(() => requestNewResource(entry.addr))
  })
}
</script>

<style scoped>
:global(.modal-panel.palette) {
  width: min(38rem, 94vw);
  padding: var(--space-4);
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
}

/* 面板有标题（aria-labelledby 要用），但不占一行视觉高度 */
.pa-sr {
  position: absolute;
  width: 1px;
  height: 1px;
  margin: 0;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}

.pa-input {
  width: 100%;
  padding: var(--space-2) var(--space-3);
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  background: var(--surface-sunken);
  color: var(--text-primary);
  font-size: var(--font-size-sm);
  outline: none;
}

.pa-input:focus {
  border-color: var(--accent);
}

.pa-list {
  max-height: 24rem;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: var(--space-1);
}

.pa-group {
  display: flex;
  flex-direction: column;
}

.pa-group-name {
  margin: var(--space-2) 0 var(--space-1);
  font-size: var(--font-size-xs);
  color: var(--text-muted);
  letter-spacing: 0.02em;
}

.pa-row {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: var(--space-3);
  padding: var(--space-2) var(--space-3);
  border: none;
  border-radius: var(--radius-md);
  background: transparent;
  color: var(--text-primary);
  font-size: var(--font-size-sm);
  text-align: left;
  cursor: pointer;
}

.pa-row:hover,
.pa-row.is-active {
  background: var(--surface-hover);
}

.pa-row.is-active {
  box-shadow: inset 2px 0 0 var(--accent);
}

.pa-title {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.pa-hint {
  flex-shrink: 0;
  font-size: var(--font-size-xs);
  color: var(--text-muted);
}

.pa-note {
  margin: var(--space-3) 0;
  font-size: var(--font-size-sm);
  color: var(--text-muted);
}

.pa-loading {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  padding: var(--space-2) 0;
}
.pa-skel {
  height: 1.1rem;
  border-radius: var(--radius-sm);
  background: var(--surface-sunken);
  animation: pa-pulse 1.2s ease-in-out infinite;
}
.pa-skel:nth-child(even) { width: 78%; }
@keyframes pa-pulse {
  0%, 100% { opacity: 0.5; }
  50% { opacity: 1; }
}
.pa-load-error {
  margin: var(--space-3) 0;
  font-size: var(--font-size-sm);
  color: var(--danger-fg);
}
.pa-retry {
  margin-top: var(--space-2);
  padding: 0.25rem 0.7rem;
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  background: var(--surface-panel);
  color: var(--text-primary);
  font-size: var(--font-size-sm);
  cursor: pointer;
}

.pa-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
  border-top: 1px solid var(--border-default);
  padding-top: var(--space-2);
  font-size: var(--font-size-xs);
  color: var(--text-muted);
}

.pa-warn {
  color: var(--danger-fg);
}

.pa-keys kbd {
  font-family: inherit;
  font-size: inherit;
}
</style>
