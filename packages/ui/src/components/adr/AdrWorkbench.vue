<!--
  AdrWorkbench — 三栏工作台控件（全 App 唯一实现，可复用）

  绑定一个 **vdfs 数据地址**（`addr`）自包含渲染，控件不知道浏览器路由
  （数据地址与浏览器地址是两个概念）：

  - **左栏** = `addr` 的内容（子目录导航，来自 `useAdr` 唯一数据逻辑）；
  - **中栏** = 选中的左栏子目录内容；点文件选中、点目录钻入；
  - **右栏** = 选中项详情（渲染器按节点 `ext` 解析，`registry/adrRenderers` 装配）。

  ## 与宿主的边界

  - **钻入**（点中栏目录 / 详情「浏览内部」）：只 `emit('open', addr)`，
    呈现方式由宿主决定——通常是 push 一个新地址页（同一控件承接）；
  - **宿主件**：`rail-header`（左上角，如返回键）、`rail-footer`
    （左下角，如系统目录入口）由宿主注入，控件不关心宿主是谁——首页绑
    `<根>`、智能体/智能体内部页绑 `<根>/agent/<id>`，对控件毫无区别。
-->
<template>
  <Workbench
    :rail-items="navItems"
    :title="addressBroken ? '地址无法打开' : title"
    :has-list-content="filteredItems.length > 0 || (treeMode && treeNodes.length > 0)"
    :has-detail="hasDetail"
    :has-draft="isDraftSelected"
    :can-create="canCreate"
    :loading="loading"
    :detail-only="detailOnly"
    @rail-select="onRailSelect"
  >
    <template #rail-header><slot name="rail-header" /></template>
    <template #rail-footer><slot name="rail-footer" /></template>
    <template #detail-bar><slot name="detail-bar" /></template>

    <template #header-actions>
      <!-- 新建（节点声明了可接受的新建类型时可见；类型由后端下发，前端不硬编码）。
           点一下**直接进入该类型的详情页**（草稿态）——没有「选方式」这一步：
           整包导入是详情页上的一条动作，不是第二种新建入口。

           视觉上它是本栏**唯一的主操作**（填充主题色），与「刷新」这类次要图标
           按钮明确分开：此前两者同为透明 icon-btn，用户要读 tooltip 才知道哪个
           能建东西；而「没内容时该做什么」正是最需要一眼看出的时刻。 -->
      <button
        v-if="canCreate"
        class="new-btn"
        :title="`新建 ${creatableType?.title ?? ''}`"
        :aria-label="`新建 ${creatableType?.title ?? ''}`"
        :disabled="loading || saving || actionBusy"
        @click="startNewFromButton()"
      >
        <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2.25" stroke-linecap="round">
          <line x1="12" y1="5" x2="12" y2="19" />
          <line x1="5" y1="12" x2="19" y2="12" />
        </svg>
      </button>
      <button
        class="icon-btn refresh-btn"
        :class="{ 'is-loading': loading }"
        :title="loading ? '正在刷新' : '刷新'"
        :aria-label="loading ? '正在刷新' : '刷新'"
        :disabled="loading"
        @click="refresh"
      >
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2">
          <path d="M21 12a9 9 0 1 1-3-6.7L21 8" />
          <polyline points="21 3 21 8 16 8" />
        </svg>
      </button>
      <span class="sr-only" role="status">{{ loading ? '正在刷新资源列表' : '' }}</span>
    </template>

    <template #list>
      <!-- 筛选框：**服务端声明**了才出现（`cwdNode.search`）——与「新建」看
           `new_type` 同一条通道，本控件不自判「条目够不够多」。
           目录条目少（服务端认定不值得检索）、或空目录时都不给：一个筛不出东西的
           搜索框只会让用户以为"可以搜库"。
           筛选本身是纯客户端投影（见 useAdr 的说明），不发请求、不动分页游标。 -->
      <div v-if="searchable && !treeMode" class="vdfs-filter">
        <input
          v-model="filter"
          class="vdfs-filter-input"
          type="search"
          placeholder="筛选当前目录…"
          spellcheck="false"
          aria-label="筛选当前目录条目"
          @keydown.esc="filter = ''"
        />
        <button
          v-if="filter"
          class="filter-clear"
          type="button"
          title="清除筛选"
          aria-label="清除筛选"
          @click="filter = ''"
        >
          ×
        </button>
      </div>

      <div class="vdfs-list-region">
        <div
          v-overlay-scrollbar
          ref="listRef"
          class="vdfs-list"
          :role="treeMode ? 'tree' : 'listbox'"
          :aria-label="treeMode ? '资源目录树' : '资源列表'"
          :aria-busy="loading"
          @scroll.passive="onListScroll"
          @focusin="onListFocusIn"
        >
          <!-- 目录树形态：当前目录声明 `t` 位时，中栏改渲染可展开的树。
               点目录就地展开 / 折叠，点文件走与列表项相同的 onItemClick（右栏出详情）。 -->
          <template v-if="treeMode">
            <AdrTreeNode
              v-for="(n, index) in treeNodes"
              :key="n.item.path"
              :node="n"
              :selected-id="selectedId"
              :focus-path="focusedPath"
              :tab-stop="isTreeTabStop(n.item.path, index === 0)"
              @activate="onItemClick"
              @load-children="loadTreeChildren"
            />
          </template>

          <!-- 扁平列表形态（未声明 `t` 位的目录）。
               徽标只给目录（子项数）。⚠️ 文件不给徽标：`ext` 是**渲染器键**
               （`form` / `agent` 之类），属机制细节，不该出现在给用户看的列表里。 -->
          <template v-else-if="!treeMode">
            <AdrCard
              v-for="(n, index) in filteredItems"
              :key="n.path"
              :title="n.title || n.name"
              :subtitle="n.description"
              :status="cardStatusOf(n)"
              :status-title="cardStatusTextOf(n)"
              :show-status="Boolean(n.status)"
              :badge="cardBadgeOf(n)"
              badge-kind="primary"
              :tags="cardTagsOf(n, now)"
              :icon="cardIconOf(n)"
              :is-active="selectedId === n.path"
              :tab-stop="isListTabStop(n.path, index === 0)"
              :data-path="n.path"
              @click="onItemClick(n)"
            />
          </template>
        </div>

        <!-- 续页控件放在 listbox/tree 外：复合组件里只允许选项，不允许混入按钮。 -->
        <div v-if="hasMore" class="list-more">
          <!-- 续页失败不能把入口藏起来：保留按钮就是保留重试，错误行说明为什么没动。 -->
          <p v-if="loadMoreError" class="list-more-error" role="alert">{{ loadMoreError }}</p>
          <button
            v-if="!loadingMore"
            class="more-btn"
            :disabled="loading"
            @click="loadMore"
          >
            {{ loadMoreError ? '重试' : '加载更早' }}
          </button>
          <span v-else class="more-hint">加载中…</span>
        </div>
      </div>
    </template>

    <template #empty>
      <!-- 列表加载失败与「目录为空」是两件事：前者必须说出来，否则会被读成「没有数据」 -->
      <template v-if="loadError">
        <p class="prompt-error">{{ loadError }}</p>
        <button class="empty-action" type="button" :disabled="loading" @click="refresh">重试</button>
      </template>
      <!-- 「筛掉了」与「本来就没有」也是两件事：前者要告诉用户还有更早的页可捞 -->
      <template v-else-if="filterEmpty">
        <p>没有匹配「{{ activeFilter }}」的条目</p>
        <p v-if="filterTruncated" class="hint">还有更早的条目未加载，可能在其中</p>
        <button class="empty-action" type="button" @click="filter = ''">清除筛选</button>
      </template>
      <!-- 空态即引导：目录自己声明了可新建的类型（`new_type`）时，直接给一个
           **可执行**的入口，而不是让用户去找右上角那个图标（「没内容时该做什么」
           正是最需要一眼看出的时刻）。文案里的类型名来自**类型自己的 title**
           （后端下发），因此新增一类资源这里零改动——不存在任何类型清单。 -->
      <template v-else>
        <p>{{ emptyListText }}</p>
        <button
          v-if="canCreate"
          class="empty-action primary"
          type="button"
          :disabled="loading || saving || actionBusy"
          @click="startNewFromButton()"
        >
          新建第一个{{ creatableType?.title ?? '条目' }}
        </button>
        <p v-else class="hint">该目录由系统管理</p>
      </template>
    </template>

    <template #detail>
      <!-- 草稿态的退路：全屏新建表单（中栏被收栏收起后）必须有一个显式的
           「取消」，否则想放弃只能切去别的目录再切回来。 -->
      <div v-if="isDraftSelected" class="draft-bar">
        <button
          class="draft-cancel"
          type="button"
          :disabled="saving || actionBusy"
          @click="cancelDraft"
        >
          ← 取消新建
        </button>
      </div>
      <div
        v-if="testResult && !loadingDetail && !detailLoadError"
        class="vdfs-action-result is-success"
        role="status"
      >
        <span aria-hidden="true">✓</span>
        <p>{{ testResult.message }}</p>
      </div>
      <!-- 详情：渲染器由节点 ext 决定（唯一分发点）。**草稿（新建态）也走这里**
           ——同一个 ext 用同一个渲染器，因此「点新建」与「选中一项」在交互上
           没有第二种形态（key 对草稿另取，保证连续新建时重挂载）。

           机制动作（删除）由**本控件**算一次后注入所有渲染器：它们是
           「页面对任何已落盘可写节点都能做的默认动作」，不该由每个渲染器各算一遍
           （见 useAdr.mechanismActions）。渲染器只声明**它自己特有**的动作。 -->
      <!-- 详情加载中：骨架必须优先于真实表单 / 正文。选中真实节点后 vdfs.read
           可能仍在途，此时挂载表单会把尚未读到的 null / 空串显示成默认可编辑值。 -->
      <div v-if="loadingDetail" class="vdfs-detail-skeleton" aria-busy="true">
        <SkeletonBlock :width="'38%'" :height="0.95" />
        <SkeletonBlock v-for="i in DETAIL_SKELETON_ROWS" :key="i" :lines="1" :height="0.85" />
      </div>

      <!-- 读取失败独立于保存 / 动作失败：前者卸载未就绪详情并给出重试，后者仍把
           错误传给当前渲染器，保留表单与用户输入。 -->
      <div v-else-if="detailLoadError" class="vdfs-detail-error" role="alert">
        <p>{{ detailLoadError }}</p>
        <button class="more-btn" type="button" @click="retryDetail">重试详情</button>
      </div>

      <component
        :is="rendererComp"
        v-else-if="selectedNode && rendererComp"
        ref="rendererRef"
        :key="selectedNode.path || `draft-${draftSeq}`"
        :node="selectedNode"
        :data="rendererData"
        :error="detailError"
        :field-errors="fieldErrors"
        :saving="saving"
        :testing="actionBusy"
        :busy-action-id="actionBusyId"
        @action="onAction"
        @effect="onEffect"
        @dirty-change="onDetailDirty"
      />

      <div v-else class="vdfs-placeholder">
        <!-- 深链指向的条目没找到时，占位符必须给出理由：否则「← 选择一个资源」
             读起来像是用户自己没选，而不是地址里的那一项失效了。 -->
        <p v-if="focusNotice" class="placeholder-notice">{{ focusNotice }}</p>
        <!-- 绑定地址整份读不出来：左栏这会儿恰好没有导航项，「从左侧选择一项」
             会把用户留在死胡同（失效书签 / 已被删除的地址）。给一句实话和一个出口。 -->
        <template v-else-if="addressBroken">
          <p class="placeholder-title">这个地址打不开</p>
          <p class="placeholder-hint">它可能已被删除或移动，左侧暂时没有可导航的目录。</p>
          <button class="empty-action primary" type="button" @click="emit('open', adrRoot())">
            回到首页
          </button>
        </template>
        <!-- 常态空态：不只说「没选」，还告诉用户「怎么选」和「还能怎么找」。
             右侧空白是三栏里面积最大的一块，只放一句小字既浪费也让人不知道下一步。 -->
        <template v-else>
          <svg
            class="placeholder-icon"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="1.5"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <rect x="3" y="4" width="18" height="16" rx="2" />
            <line x1="8" y1="9" x2="16" y2="9" />
            <line x1="8" y1="13" x2="14" y2="13" />
          </svg>
          <p class="placeholder-title">从左侧选择一项</p>
          <p class="placeholder-hint">选中后在这里查看详情或编辑</p>
          <p class="placeholder-tip">Ctrl / Cmd + K 搜索全部资源</p>
        </template>
      </div>
    </template>
  </Workbench>

  <!-- 危险动作确认：是否危险由后端下发的 `style` 决定，前端不认识具体动作。 -->
  <ConfirmDialog
    :visible="pendingAction !== null"
    title="确认操作"
    :message="pendingActionMessage"
    confirm-text="确认执行"
    danger
    icon="warning"
    icon-kind="danger"
    @confirm="confirmAction"
    @cancel="cancelAction"
  />

  <!-- 未保存离开确认：详情表单/文本改到一半就切走会静默丢内容，这里兜住。
       confirm 时执行被拦下的导航，cancel 时留在当前详情。 -->
  <ConfirmDialog
    :visible="pendingLeave"
    title="放弃未保存的修改？"
    message="当前资源有尚未保存的修改，离开后这些修改将丢失。"
    confirm-text="放弃并离开"
    cancel-text="继续编辑"
    danger
    icon="warning"
    icon-kind="danger"
    @confirm="confirmLeave"
    @cancel="cancelLeave"
  />
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { vOverlayScrollbar } from '@/directives/overlayScrollbar'
import Workbench from '@/components/common/Workbench.vue'
import AdrCard from '@/components/common/AdrCard.vue'
import AdrTreeNode from './AdrTreeNode.vue'
import ConfirmDialog from '@/components/common/ConfirmDialog.vue'
import SkeletonBlock from '@/components/common/SkeletonBlock.vue'
import { useHotkeys } from '@/composables/useHotkeys'
import { useAdr } from '@/composables/useAdr'
import {
  getAdrRenderer,
  isFormRenderer,
  isSchemaDrivenExt,
  isAgentExt,
  rendererPayloadIsText,
  rendererReadsNodeSchema,
  rendererReadsNodeText,
  resolveAdrRenderer,
} from '@/registry/adrTypes'
// 装配渲染器组件（副作用导入：登记 ext → 组件；本控件是唯一消费方）
import '@/registry/adrRenderers'
// 列表卡片的呈现映射（状态点 / 文案 / 徽标 / 标签 / 图标）
import {
  cardBadgeOf,
  cardIconOf,
  cardStatusOf,
  cardStatusTextOf,
  cardTagsOf,
} from '@/registry/adrCards'
import {
  clientActionEffectsOf,
  isAdrDir,
  isAdrDraft,
  adrJoin,
  type AdrActionEffect,
  type AdrItem,
  type AdrTreeNode as AdrTreeNodeData,
  type DetailAction,
} from '@/schemas/adr'
import { adrRoot } from '@/schemas/adrRoot'
import { declaredActionsOf } from '@/schemas/adrForm'
import { useAgentsStore } from '@/stores/agents'
import { NEW_RESOURCE_EVENT } from '@/utils/newResource'

const props = defineProps<{
  /** 绑定的 vdfs 数据地址（如 `<根>` 或 `<根>/agent/<id>`）；变化 = 整体重载 */
  addr: string
  /**
   * 到达后要顺带选中的**末段名**（`addr` 的直接子项；如 `?select=main.rs`）。
   *
   * 「打开文件」没有独立地址页，只有「父目录 + 选中项」这一种形态；本控件不认识
   * 名字的含义，选中后仍走同一条详情通道（渲染器按 ext 决定）。
   */
  select?: string | null
  /**
   * 专注详情形态：只铺右栏。
   *
   * 形态由后端 effect 声明（`detail`），本控件只按这个机制位决定铺几栏；
   * 三栏控件与数据逻辑不变，也不认识任何业务名。
   */
  detailOnly?: boolean
}>()

const emit = defineEmits<{
  /**
   * 打开一个数据地址；`select` = 该目录下要顺带选中的末段名（可选）。
   *
   * 钻入目录（点中栏目录 / 详情「浏览内部」）只给 `addr`；打开**文件**没有自己的
   * 地址页（三栏的右栏才是详情），于是给「父目录 + `select`」，宿主据此 push
   * 一个「父目录地址页 + 选中项」。
   */
  (e: 'open', addr: string, select?: string, detail?: boolean, browse?: boolean): void
}>()

const {
  navItems,
  selectDir,
  selectedName,
  pinnedAtAddr,
  cwd,
  cwdNode,
  cwdAddr,
  title,
  addressBroken,
  items,
  treeMode,
  treeNodes,
  loadTreeChildren,
  filteredItems,
  searchable,
  filter,
  activeFilter,
  filterEmpty,
  filterTruncated,
  loading,
  loadError,
  hasMore,
  loadingMore,
  loadMoreError,
  refresh: refreshAdr,
  loadMore,
  select,
  atMountLevel,
  selectedNode,
  selectedId,
  focusNotice,
  renderer,
  nodeText,
  formData,
  loadingDetail,
  detailLoadError,
  retryDetail,
  saving,
  actionBusy,
  detailError,
  testResult,
  clearTestResult,
  fieldErrors,
  saveFields,
  saveText,
  write,
  runAction,
  runPackAction,
  applyEffects,
  actionBusyId,
  startNew,
  clearSelection,
  creatableType,
  canCreate,
  draftSeq,
} = useAdr({
  addr: computed(() => props.addr),
  select: computed(() => props.select ?? null),
  onOpen: (address: string, select?: string, detail?: boolean, browse?: boolean) => {
    guardLeave(() => emit('open', address, select, detail, browse))
  },
})

// ==================== 当前空间声明 ====================
//
// 「能新建智能体的目录」就是**智能体挂载目录**——判据与 `services/adrScheme`
// 认出根挂载用的是同一个（`new_type.ext === 'agent'`），因此这里不需要任何
// 段名字面量。智能体挂载**不止一份**（根空间 / 各子智能体空间各一棵子树），
// 所以「我在哪个空间」是个随目录变化的事实，而不是常量。
//
// 为什么由工作台声明：**新建态（草稿）没有地址**——草稿节点的 `path` 是空串，
// 拿不到任何「住在哪个空间」的信息。而它是从**当前目录**进的（`startNew`），
// 当前目录就是那个空间。于是把这条事实交给 store（清单读哪份、新建写哪份、
// 发送落哪个 inbox 都按它寻址），草稿态的懒创建才不会建到根空间去。
//
// 选中一个**已存在**的智能体时不必依赖它：那条路径的地址里本来就带着挂载目录
// （`Agent.vue` 传 `node.path` → `store.selectAgent` 解析）。
//
// ⚠️ 判据必须三条同时成立，缺一条都会把**不是挂载目录**的地址声明成智能体空间：
// 1. 自述声明 `new_type.ext === 'agent'`（判据与 `services/adrScheme` 同源）；
// 2. 它是**目录**（访问位含 `l`）——智能体节点自己的 ext 也是 `agent`，但它是叶子
//    （`rw`）。少了这条，选中一个智能体就会把 `<挂载目录>/<id>` 当成"空间"，
//    清单、新建、转写订阅全部按一个不是挂载目录的地址寻址；
// 3. 自述与当前目录**同源**（`cwdAddr === cwd`）——换目录时 `cwdNode` 一步滞后，
//    少了这条会把上一栏的类型套到这一栏（进入智能体后切到 `message` / `subagent`
//    就把它们声明成了智能体空间）。
const agentsStore = useAgentsStore()
watch(
  () => {
    const node = cwdNode.value
    if (!node || !isAgentExt(node.new_type?.ext)) return ''
    if (cwdAddr.value !== cwd.value) return ''
    return isAdrDir(node) ? cwd.value : ''
  },
  (dir) => {
    if (dir) agentsStore.setAgentSpace(dir)
  },
  { immediate: true },
)

/**
 * 空态那句话：目录自述了可新建类型时与下方 CTA **同源**（类型自己的 title）——
 * 「暂无子目录」是目录浏览口径，打开「技能」页的用户在找技能，不是在找子目录；
 * 一句话和按钮各说各话会让空态读起来像两个页面。不可新建的目录保持原口径。
 */
const emptyListText = computed(() => {
  const title = creatableType.value?.title
  if (title) return `还没有${title}`
  return selectedName.value ? '此目录为空' : '暂无子目录'
})

// ==================== 空目录自动备好一张草稿 ====================
//
// 只有**已加载完成、确实为空**的可新建目录才自动铺草稿（新用户引导）；已有条目的
// 目录默认保持「列表 + 空详情」，草稿只由用户点新建 / Ctrl+N / 命令面板打开。
//
// 自述与条目必须同源：一次 list 回执同时更新 items、cwdNode、cwdAddr；只有
// `cwdAddr === cwd` 才认这份自述，且 loading / loadError 期间不把空数组当结果。
// 类型仍只来自 `creatableType`（它内部也核同源），不出现任何资源类型名。
//
// 深链在 list 之后还要 select / stat 落位，因此仅看 selectedNode 不够；pinnedAtAddr
// 覆盖整个到达态，避免慢 stat 时被草稿抢走。每个目录只自动开一次，清空选中或删掉
// 条目不会让草稿「复活」。schema 驱动的选择器页（如插件市场）同样不自动开。
let autoDraftDone = false
/** undefined = 没有待处理的明确新建；null = 当前页；字符串 = 目标目录。 */
let pendingNewTarget: string | null | undefined
const autoDraftContext = computed(() => ({
  dir: cwd.value,
  selfAddr: cwdAddr.value,
  itemCount: items.value.length,
  loading: loading.value,
  loadError: loadError.value,
  selected: selectedNode.value,
  deepLinked: pinnedAtAddr.value,
  type: creatableType.value,
}))
watch(
  autoDraftContext,
  (ctx, prev) => {
    if (prev && prev.dir !== ctx.dir) autoDraftDone = false
    if (pendingNewTarget !== undefined) return
    if (autoDraftDone || ctx.loading || ctx.loadError || ctx.selfAddr !== ctx.dir) return
    // 自动草稿只对「点新建会开一张草稿页」的类型成立（判据同 `useAdr.startNew`：
    // `direct` 的类型点新建就**直接落成**）。对它们自动新建等于「点开一个空目录
    // 就被塞进一个真房间」——那是替用户做决定，不是引导。
    if (!ctx.type || ctx.type.direct || isSchemaDrivenExt(ctx.type.node_ext ?? ctx.type.ext)) return
    if (ctx.itemCount > 0 || ctx.selected || ctx.deepLinked) return
    autoDraftDone = true
    startNew()
  },
  { immediate: true },
)

// ==================== 未保存离开拦截 ====================
// 详情渲染器（表单 / 文本）在编辑时上抛 dirty。切换节点/目录、钻入、新建这些
// 「离开当前详情」的动作先过一道闸：有改动就弹确认，避免静默丢弃编辑现场。
const detailDirty = ref(false)
const pendingLeave = ref(false)
let queuedLeave: (() => void) | null = null
let leaveResolver: ((allowed: boolean) => void) | null = null

function onDetailDirty(dirty: boolean) {
  detailDirty.value = dirty
  if (dirty) clearTestResult()
}

function resetLeave() {
  queuedLeave = null
  pendingLeave.value = false
  const resolve = leaveResolver
  leaveResolver = null
  resolve?.(false)
}

// 兜底：任何路径导致的详情节点切换（含保存后 select、自动草稿、后端收敛）都清掉
// 上一节点的 dirty，避免把旧编辑态带进新详情、在下次离开时误弹确认。
watch(
  () => selectedNode.value?.path ?? selectedNode.value?.id,
  () => {
    detailDirty.value = false
    resetLeave()
  },
)

/** 离开当前详情前先过闸；无改动直接执行，有改动则暂存动作并弹确认 */
function guardLeave(action: () => void) {
  if (!detailDirty.value) {
    action()
    return
  }
  queuedLeave = action
  pendingLeave.value = true
}

/** 路由宿主用它拦截浏览器 Back/Forward；控件只提供确认，不关心路由实现。 */
function confirmRouteLeave(): Promise<boolean> {
  if (!detailDirty.value) return Promise.resolve(true)
  pendingLeave.value = true
  return new Promise((resolve) => {
    leaveResolver = resolve
  })
}

function confirmLeave() {
  pendingLeave.value = false
  detailDirty.value = false
  const action = queuedLeave
  queuedLeave = null
  const resolve = leaveResolver
  leaveResolver = null
  action?.()
  resolve?.(true)
}

function cancelLeave() {
  resetLeave()
}

/** 用户点「新建」：也是离开当前详情，过闸；自动备草稿不经过这里 */
function startNewFromButton() {
  if (loading.value || saving.value || actionBusy.value) return
  guardLeave(() => startNew())
}

/**
 * 取消草稿：回到本目录的空态 / 列表。
 *
 * 没有它，全屏的新建表单是条死路——中栏被收栏判据收起后，用户想放弃只能
 * 切去别的目录再切回来（而切回来自动草稿又铺一张）。取消不算「离开地址」，
 * 但仍过未保存闸：草稿里填了一半的内容与切走同样会被丢弃。
 */
function cancelDraft() {
  if (saving.value || actionBusy.value) return
  guardLeave(() => clearSelection())
}

/**
 * 全局「新建」请求（Ctrl+N / 命令面板）。
 *
 * 那两个入口只 push 到类别目录；当目录里已经选中一项时，路由原地不动。
 * 已有条目的目录不再自动铺草稿，因此这里让当前工作台直接执行与按钮同一条
 * 路径（含未保存离开闸）。请求带地址时只认自己的目录，避免跳转途中别页抢先
 * 铺出错误的草稿。
 */
function flushPendingNewResource() {
  if (pendingNewTarget === undefined) return
  const target = pendingNewTarget
  if (target && target !== cwd.value) return
  if (loading.value || loadError.value || cwdAddr.value !== cwd.value) return
  pendingNewTarget = undefined
  if (canCreate.value) startNewFromButton()
}

watch(
  [cwd, cwdAddr, canCreate, loading, loadError],
  flushPendingNewResource,
  { immediate: true },
)

function onNewResourceRequest(e: Event) {
  pendingNewTarget = (e as CustomEvent<string | undefined>).detail ?? null
  flushPendingNewResource()
}

function onBeforeUnload(event: BeforeUnloadEvent) {
  if (!detailDirty.value) return
  event.preventDefault()
  event.returnValue = true
}

const now = ref(Date.now())
let relativeClock: number | undefined

function syncRelativeClock() {
  now.value = Date.now()
}

onMounted(() => {
  window.addEventListener(NEW_RESOURCE_EVENT, onNewResourceRequest)
  window.addEventListener('beforeunload', onBeforeUnload)
  document.addEventListener('visibilitychange', syncRelativeClock)
  relativeClock = window.setInterval(syncRelativeClock, 60_000)
})
onBeforeUnmount(() => {
  window.removeEventListener(NEW_RESOURCE_EVENT, onNewResourceRequest)
  window.removeEventListener('beforeunload', onBeforeUnload)
  document.removeEventListener('visibilitychange', syncRelativeClock)
  if (relativeClock !== undefined) window.clearInterval(relativeClock)
  pendingNewTarget = undefined
  resetLeave()
})

// ==================== 钻入（emit，宿主决定呈现） ====================

/**
 * 点左栏某项。
 *
 * 两种形态，由**地址结构**决定（`useAdr.atMountLevel`，前端不持有类别清单）：
 *
 * - **挂载层**（绑定地址是 `<根>` 的直接子节点，如 `<根>/agent`）：左栏是
 *   **类别清单**（当前挂载高亮）——点一下 = 换到那个类别的地址页；
 * - 其余：左栏是绑定地址的子目录——点一下就地切换当前目录，不产生新页面。
 *
 * 差别只在「这一栏的东西住在谁的下面」：换类别必须换地址（类别不是当前目录的
 * 子目录，没有可重置的选中态），而子目录切换是同一个地址内的浏览。
 */
function onRailSelect(key: string) {
  if (atMountLevel.value) return guardLeave(() => emit('open', adrJoin(adrRoot(), key)))
  return guardLeave(() => void selectDir(key))
}

/**
 * 点中栏列表项：文件 → 选中（右栏详情）；目录 → 钻入其数据地址
 * （emit `open`，宿主通常 push 一个新地址页，同一控件承接）。
 */
function onItemClick(n: AdrItem) {
  // 点当前已选项不算离开（只是重读同一详情），无需确认
  if (!isAdrDir(n)) {
    if (selectedId.value === n.id) return void select(n)
    return guardLeave(() => void select(n))
  }
  // 钻入目录 = 浏览那一层的内部（`browse`）；不带它，地址页会按「打开这一项」处理。
  guardLeave(() => emit('open', n.path, undefined, false, true))
}

/**
 * 滚到底自动续页。
 *
 * 阈值取一屏的零头（200px）：**不等真正触底**，滚到快到底就开始取，
 * 用户基本感知不到等待；`loadMore` 内部有 `loadingMore` / `hasMore` 双闸门，
 * 滚动事件再密集也只会有一个在途请求。
 */
function onListScroll(e: Event) {
  const el = e.target as HTMLElement | null
  if (!el) return
  if (el.scrollHeight - el.scrollTop - el.clientHeight < 200) void loadMore()
}

// ==================== 键盘（绑定声明在这里，机制在 useHotkeys） ====================

const listRef = ref<HTMLElement | null>(null)
const focusedPath = ref('')

async function refresh(event?: Event) {
  const trigger = event?.currentTarget as HTMLElement | null
  const restoreFocus = Boolean(trigger && document.activeElement === trigger)
  try {
    await refreshAdr()
  } finally {
    if (restoreFocus && trigger?.isConnected && document.activeElement === document.body) {
      await nextTick()
      trigger.focus({ preventScroll: true })
    }
  }
}

/**
 * 焦点是否落在这份列表里。
 *
 * ↑↓ 是**列表局部的键**，不是全局的：焦点在详情栏、在聊天输入框时把它抢走会直接
 * 破坏滚动/输入。判据因此是「焦点在本控件的列表容器内」，而不是「本页是 VDFS 页」。
 */
function listHasFocus(): boolean {
  const active = document.activeElement
  return Boolean(active && listRef.value?.contains(active))
}

function onListFocusIn(event: FocusEvent) {
  const target = (event.target as HTMLElement | null)?.closest<HTMLElement>('[data-path]')
  if (target?.dataset.path) focusedPath.value = target.dataset.path
}

const listPaths = computed(() => {
  const paths = new Set<string>()
  if (treeMode.value) {
    const visit = (nodes: AdrTreeNodeData[]) => {
      for (const node of nodes) {
        paths.add(node.item.path)
        visit(node.children)
      }
    }
    visit(treeNodes.value)
  } else {
    for (const node of filteredItems.value) paths.add(node.path)
  }
  return paths
})

function hasListPath(path: string): boolean {
  return listPaths.value.has(path)
}

/** roving tabindex：整份长列表只保留一个 Tab 停靠点。 */
function isListTabStop(path: string, first: boolean): boolean {
  if (focusedPath.value && hasListPath(focusedPath.value)) return focusedPath.value === path
  if (selectedId.value && hasListPath(selectedId.value)) return selectedId.value === path
  return first
}

function isTreeTabStop(path: string, first: boolean): boolean {
  return isListTabStop(path, first)
}

watch(filteredItems, (nodes) => {
  if (treeMode.value || !focusedPath.value) return
  if (!nodes.some((node) => node.path === focusedPath.value)) focusedPath.value = ''
})

watch(treeNodes, () => {
  if (!treeMode.value || !focusedPath.value) return
  if (!listPaths.value.has(focusedPath.value)) focusedPath.value = ''
})

watch([cwd, treeMode], () => {
  focusedPath.value = ''
})

watch(selectedId, (id) => {
  if (id && !focusedPath.value) focusedPath.value = id
})

/**
 * 焦点在卡片之间移动（不改变选中）。
 *
 * 只挪焦点、不开详情，是 listbox 的常规分工：移动是浏览，`Enter` 才是决定。
 * 焦点越界时**停住**不绕回：长列表里绕回会把人甩到看不见的位置。
 */
function focusCardAt(index: number) {
  const selector = treeMode.value ? '.tree-node' : '.vdfs-card'
  const cards = Array.from(listRef.value?.querySelectorAll<HTMLElement>(selector) ?? [])
  if (cards.length === 0) return
  const target = cards[Math.min(cards.length - 1, Math.max(0, index))]
  focusedPath.value = target.dataset.path ?? ''
  target.focus()
}

function moveCardFocus(step: number) {
  const selector = treeMode.value ? '.tree-node' : '.vdfs-card'
  const cards = Array.from(listRef.value?.querySelectorAll<HTMLElement>(selector) ?? [])
  if (cards.length === 0) return
  const active = document.activeElement as HTMLElement | null
  const at = active ? cards.indexOf(active) : -1
  const next = at < 0 ? (step > 0 ? 0 : cards.length - 1) : Math.min(cards.length - 1, Math.max(0, at + step))
  focusCardAt(next)
}

useHotkeys('vdfs-workbench', [
  {
    id: 'rail-category',
    keys: 'mod+digit',
    group: '导航',
    label: '切到第 N 个类别（左栏顺序）',
    // 第 N 个类别不存在 ⇒ 这个数字还给浏览器（Ctrl+7 是切标签页）
    when: (e) => Number(e.key) >= 1 && Number(e.key) <= navItems.value.length,
    run: (e) => {
      const it = navItems.value[Number(e.key) - 1]
      if (it) onRailSelect(it.key)
    },
  },
  {
    id: 'list-down',
    keys: 'down',
    group: '资源列表',
    label: '下一条',
    when: listHasFocus,
    run: () => moveCardFocus(1),
  },
  {
    id: 'list-up',
    keys: 'up',
    group: '资源列表',
    label: '上一条',
    when: listHasFocus,
    run: () => moveCardFocus(-1),
  },
  {
    id: 'list-home',
    keys: 'home',
    group: '资源列表',
    label: '第一项',
    when: listHasFocus,
    run: () => focusCardAt(0),
  },
  {
    id: 'list-end',
    keys: 'end',
    group: '资源列表',
    label: '最后一项',
    when: listHasFocus,
    run: () => focusCardAt(Number.MAX_SAFE_INTEGER),
  },
])

/**
 * 详情「浏览内部」/ open-container：钻入容器目录的数据地址
 * （emit `open`）。智能体节点本身是**叶子**（点击 = 聊天详情，语义不变）；
 * 其内部结构挂在**同名目录路径**之下（`<id>/subagent`、`<id>/workdir`）。
 *
 * 具体实现已下沉到**动作声明**：定义里的 `open-container` 是
 * `execute = client` + `effects: [{kind: "open"}]`，由 `onAction` 统一执行
 * （`open` 缺省地址 = 当前选中节点自己的地址）。
 */

// ==================== 详情装配 ====================

/** 详情骨架的字段行数（表单详情一般是 4-6 行，取中间偏少，避免满载时反而更长） */
const DETAIL_SKELETON_ROWS = 5

/**
 * 右栏是否有可看的东西（供容器判「列表为空时能否收起中栏」）：有选中项且有渲染器，
 * 或详情正在加载。**「已选中但渲染器未登记」不算**——那种情况右栏最终落在占位符
 * 上，保留中栏反而给了用户换一个选项的余地。
 */
const hasDetail = computed(() => {
  if (loadingDetail.value || detailLoadError.value) return true
  return Boolean(selectedNode.value && rendererComp.value)
})

/**
 * 右栏那张详情是不是**新建草稿**——收栏判据的最后一环（见
 * `common/Workbench.vue` 的 `showList`），也是「取消新建」出口的显隐判据。
 *
 * 判据取 `isAdrDraft`（**没有 path**），与资源类型无关：模型 / 技能 / 智能体的
 * 草稿都该让中栏，而那些类型各有自己的 `ext`，按类型判必然漏。
 *
 * **必须真有选中的节点**：`isAdrDraft(null)` 为真（没有 path），若不限定
 * 「选中了一项」，空详情（「从左侧选择一项」）也会被当成草稿——取消按钮
 * 会挂在根本没有草稿的页面上。
 */
const isDraftSelected = computed(
  () => Boolean(selectedNode.value) && isAdrDraft(selectedNode.value),
)

/** 当前渲染器组件（未登记 → null，视图回退占位） */
const rendererComp = computed(() => {
  if (!selectedNode.value) return null
  return getAdrRenderer(resolveAdrRenderer(selectedNode.value)) ?? null
})

/**
 * 渲染器数据：form → 字段值对象；文本类（含 message 的正文）→ 文本；
 * `schema` 类（插件市场）→ 节点自述里的候选；其余 → 不传。
 *
 * 市场是一张草稿页（没有落盘、没有正文），候选由后端随 `new_type.schema` 下发，
 * 因此取 `selectedNode.schema` 而不是 `nodeText`。外观面板的正文是
 * `ui_prefs` 下发的 JSON 配置文本，组件自行 parse。
 */
const rendererData = computed<unknown>(() => {
  const r = renderer.value
  if (isFormRenderer(r)) return formData.value
  if (r && rendererReadsNodeSchema(r)) return selectedNode.value?.schema
  if (r && rendererReadsNodeText(r)) return nodeText.value
  return null
})

const rendererRef = ref<{ markSaved?: () => void; currentTitle?: () => string } | null>(null)

/**
 * 详情动作的**唯一执行入口**（渲染器只发 `action(id, payload)`，不认识执行方式）。
 *
 * 按动作声明里的 `execute` 分两类执行（见 `DetailAction` 文档）：
 * - `client`：纯前端行为，直接执行声明里的 `effects`（如「进入下一级」= 打开
 *   当前节点地址页），**不打扰后端**；
 * - `server`（缺省）：送节点动作，后端执行后按回执的 `data.effects` 收尾。
 *
 * 机制动词就地收口：`save`（字段 / 正文在渲染器里，序列化后写回）。其余动作
 * 原样转发；是否先确认只按后端声明的 `style` 判断，前端不认识任何具体动作。
 */
function onAction(id: string, payload?: unknown, file?: File) {
  if (file) {
    void runPackAction(id, file, payload)
    return
  }
  if (id === 'save') {
    onSaveAction(payload)
    return
  }
  const declared = declaredActionOf(selectedNode.value, id)
  if (declared && declared.style.split(/\s+/).includes('danger')) {
    const node = selectedNode.value
    if (!node) return
    // 冻结目标：确认框打开期间选中项可能变化，动作仍须落在点击时那一项上。
    pendingAction.value = { node, id, payload, label: declared.label || id }
    return
  }
  const clientEffects = clientActionEffectsOf(selectedNode.value, id)
  if (clientEffects) {
    void applyEffects(clientEffects)
    return
  }
  if (payload === undefined) void runAction(id)
  else void runAction(id, payload)
}

/**
 * 渲染器自报的后续动作（它自己完成的事，如首条消息创建成功）。
 *
 * 与后端回执的 `data.effects` 走同一个执行入口；事件是单个 effect，这里归一
 * 成列表交给 `applyEffects`。
 *
 * ⚠️ 一次交互可能连发**多个有序** effect（如智能体首条消息创建成功：`refresh-list`
 * 紧跟 `select`）。`applyEffects` 的顺序保证只在**同一次调用**内成立；若每个事件
 * 各自 `void applyEffects([effect])`，后一个会和前一个的 `refresh` 并发，`select`
 * 在清单还没填上新项时去找目标 → 新建后「没有任何一项被选中」。
 * 用一条 promise 链把跨事件的到达顺序串成执行顺序：后一个必须等前一个跑完。
 */
let effectChain: Promise<void> = Promise.resolve()
function onEffect(effect: AdrActionEffect) {
  if (!effect) return
  effectChain = effectChain.then(() => applyEffects([effect]))
}

/**
 * `save` 动作：按渲染器的数据形态序列化，再写回。
 *
 * 表单渲染器交来的是 `{fields, ...定义载荷}`；其余渲染器交来的就是正文 / 选中项。
 * 「有没有额外载荷」看 `fields` 之外是否还有键——这是**形状判定**，不是动作判定。
 */
function onSaveAction(payload?: unknown): void {
  const r = renderer.value
  const sourceNode = selectedNode.value
  const sourceDraftSeq = draftSeq.value
  const extra =
    payload && typeof payload === 'object' && !Array.isArray(payload)
      ? { ...(payload as Record<string, unknown>) }
      : null
  let done: Promise<boolean>
  if (isFormRenderer(r)) {
    const fields =
      extra && extra.fields && typeof extra.fields === 'object'
        ? (extra.fields as Record<string, unknown>)
        : (extra ?? {})
    if (extra) delete extra.fields
    done = extra && Object.keys(extra).length
      ? runAction('save', { ...extra, fields })
      : saveFields(fields)
  } else if (r && rendererReadsNodeSchema(r)) {
    // 市场这类选择器页：候选在 `schema`，保存载荷是用户选中的项；写回当前
    // 目录由 `write` 按草稿规则完成（无需读正文，见 useAdr.write）
    done = write(extra ?? {})
  } else if (r && rendererPayloadIsText(r)) {
    // 外观面板：载荷已是偏好配置的 JSON 文本，原样写回
    done = write(typeof payload === 'string' ? payload : String(payload ?? ''))
  } else if (typeof payload === 'string') {
    // 文本渲染器：交回的就是编辑器里的正文
    done = write(payload)
  } else {
    done = saveText()
  }
  // 保存成功后 renderer 重新读入同一节点，身份门闩不会重跑预填 ⇒ 表单基线仍停在旧值，
  // dirty 会误留。显式把新值树立为基线，dirty 归零，避免保存后又弹「放弃修改」。
  void done.then((ok) => {
    if (!ok || !sourceNode) return
    const current = selectedNode.value
    const sameSelection = isAdrDraft(sourceNode)
      ? current === sourceNode && draftSeq.value === sourceDraftSeq
      : current?.path === sourceNode.path
    if (!sameSelection) return
    rendererRef.value?.markSaved?.()
    detailDirty.value = false
  })
}

/** 后端/机制声明的动作：只按 id 查元数据（文案 / 样式 / 载荷），不解释动作语义。 */
function declaredActionOf(node: AdrItem | null, id: string): DetailAction | undefined {
  const list = declaredActionsOf(node as any)
  return list.find((action) => action.id === id)
}

/** 待确认的危险动作：目标、动作键与载荷都取自点击时的后端声明。 */
interface PendingAction {
  node: AdrItem
  id: string
  payload?: unknown
  label: string
}
const pendingAction = shallowRef<PendingAction | null>(null)
const pendingActionMessage = computed(() => {
  const pending = pendingAction.value
  if (!pending) return ''
  // 危险动作的确认必须点名目标：同名资源成排时（如一批「智能体 · xxx」智能体），
  // 只说「确定执行删除」用户无从核对要删的是哪一个。目标取点击时冻结的节点。
  const target = pending.node.title.trim()
  return target
    ? `确定对「${target}」执行「${pending.label}」？此操作无法撤销。`
    : `确定执行「${pending.label}」？此操作无法撤销。`
})

function confirmAction() {
  const pending = pendingAction.value
  pendingAction.value = null
  if (pending) void runAction(pending.id, pending.payload, pending.node)
}

function cancelAction() {
  pendingAction.value = null
}

defineExpose({ confirmRouteLeave })

// ==================== 列表项展示 ====================
//
// 卡片上那几个可见元素取什么值（状态点 / 状态文案 / 徽标 / 标签 / 图标），
// 一律查 `registry/adrCards` —— 那五条映射每条都带着「不许回退」的约定，
// 规则与实现放在同一处才钉得住，也才测得动。本控件不再持有它们的任何一份副本。
//
// 注：**状态点画不画**由节点自己声明（`status` 为空串 = 该资源没有运行态），
// 判据在模板里就是 `:show-status="Boolean(n.status)"`，不进注册表。
</script>

<style scoped>
/* ============== 新建（本栏唯一主操作） ============== */
/* 填充主题色：与同排的次要图标按钮（透明底）拉开层级。
   尺寸沿用 `.icon-btn` 的 2rem 方形，故两者基线对齐、不撑高 header。 */
.new-btn {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 2rem;
  height: 2rem;
  border: none;
  border-radius: var(--radius-md);
  background: var(--accent);
  color: var(--text-on-accent);
  cursor: pointer;
  transition: background-color var(--motion-fast) var(--motion-ease);
}
.new-btn:hover:not(:disabled) {
  background: var(--accent-hover);
}
.new-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.refresh-btn.is-loading svg {
  animation: refresh-spin 0.9s linear infinite;
}
.refresh-btn.is-loading:disabled {
  opacity: 0.75;
  cursor: progress;
}
@keyframes refresh-spin {
  to { transform: rotate(360deg); }
}

/* ============== 筛选 ============== */
.vdfs-filter {
  position: relative;
  display: flex;
  align-items: center;
  padding: 0.4rem 0.5rem 0.2rem;
  flex-shrink: 0;
}

.vdfs-filter-input {
  box-sizing: border-box;
  width: 100%;
  min-height: 2rem;
  padding: 0.3rem 1.6rem 0.3rem 0.6rem;
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  background: var(--surface-sunken);
  color: var(--text-primary);
  font-size: 0.78rem;
  font-family: inherit;
}
.vdfs-filter-input:focus {
  outline: none;
  border-color: var(--accent);
}
.vdfs-filter-input::placeholder {
  color: var(--text-muted);
}
/* 去掉 type=search 的原生清除叉：自绘的 × 才有焦点态与主题色 */
.vdfs-filter-input::-webkit-search-cancel-button {
  display: none;
}

.filter-clear {
  position: absolute;
  right: 0.65rem;
  width: 1.5rem;
  height: 1.5rem;
  display: flex;
  align-items: center;
  justify-content: center;
  border: none;
  border-radius: var(--radius-full);
  background: transparent;
  color: var(--text-muted);
  font-size: 0.9rem;
  line-height: 1;
  cursor: pointer;
}
.filter-clear:hover {
  background: var(--surface-hover);
  color: var(--text-primary);
}

/* 空态里的动作：恢复路径（清除筛选）与引导入口（新建）共用一个原子。
   不能只有一个说明而没有出口。 */
.empty-action {
  min-height: 2rem;
  margin-top: 0.5rem;
  padding: 0.3rem 0.85rem;
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  background: transparent;
  color: var(--text-secondary);
  font-size: 0.78rem;
  cursor: pointer;
}
.empty-action:hover:not(:disabled) {
  background: var(--surface-hover);
  color: var(--text-primary);
}

/* 主操作（新建第一个 X）：与本栏右上角那个「新建」同色，
   两处说的是同一件事，不应有两种视觉层级 */
.empty-action.primary {
  border-color: var(--accent);
  background: var(--accent);
  color: var(--text-on-accent);
}
.empty-action.primary:hover:not(:disabled) {
  background: var(--accent-hover);
  border-color: var(--accent-hover);
  color: var(--text-on-accent);
}
.empty-action:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

/* ============== 列表 ============== */
.vdfs-list-region {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.vdfs-list {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 0.25rem 0;
}

.vdfs-action-result {
  flex-shrink: 0;
  display: flex;
  align-items: flex-start;
  gap: 0.5rem;
  margin: 0.5rem 1rem 0;
  padding: 0.55rem 0.75rem;
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  font-size: 0.78rem;
  line-height: var(--line-height-normal);
}
.vdfs-action-result p {
  margin: 0;
  overflow-wrap: anywhere;
}
.vdfs-action-result.is-success {
  border-color: var(--accent);
  color: var(--accent);
  background: var(--accent-subtle-bg);
}

/* 详情读取失败与有界列表的续页入口 */
.vdfs-detail-error {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.65rem;
  padding: 1rem;
  color: var(--danger-fg);
  font-size: 0.78rem;
  text-align: center;
}
.vdfs-detail-error p {
  margin: 0;
}
.list-more {
  display: flex;
  flex-direction: column;
  align-items: center;
  flex-shrink: 0;
  padding: 0.75rem 0 1rem;
}
.more-btn {
  min-height: 2rem;
  padding: 0.35rem 1rem;
  border: 1px solid var(--border-default);
  border-radius: 999px;
  background: transparent;
  color: var(--text-secondary);
  font-size: 0.8125rem;
  cursor: pointer;
}
.more-btn:hover:not(:disabled) {
  background: var(--surface-hover);
}
.more-btn:disabled {
  opacity: 0.5;
  cursor: default;
}
.list-more-error {
  margin: 0 0 0.35rem;
  font-size: 0.72rem;
  color: var(--danger-fg);
  text-align: center;
}

.more-hint {
  font-size: 0.8125rem;
  color: var(--text-muted);
}

/* 草稿态的「取消新建」条（全屏新建表单的退路，见模板） */
.draft-bar {
  flex-shrink: 0;
  display: flex;
  justify-content: flex-start;
  padding: 0.5rem 1rem 0;
}
.draft-cancel {
  min-height: 2rem;
  padding: 0.35rem 0.9rem;
  border: 1px solid var(--border-default);
  border-radius: 999px;
  background: transparent;
  color: var(--text-secondary);
  font-size: 0.8125rem;
  cursor: pointer;
}
.draft-cancel:hover:not(:disabled) {
  background: var(--surface-hover);
}
.draft-cancel:disabled {
  opacity: 0.5;
  cursor: default;
}

/* 空态里的失败说明（列表加载失败 ≠ 目录为空，见模板） */
.prompt-error {
  margin: 0;
  font-size: 0.78rem;
  color: var(--danger-fg);
}

/* ============== 占位 ============== */
.placeholder-notice {
  max-width: 22rem;
  text-align: center;
  color: var(--color-tag-warn-fg);
  line-height: 1.5;
}

.vdfs-placeholder {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 0.35rem;
  padding: 1.5rem;
  color: var(--text-muted);
  font-size: 0.85rem;
  text-align: center;
}

.placeholder-icon {
  width: 2.25rem;
  height: 2.25rem;
  margin-bottom: 0.35rem;
  color: var(--text-disabled);
}

.placeholder-title {
  margin: 0;
  font-size: var(--font-size-base);
  font-weight: var(--font-weight-medium);
  color: var(--text-secondary);
}

.placeholder-hint {
  margin: 0;
  font-size: var(--font-size-sm);
  color: var(--text-muted);
}

.placeholder-tip {
  margin: 0.35rem 0 0;
  font-size: var(--font-size-xs);
  color: var(--text-muted);
  padding: 0.2rem 0.55rem;
  border: 1px solid var(--border-default);
  border-radius: var(--radius-full);
  background: var(--surface-sunken);
}

/* 详情骨架：内边距与 DetailShell 默认形态对齐（0.75rem 1rem），
   故骨架与真实详情的内容起点一致，加载完成时不横向跳位 */
.vdfs-detail-skeleton {
  display: flex;
  flex-direction: column;
  gap: 0.85rem;
  padding: 0.75rem 1rem;
}

@media (pointer: coarse) {
  .new-btn {
    width: 2.75rem;
    height: 2.75rem;
  }

  .vdfs-filter-input {
    min-height: 2.75rem;
    padding-right: 2.4rem;
    font-size: 1rem;
  }

  .filter-clear {
    right: 0.35rem;
    width: 2.75rem;
    height: 2.75rem;
  }

  .empty-action,
  .more-btn {
    min-width: 2.75rem;
    min-height: 2.75rem;
  }
}
</style>
