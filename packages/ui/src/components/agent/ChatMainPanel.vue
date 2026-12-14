<template>
  <div class="chat-main-panel">
    <header v-if="hasActive" class="chat-header">
      <div class="header-left">
        <h2 class="agent-name" :title="store.activeTitle">{{ store.activeTitle }}</h2>
        <span v-if="store.isActiveWorking" class="status-working">● AI 处理中</span>
        <!-- 断连可见性（DE-020「还差什么」第 3 行）：状态来自**真实连接事件**
             （`services/connectionStatus` 是唯一写口），界面不拿定时器猜。
             `connecting` 只在启动的一瞬出现，与「断了、正在重连」是两件事。 -->
        <span
          v-if="connection !== 'connected'"
          class="status-offline"
          :class="{ 'is-retrying': connection === 'reconnecting' }"
          :title="connection === 'reconnecting' ? '与后端的连接已断开，正在自动重连' : '正在连接后端'"
        >
          {{ connection === 'reconnecting' ? '● 已断开，正在重连' : '● 正在连接' }}
        </span>
      </div>
      <div class="header-right">
        <!-- 本页动作区 = 「变更」+ 智能体自有动作（编辑 / 状态 / 进入下一级）+
             机制动作（删除）。三者**同排、同尺寸、同间距**——它们都是「作用于
             本页」的图标按钮，不该按数据来源分出两种视觉语言。

             变更抽屉开关：本智能体改过哪些文件（只读投影的出口）。点行打开的是
             **当前**文件——经既有 VDFS 树，不新建专属页面、不画 diff。

             ⚠️ 动作按钮直接排在 `.header-actions` 里，不能把 class 传给
             `AdrActions`：它是多根片段，外部 class 无处合并（Vue 会报
             `Extraneous non-props attributes` 并把它丢掉）。 -->
        <div v-if="hasActive" class="header-actions">
          <button
            class="header-btn"
            :class="{ 'is-active': changesOpen }"
            :aria-expanded="changesOpen"
            title="变更"
            aria-label="变更"
            :disabled="!hasActive"
            @click="changesOpen = !changesOpen"
          >
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
              <polyline points="14 2 14 8 20 8" />
              <line x1="8" y1="13" x2="16" y2="13" />
              <line x1="8" y1="17" x2="13" y2="17" />
            </svg>
          </button>
          <AdrActions
            v-if="merged.actions.length"
            :actions="merged.actions"
            :busy="merged.busy"
            @run="(a) => emit('action', a)"
          />
        </div>
      </div>
    </header>

    <div class="chat-body">
      <template v-if="!hasActive">
        <div class="no-agent">
          <p class="no-agent-title">未选择智能体</p>
          <p class="no-agent-desc">从左侧选择或创建一个智能体开始</p>
        </div>
      </template>

      <template v-else-if="loadError">
        <div class="load-error">
          <p class="load-error-icon">⚠</p>
          <p class="load-error-title">加载智能体历史失败</p>
          <p class="load-error-desc">{{ loadError }}</p>
          <div class="load-error-actions">
            <button class="load-error-btn primary" @click="reloadCurrent">重试</button>
            <button class="load-error-btn" @click="dismissError">忽略</button>
          </div>
        </div>
      </template>

      <template v-else-if="!messagesReady || currentLoadedId !== store.activeAdr">
        <div class="chat-loading">
          <p>正在加载智能体历史…</p>
          <!-- 没有进度通道（一次往返就是全部），只如实给「已等待 N 秒」；
               时间在动就说明没死，前 3 秒不报时（见 LoadingElapsed）。 -->
          <LoadingElapsed />
          <p class="chat-loading-hint">智能体较长时可能需要十几秒</p>
        </div>
      </template>

      <!-- 没有工作目录也是一段正常的智能体：照常打开转写与输入区。
           工作目录决定的是**文件工具的作用范围**，不是智能体能否存在；把它当打开
           智能体的前置条件，会让没有工具区的智能体点开只有「请选择目录」而看不到
           对话（用户实测）。目录仍可在下方选项栏里随时指定，只是不再挡路。 -->
      <template v-else>
        <div class="chat-with-banner">
          <!-- 历史加载失败后点「忽略」：不再假装消息全没了，常驻一条可重试的
               降级条，明确告诉用户「仅显示新消息」，并能一键重新加载。 -->
          <div v-if="historyDegraded" class="history-degraded" role="status">
            <span class="history-degraded-icon">⚠</span>
            <span class="history-degraded-text">智能体历史未能加载，当前仅显示新消息</span>
            <button class="history-degraded-btn" :disabled="historyReloading" @click="reloadCurrent">
              {{ historyReloading ? '重试中…' : '重新加载' }}
            </button>
            <button class="history-degraded-close" title="关闭提示" @click="historyDegraded = false">✕</button>
          </div>
          <ModelChatPanel
            :key="store.activeAdr || 'none'"
            :agent-adr="store.activeAdr || ''"
            :read-only="readOnly"
          />
        </div>
      </template>
    </div>

    <!-- 变更 = 与「编辑 / 状态」同一种**弹出页面**：整页盖在当前页之上，底层页面
         （含选中项与智能体现场）保持挂载，返回即原处。行由后端排好（路径 / 动作词 /
         轮号 / 次数），本文件只做开关、代次守卫与错误上浮；点行把「智能体地址 +
         后端给的相对地址」拼成目标地址交给页面层（渲染器不导航）。 -->
    <Teleport to="body">
      <div v-if="changesOpen && hasActive" class="changes-popup" role="dialog" aria-modal="true">
        <header class="changes-bar">
          <button class="changes-back" title="返回" aria-label="返回" @click="changesOpen = false">
            <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <polyline points="15 18 9 12 15 6" />
            </svg>
            <span class="changes-bar-label">返回</span>
          </button>
          <span class="changes-title">变更</span>
          <div class="changes-actions">
            <button class="drawer-btn" :disabled="changesLoading" title="重新读取" @click="loadChanges">
              {{ changesLoading ? '读取中…' : '刷新' }}
            </button>
          </div>
        </header>

        <div class="changes-body">
          <p v-if="changesError" class="drawer-error">{{ changesError }}</p>
          <p v-else-if="changesLoading && !changes" class="drawer-loading">正在读取变更…</p>
          <AgentChangesList v-else-if="changes" :changes="changes" @open="openChange" />
        </div>
      </div>
    </Teleport>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useAgentsStore } from '@/stores/agents'
import { logger } from '@/utils/logger'
import ModelChatPanel from '../ModelChatPanel.vue'
import AdrActions from '@/components/adr/AdrActions.vue'
import LoadingElapsed from '@/components/common/LoadingElapsed.vue'
import AgentChangesList from './AgentChangesList.vue'
import { useGenerationGuard } from '@/composables/useGenerationGuard'
import { adrJoin, type DetailAction } from '@/schemas/adr'
import { connectionStatus } from '@/services/connectionStatus'
import {
  readAgentChanges,
  type ChangeRow,
  type AgentChanges,
} from '@/services/agentChanges'

const props = defineProps<{
  /** 智能体动作（如「进入下一级」「删除」），由 Agent ← AdrAgentDetail 从节点定义投影 */
  actions?: DetailAction[]
  /** 与 `actions` 等长且按索引对齐的禁用标记（定义 `disabled_when` 的投影结果） */
  actionDisabled?: boolean[]
  /** 动作执行中（精确到 id；只让该按钮显示进行中文案） */
  busyActionId?: string | null
  /**
   * 只读（节点访问位不含 `w`）：不出现输入面，转写照常可读。
   *
   * 由智能体详情按**节点访问位**传入（见 `Agent.vue`），这里不再自己从 store
   * 推断——节点是这一页的权威来源，且「只读」是机制语义而非智能体业务。
   */
  readOnly?: boolean
}>()

const emit = defineEmits<{
  /** 动作上抛（Agent 译成页面层统一的两参契约）；执行归后端 / 页面机制 */
  (e: 'action', action: DetailAction): void
  /** 渲染器自己完成的事（如变更行导航）→ 交给页面执行的后续动作 */
  (e: 'effect', effect: unknown): void
}>()

/** 动作区 = 节点自述的动作（后端声明），忙态 / 禁用按索引对齐 */
const merged = computed(() => {
  const actions = props.actions ?? []
  return {
    actions,
    busy: actions.map((a) => a.id === props.busyActionId),
    disabled: props.actionDisabled ?? [],
  }
})

const store = useAgentsStore()
// 连接状态是只读视图（写口在 `services/connectionStatus`，由事件总线调用）。
const connection = connectionStatus()

const hasActive = computed(() => !!store.activeAdr)

// 跟踪当前活跃智能体的消息是否已经从后端拉取过。
// ModelChatPanel 只会在拿到"权威"历史后才挂载，避免：
// 1) UI 先用本地缓存的中间态（streaming/waiting）渲染，
// 2) 紧接着被后端的最终态（completed/failed）覆盖的闪烁。
const messagesReady = ref(false)
const currentLoadedId = ref<string | null>(null)
const loadError = ref<string | null>(null)
/** 历史加载失败后点「忽略」仍常驻的降级提示（不是「消息全丢了」的空白页） */
const historyDegraded = ref(false)
const historyReloading = ref(false)

/**
 * 智能体切换的**代次守卫**（机制唯一实现，见 `useGenerationGuard`）。
 *
 * 快速连切智能体时，先发出的 `loadMessages` 可能后回来——它会用旧智能体的消息
 * 覆盖新智能体的界面。取号 → 响应回来比对 → 过期即丢。
 */
const loadGuard = useGenerationGuard()

watch(
  () => store.activeAdr,
  async (id) => {
    const rev = loadGuard.advance()
    messagesReady.value = false
    currentLoadedId.value = null
    loadError.value = null
    historyDegraded.value = false
    historyReloading.value = false
    if (id) {
      // 打开智能体 ⇒ 补列一次收件箱（排队中的消息）。补的是**冷启动窗口**：应用起来
      // 之前就排在队里的消息没有入队帧可收（见 `stores/agentInboxSync` 模块头的
      // 「已知代价」）。不 await、也不过守卫：它是可选的可视化，失败只少几个气泡，
      // 转写照旧加载（store 内部已把失败吞成 warn）。
      void store.refreshInbox(id)
      try {
        await store.loadMessages(id)
        // 检查是否被新的切换打断
        if (loadGuard.revision() !== rev) {
          logger.debug('ChatMainPanel', `loadMessages(${id}) was superseded by a later switch`)
          return
        }
        currentLoadedId.value = id
        messagesReady.value = true
        historyDegraded.value = false
      } catch (e) {
        if (loadGuard.revision() !== rev) return
        const msg = e instanceof Error ? e.message : String(e || '未知错误')
        loadError.value = msg
        // 仍然把 currentLoadedId 设为 id，避免 messagesReady 永久 false
        // 让用户可以"忽略"继续发送消息；但降级标志常驻，避免被误读成"消息全丢了"。
        currentLoadedId.value = id
        messagesReady.value = true
        historyDegraded.value = true
        logger.error('ChatMainPanel', `loadMessages(${id}) failed`, e)
      }
    }
  },
  { immediate: true }
)

/**
 * 重试当前智能体的历史加载。
 *
 * 同样过守卫：重试期间用户切走了智能体，这次响应不得落地——原先直接读
 * `store.activeAdr`，会把**新智能体**标成已加载，而装的其实是旧智能体的消息。
 */
async function reloadCurrent() {
  const id = store.activeAdr
  if (!id) return
  const rev = loadGuard.advance()
  loadError.value = null
  messagesReady.value = false
  historyReloading.value = true
  try {
    await store.loadMessages(id)
    if (loadGuard.revision() !== rev) return
    currentLoadedId.value = id
    messagesReady.value = true
    historyDegraded.value = false
  } catch (e) {
    if (loadGuard.revision() !== rev) return
    const msg = e instanceof Error ? e.message : String(e || '未知错误')
    loadError.value = msg
    messagesReady.value = true
    historyDegraded.value = true
  } finally {
    if (loadGuard.revision() === rev) historyReloading.value = false
  }
}

function dismissError() {
  loadError.value = null
}

// ── 变更抽屉 ────────────────────────────────────────────────────────────
//
// 读数（上下文水位 / 用量）已经统一收进智能体自己的状态页：那是一种可读资源，
// 走 VDFS 地址与通用读数渲染器。工作区这里只剩「改过哪些文件」这一份抽屉，
// 不再有第二个读数出口。

const changesOpen = ref(false)

// 变更清单的声明放在智能体切换 watch 之前：那个 watch 是 `immediate`，setup 期间
// 就会写它们，晚于它声明会落进暂时性死区。
const changes = ref<AgentChanges | null>(null)
const changesLoading = ref(false)
const changesError = ref<string | null>(null)

// 切智能体 ⇒ 旧智能体的变更行不能留在新智能体的抽屉里。关着时不读——没有消费方，
// 提前读只是白花一次投影。
watch(
  () => store.activeAdr,
  () => {
    changes.value = null
    changesError.value = null
    if (changesOpen.value) void loadChanges()
  },
  { immediate: true }
)

// 一轮跑完（working → 不 working）⇒ 这一轮新落的 `artifact.added` 要能被看到。
watch(
  () => store.isActiveWorking,
  (now, was) => {
    if (!was || now) return
    if (changesOpen.value) void loadChanges()
  }
)

// 行怎么排、哪些工具算写、空态是哪一种，全部由后端定（`AgentChangesList`
// 只是排版器）。本文件负责：开关、代次守卫、错误上浮，以及把「相对地址」交给
// 页面层——渲染器不导航（点行上抛 `open-node`，由三栏控件决定 push）。

/** 变更清单自己的代次守卫（与消息加载各不相干，互不打断计数）。 */
const changesGuard = useGenerationGuard()

watch(changesOpen, (open) => {
  // 打开时若已经有这一份就不再读：刷新按钮与轮末重读负责更新。
  if (open && !changes.value) void loadChanges()
})

/** 读当前智能体的变更清单；失败不静默（空表会被读成「没改过」）。 */
async function loadChanges() {
  const id = store.activeAdr
  if (!id) return
  const rev = changesGuard.advance()
  changesLoading.value = true
  changesError.value = null
  try {
    const got = await readAgentChanges(id)
    if (changesGuard.revision() !== rev) return
    changes.value = got
  } catch (e) {
    if (changesGuard.revision() !== rev) return
    changesError.value = e instanceof Error ? e.message : String(e || '读取变更失败')
    logger.error('ChatMainPanel', `readAgentChanges(${id}) failed`, e)
  } finally {
    if (changesGuard.revision() === rev) changesLoading.value = false
  }
}

/**
 * 打开一行指向的文件：智能体地址 + 后端给的相对地址 = 完整数据地址。
 *
 * 拼合走地址代数（`adrJoin`），本文件不认识 `workdir` 这个段名——它由后端随行
 * 下发。目标是一个**文件**；怎么把文件打开成页面（父目录 + 选中项）由页面层决定。
 */
function openChange(row: ChangeRow) {
  if (!store.activeAdr) return
  emit('effect', { kind: 'reveal', address: adrJoin(store.activeAdr, row.address) })
}
</script>

<style scoped>
.chat-main-panel {
  display: flex;
  flex-direction: column;
  height: 100%;
  width: 100%;
  background: var(--surface-panel);
  overflow: hidden;
}

.chat-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  /* 窄屏换行而不是叠字：标题 + 读数格与右侧工具条的最小宽度加起来会超过
     可用宽度（实测 ≤768px 的智能体详情里读数格压住重命名/变更/读数/删除四个按钮），
     读数格又刻意 flex-shrink: 0。允许整行换行，右侧工具条落到第二行、靠右对齐。 */
  flex-wrap: wrap;
  row-gap: 0.25rem;
  padding: 0.5rem 1rem;
  border-bottom: 1px solid var(--border-default);
  flex-shrink: 0;
  min-height: 2.75rem;
}

.header-left {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  min-width: 0;
  /* 换行时先让标题+读数格占满第一行，工具条再整体下移 */
  flex: 1 1 auto;
}

.agent-name {
  font-size: 0.95rem;
  font-weight: 500;
  color: var(--text-primary);
  margin: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 16.25rem;
}

.status-working {
  font-size: 0.75rem;
  color: var(--success-fg);
}

/* 断连徽标：与「AI 处理中」同一行、同一字号。断开用告警色，首连用中性色——
   启动那一瞬不是故障，把它染成红色只会训练用户忽略这个提示。 */
.status-offline {
  font-size: 0.75rem;
  color: var(--text-muted, #9ca3af);
  white-space: nowrap;
}

.status-offline.is-retrying {
  color: var(--warning-fg);
}

.header-right {
  display: flex;
  align-items: center;
  gap: 0.25rem;
  margin-left: auto;
  /* 320px 回流下限（WCAG 1.4.10）下这一排仍比可用宽度宽，整排被容器裁掉
     （实测「进入下一级」只露半个字、点不到）。允许它自己再折一行，
     而不是隐藏任何一个动作。 */
  flex-wrap: wrap;
  justify-content: flex-end;
  row-gap: 0.25rem;
}

/* 本页动作区：变更 + 后端声明的动作同排。

   这一层是**盒子**（`AdrActions` 是多根片段，按钮直接排在里面），因此要自带
   flex 行布局——否则按钮会按 inline 排，间距对不齐。 */
.header-actions {
  display: flex;
  align-items: center;
  gap: 0.25rem;
}

/* 与 `AdrActions` 的 `.ea-btn` **逐项同构**：同宽高、同内边距、同圆角、同悬停。
   两者的数据来源不同（一个是本页本地开关，一个由后端声明），但用户看到的是
   同一排动作，视觉上没有理由不一致。改这里时同步 `AdrActions` 的同款数值。 */
.header-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 2rem;
  height: 2rem;
  padding: 0 0.35rem;
  border: none;
  background: transparent;
  border-radius: var(--radius-md);
  cursor: pointer;
  color: var(--text-secondary);
  transition: background var(--motion-fast) var(--motion-ease), color var(--motion-fast) var(--motion-ease);
}

.header-btn:hover:not(:disabled) {
  background: var(--surface-hover);
  color: var(--text-primary);
}

.header-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

/* ── 变更弹出页 ────────────────────────────────────────────────────────
   与「编辑 / 状态」的专注详情同构：固定铺满、顶部一条返回栏，底层页面保持
   挂载——返回只是收起弹层，选中项与聊天现场都不会丢。 */
.changes-popup {
  position: fixed;
  inset: 0;
  z-index: 40;
  display: flex;
  flex-direction: column;
  background: var(--surface-page);
}

.changes-bar {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  min-height: var(--workbench-bar-height);
  padding: 0 0.5rem;
  border-bottom: 1px solid var(--border-default);
  background: var(--surface-panel);
  flex-shrink: 0;
}

/* 返回键与专注详情页的顶部条同款（同一套视觉语言）。 */
.changes-back {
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
.changes-back:hover {
  background: var(--surface-hover);
  color: var(--text-primary);
}
.changes-back svg {
  width: 1.1rem;
  height: 1.1rem;
}
.changes-bar-label {
  color: var(--text-muted);
  font-size: var(--font-size-xs);
}

.changes-title {
  font-size: 0.85rem;
  font-weight: 600;
  color: var(--text-primary);
}

.changes-actions {
  display: flex;
  align-items: center;
  gap: 4px;
  margin-left: auto;
}

.drawer-btn {
  min-height: 1.5rem;
  border: 1px solid var(--border-default);
  background: transparent;
  color: var(--text-secondary);
  border-radius: 4px;
  font-size: 0.7rem;
  padding: 2px 8px;
  cursor: pointer;
}

.drawer-btn:hover:not(:disabled) {
  color: var(--text-primary);
}

/* 弹层开着 ⇒ 按钮呈按下态。颜色用 text-primary（与 hover 同一支），
   靠底色区分「开着」与「悬停」——不再引入新令牌。 */
.header-btn.is-active {
  color: var(--text-primary);
  background: var(--surface-hover, rgba(128, 128, 128, 0.12));
}

.drawer-btn:disabled {
  opacity: 0.5;
  cursor: default;
}

.changes-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  width: 100%;
  max-width: 60rem;
  margin: 0 auto;
  padding: 1rem;
  box-sizing: border-box;
}

.drawer-loading,
.drawer-error {
  font-size: 0.75rem;
  color: var(--text-muted);
  margin: 0;
}

.drawer-error {
  color: var(--danger-fg);
}
.chat-body {
  flex: 1;
  min-height: 0;
  overflow: hidden;
  display: flex;
}

.chat-body > * {
  flex: 1;
  min-height: 0;
}

.no-agent {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  width: 100%;
  color: var(--text-muted);
  text-align: center;
  padding: 2rem;
}

.no-agent-title {
  font-size: 1rem;
  margin-bottom: 0.4rem;
}

.no-agent-desc {
  font-size: 0.85rem;
  opacity: 0.7;
}

.chat-loading-hint {
  margin-top: 0.35rem;
  font-size: var(--font-size-xs);
  color: var(--text-muted);
}

.chat-loading {
  display: flex;
  align-items: center;
  justify-content: center;
  height: 100%;
  color: var(--text-muted);
  font-size: 0.9rem;
}

/* ═══════════════════════════════════════════════════════════
   Load error state
   ═══════════════════════════════════════════════════════════ */
.load-error {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  width: 100%;
  height: 100%;
  text-align: center;
  color: var(--text-muted);
  padding: 2rem;
  gap: 0.5rem;
}

.load-error-icon {
  font-size: 2.5rem;
  color: var(--color-banner-border);
  margin-bottom: 0.5rem;
}

.load-error-title {
  font-size: 1rem;
  font-weight: 600;
  color: var(--text-primary);
  margin: 0;
}

.load-error-desc {
  font-size: 0.85rem;
  color: var(--text-muted);
  margin: 0;
  max-width: 30rem;
  word-break: break-word;
  font-family: 'Fira Code', 'Consolas', monospace;
  background: var(--color-msg-card);
  padding: 0.4rem 0.8rem;
  border-radius: 0.375rem;
}

.load-error-actions {
  display: flex;
  gap: 0.5rem;
  margin-top: 1rem;
}

.load-error-btn {
  padding: 0.4rem 1rem;
  border-radius: 0.375rem;
  font-size: 0.85rem;
  border: 1px solid var(--border-default);
  background: var(--surface-panel);
  color: var(--text-primary);
  cursor: pointer;
  transition: all 0.15s ease;
}

.load-error-btn:hover {
  background: var(--surface-sunken);
}

.load-error-btn.primary {
  background: var(--accent);
  color: var(--text-on-accent);
  border-color: var(--accent);
}

.load-error-btn.primary:hover {
  opacity: 0.9;
}

/* 历史加载失败后的常驻降级条：不占满屏，明确「仅新消息」并可重试 */
.chat-with-banner {
  flex: 1;
  min-height: 0;
  /* row flex（.chat-body）里的唯一大块 item：min-width:auto 会顶住后代 nowrap
     文本的 min-content 宽度，把整列推出右缘（收起态摘要在窗口边被截断）。
     显式 0 让它按容器宽收缩，长文本再由下游 .node-preview 的 overflow 裁切。 */
  min-width: 0;
  display: flex;
  flex-direction: column;
}
.history-degraded {
  flex: 0 0 auto;
  display: flex;
  align-items: center;
  gap: 0.5rem;
  padding: 0.35rem 0.75rem;
  background: var(--color-warn-bg, var(--surface-sunken));
  border-bottom: 1px solid var(--color-warn-border, var(--border-default));
  color: var(--text-primary);
  font-size: 0.8rem;
}
.history-degraded-icon {
  color: var(--color-warn-fg, var(--text-muted));
}
.history-degraded-text {
  flex: 1;
}
.history-degraded-btn,
.history-degraded-close {
  min-height: 1.5rem;
  border: 1px solid var(--border-default);
  background: var(--surface-panel);
  color: var(--text-primary);
  border-radius: 0.375rem;
  padding: 0.15rem 0.5rem;
  font-size: 0.76rem;
  cursor: pointer;
}
.history-degraded-btn:disabled {
  cursor: default;
  opacity: 0.6;
}
.history-degraded-close {
  border: none;
  background: transparent;
  padding: 0.15rem 0.35rem;
}
</style>
