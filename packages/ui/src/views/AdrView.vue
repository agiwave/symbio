<!--
  AdrView — VDFS 地址页（路由宿主，全 App 唯一的资源页宿主）

  本文件只做**两个地址概念之间的映射与装配**，三栏渲染与数据全部在三栏
  控件 `AdrWorkbench`（唯一实现）里：

  - **数据地址 → 浏览器地址**：`/` ↔ `<根>`（首页）；
    `/<dir…>` ↔ `<根>/<dir…>`（push 出来的地址页，如智能体内部
    `<根>/agent/<id>`）。两者是不同概念，本页只负责换算，数据加载
    由控件按绑定地址自取；
  - **首页**（绑 `<根>`）：左下角注入系统目录入口；
  - **有 push 来源的子地址页**（用户钻进的页面，地址深过一级类别）：左上角
    注入返回键——**回到 push 来源页**（浏览器历史 back），不是父目录。冷启动
    落点（智能体目录，守卫 `replace` 进去、无来源）、深链直开、以及**左栏切类别**
    得到的一级页（`/<挂载名>`）都不显示——那都是平级落点，不是「进入子页」。

  控件对绑定的是 `<根>` 还是 `<根>/agent/<id>` 毫无感知：左栏 = 绑定地址
  的子目录导航，点左栏项中栏切换内容，点列表项右栏出详情——首页与内部
  管理页因此是**同一个控件、同一份数据逻辑**（useAdr），只有绑定地址不同。

  本页是全 App **唯一**的资源页：VDFS 按**路径与访问位**组织资源，
  导航来自 `<根>` 的子目录清单，能力来自 r/w/l/t。新增一类资源只需后端
  实现动作分发并挂载（`<根>/<插件名>/…` 是唯一地址），前端零开发。
  规范：docs/003-design/009-资源树规范.md。

  ## S11 UI 约定

  - **列表顶部不出现面包屑**：路径即导航，层级靠左栏切目录 + 中栏点目录钻入 +
    左上角返回键逐级上溯；
  - **列表头不出现「新建目录」按钮**：新建 = 新建一种类型（由节点
    `new_type` 声明，至多一个），多于一条入口时先选入口再命名（在右栏详情区完成）；
  - **「浏览内部」/ open-container = push 页面**：进入节点同名目录地址，
    由同一个 AdrView 承接；返回键逐级回到出发点。
-->
<template>
  <AdrWorkbench
    ref="workbenchRef"
    :key="reloadKey"
    :addr="boundAddr"
    :select="focus"
    :detail-only="detailOnly"
    @open="onOpen"
  >
    <template #rail-header>
      <!--
        页面**最左上角**这一格在首页/一级页是命令面板入口，深页面则是返回键。
        不放品牌 logo（主窗口菜单栏已有一枚，侧栏再来一枚是同屏重复）。

        返回键做成**整行的导航件**（占满侧栏宽 + 下方一条分隔线），而不是挤在
        56px 里的描边小胶囊——后者既塞不下「返回」二字，又和一排 40px 图标
        按钮互相打架。分隔线把它与下面的类别列表分开，读作窗口级的导航件。
      -->
      <button v-if="showBack" class="rail-back" title="返回" aria-label="返回" @click="goBack">
        <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
          <polyline points="15 18 9 12 15 6" />
        </svg>
      </button>
      <button
        v-else
        class="rail-command"
        title="命令面板（Ctrl/Cmd+K）"
        aria-label="打开命令面板"
        aria-keyshortcuts="Control+k Meta+k"
        @click="emit('open-command-palette')"
      >
        <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
          <circle cx="11" cy="11" r="6.5" />
          <path d="m16 16 4 4" />
        </svg>
      </button>
    </template>

    <!-- 左下角：系统目录切换（首页与地址页通用入口） -->
    <template #rail-footer>
      <HomedirEntry @reloaded="onHomedirReloaded" />
    </template>

    <!-- 专注详情页（后端 effect 声明）：顶部只留返回键，不展开资源浏览器。 -->
    <template #detail-bar>
      <button class="detail-back" title="返回" aria-label="返回" @click="goBack">
        <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
          <polyline points="15 18 9 12 15 6" />
        </svg>
        <span class="detail-bar-label">返回</span>
      </button>
    </template>
  </AdrWorkbench>

  <!-- 专注详情（「编辑 / 状态」等 detail effect）以**弹出页面**呈现：底层页面原样
       留在下面，关闭即回到原处——不 push 路由，所以原页面的选中态、列表与聊天
       现场都不会丢。内容仍由同一个工作台按「父目录 + 选中项」自取，前端不认识
       任何业务名。 -->
  <Teleport to="body">
    <div v-if="detailPopup" class="detail-popup" role="dialog" aria-modal="true">
      <AdrWorkbench
        ref="popupRef"
        :addr="detailPopup.addr"
        :select="detailPopup.select"
        detail-only
        @open="onPopupOpen"
      >
        <template #detail-bar>
          <button class="detail-back" title="返回" aria-label="返回" @click="closeDetailPopup">
            <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <polyline points="15 18 9 12 15 6" />
            </svg>
            <span class="detail-bar-label">返回</span>
          </button>
        </template>
      </AdrWorkbench>
    </div>
  </Teleport>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'
import { onBeforeRouteLeave, onBeforeRouteUpdate, useRoute, useRouter } from 'vue-router'
import AdrWorkbench from '@/components/adr/AdrWorkbench.vue'
import HomedirEntry from '@/components/common/HomedirEntry.vue'
import { useAgentsStore } from '@/stores/agents'
import { adrAddrOf, adrBindingOf, adrBrowserPathOf, shouldShowBack } from '@/schemas/adrAddress'

const route = useRoute()
const router = useRouter()
const workbenchRef = ref<InstanceType<typeof AdrWorkbench> | null>(null)

/**
 * 弹出式专注详情（后端 effect 的 `detail` 声明）。
 *
 * 地址形态与地址页相同（父目录 + `?select=`），但不写浏览器地址：底层页面保持
 * 挂载，所以关闭弹层后选中态、列表位置与正在进行的智能体都不受影响。这正是
 * 「进入子页再返回」丢选中的反面——返回只是收起弹层。
 */
const detailPopup = ref<{ addr: string; select: string | null } | null>(null)
const popupRef = ref<InstanceType<typeof AdrWorkbench> | null>(null)
const emit = defineEmits<{ (e: 'open-command-palette'): void }>()

onBeforeRouteLeave(() => workbenchRef.value?.confirmRouteLeave() ?? true)
// `/:dir` 的目录切换复用同一路由组件，Back/Forward 触发的是 update 而非 leave。
onBeforeRouteUpdate(() => workbenchRef.value?.confirmRouteLeave() ?? true)

// ==================== 数据地址 ↔ 浏览器地址 ====================
//
// 换算规则在 `schemas/adrAddress`（唯一来源）：路由宿主不该持有第二份，
// 且那里才测得动（本文件依赖 vue-router / store / 子组件）。

/** 浏览器地址对应的数据地址：`/` → `<根>`；`/<dir…>` → `<根>/<dir…>` */
const addr = computed(() => adrAddrOf(route.params.dir as string | string[] | undefined))

/**
 * 到达后要顺带选中的**末段名**（`?select=`）。
 *
 * 只接受字符串；数组 / 缺省一律视为不选——形状不对时宁可落到目录页，也不猜。
 */
const querySelect = computed(() => {
  const s = route.query.select
  return typeof s === 'string' && s.trim() ? s : null
})

/** `?dir=1` = 明确要看这个地址的**内部**（`open-container` 那种「进入下一级」） */
const browseDir = computed(() => route.query.dir === '1')

/**
 * 控件绑定：**绑哪个目录 + 选中哪一项**（规则在 `schemas/adrAddress.adrBindingOf`）。
 *
 * 关键一条：`/agent/<id>`、`/model/<名字>` 这类**条目地址**绑的是它的父目录 +
 * 这一项本身，所以右栏是这一项自己的详情（智能体 = 对话页，模型 = 配置表单），
 * 而不是「把条目当目录打开，露出一个空页」。`?dir=1` 才浏览它的内部。
 */
const binding = computed(() =>
  adrBindingOf(addr.value, { select: querySelect.value, dir: browseDir.value }),
)

/** 绑定给控件的数据地址 */
const boundAddr = computed(() => binding.value.addr)

/** 到达后要选中的项：深链优先，其次是「打开这条地址本身」 */
const focus = computed(() => querySelect.value ?? binding.value.select)

/**
 * 专注详情页（`?detail=1`）：只铺一项的详情，不展开三栏浏览器。
 *
 * 保留深链形态（后端 effect 声明的 `detail` 现在走弹层，不写 URL）；旧地址仍能
 * 直接打开——同一个工作台按 `detail-only` 渲染，不另建第二套页面。
 */
const detailOnly = computed(() => route.query.detail === '1')

/**
 * 控件请求打开某地址：push 对应的浏览器地址（新地址页，同一个 AdrView +
 * 同一个控件承接；返回键回 push 来源页）。
 *
 * 带 `select` 时（打开文件）也把选中项写进 URL——刷新/返回后仍是同一个视图；
 * 路径与选中项都相同则不 push（避免同一地点在历史里叠两条）。
 */
function onOpen(target: string, select?: string, detail?: boolean, browse?: boolean) {
  if (detail) {
    detailPopup.value = { addr: target, select: select ?? null }
    return
  }
  const path = adrBrowserPathOf(target)
  const query: Record<string, string> = {}
  if (select) query.select = select
  // 钻入容器 = 浏览这一层，不是「打开这一项」；地址页的缺省语义是后者。
  if (browse) query.dir = '1'
  const same =
    path === route.path && querySelect.value === (select ?? null) && browseDir.value === Boolean(browse)
  if (same) return
  void router.push({ path, query })
}

/** 弹层里再打开一个地址：先收起弹层，再走正常地址页（深链仍是一个新页面）。 */
function onPopupOpen(target: string, select?: string, detail?: boolean, browse?: boolean) {
  detailPopup.value = null
  onOpen(target, select, detail, browse)
}

/**
 * 关闭弹层 = 返回原页面。配置表单改到一半时先过工作台的未保存闸，避免静默丢弃。
 */
async function closeDetailPopup() {
  const allowed = (await popupRef.value?.confirmRouteLeave()) ?? true
  if (allowed) detailPopup.value = null
}

// ==================== 返回键（有 push 来源的子页，左上角） ====================

/**
 * 返回键只在「真的从别处钻进子页」时显示（两个条件同时成立）。
 *
 * 冷启动落点是智能体目录——地址形状上是深页，但那是守卫 `replace` 进去的，
 * 没有来源页可返，并不是用户「进入子页面」；此时左上角必须空着。
 * `history.state.back` 非空才是 push 进来的证据。
 *
 * 另一个条件是**地址深过一级类别页**：左栏切类别（智能体 → 模型）走的是 push，
 * 天然有来源，但那是平级切换，不是钻入；`/<挂载名>` 一律不显示返回键。
 * 判据本体在 `schemas/adrAddress.shouldShowBack`，这里只喂路由与历史状态。
 *
 * `history.state` 不是 Vue 响应式源，靠 `route.fullPath` 的变化触发重算：
 * push / back 改变地址时连带更新它，原地 replace 到同一地址则不变。
 */
const showBack = computed(() =>
  shouldShowBack(route.fullPath, window.history.state?.back != null),
)

/**
 * 返回 = 回 **push 来源页**（浏览器历史 back），不是父目录——push 之前在哪个
 * 页面就回哪里。`showBack` 已保证「无来源时不显示这枚键」，这里的 `else` 只是
 * 同一判据的防御性兜底（深链直开万一被外部触发时仍有路回首页）。
 */
function goBack() {
  if (window.history.state?.back != null) router.back()
  else void router.push('/')
}

// ==================== 系统目录切换（左下角入口的联动） ====================

/** 切换系统目录后重挂控件（连接目标已变，数据整体重来） */
const reloadKey = ref(0)

async function onHomedirReloaded() {
  // 智能体清单来自远端实例，切换后必须重拉
  void useAgentsStore().refreshList()
  // 回首页（避免停留在某个「已失效」的地址页）
  if (route.path !== '/') void router.push('/')
  reloadKey.value++
}
</script>

<style scoped>
/*
 * 侧栏顶部两枚入口：一级页显示命令面板，深页面显示返回。两者共用整行导航件
 * 的视觉语言；命令入口只保留图标，返回键在深页面保持整行箭头。
 */
.rail-command {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 0.2rem;
  width: 100%;
  height: var(--workbench-bar-height);
  flex-shrink: 0;
  padding: 0;
  border: none;
  border-bottom: 1px solid var(--border-default);
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--font-size-xs);
  cursor: pointer;
  transition: background 0.12s ease, color 0.12s ease;
}
.rail-command:hover {
  background: var(--surface-hover);
  color: var(--text-primary);
}
.rail-command svg {
  width: 1.125rem;
  height: 1.125rem;
}

.rail-back {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 100%;
  height: var(--workbench-bar-height);
  flex-shrink: 0;
  padding: 0;
  border: none;
  border-bottom: 1px solid var(--border-default);
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  transition: background 0.12s ease, color 0.12s ease;
}

.rail-back:hover {
  background: var(--surface-hover);
  color: var(--text-primary);
}

.rail-back svg {
  width: 1.25rem;
  height: 1.25rem;
}

/* 弹出式专注详情：整页盖在当前页面之上，底层页面保持挂载。 */
.detail-popup {
  position: fixed;
  inset: 0;
  z-index: 40;
  display: flex;
  flex-direction: column;
  background: var(--surface-page);
}
.detail-popup :deep(.workbench) {
  height: 100%;
}

/* 专注详情页顶部条：返回键在左，当前项名字只做定位提示。 */
.detail-back {
  display: flex;
  align-items: center;
  gap: 0.4rem;
  height: calc(var(--workbench-bar-height) - 0.5rem);
  padding: 0 0.4rem;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--font-size-sm);
  cursor: pointer;
}
.detail-back:hover {
  background: var(--surface-hover);
  color: var(--text-primary);
}
.detail-back svg {
  width: 1.1rem;
  height: 1.1rem;
}
.detail-bar-label {
  color: var(--text-muted);
  font-size: var(--font-size-xs);
}
</style>
