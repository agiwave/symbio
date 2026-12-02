<!--
  AgentChatPanel — 智能体对话工作区（VDFS `ext = agent` 渲染器的呈现主体）

  ## 为什么长这样

  「点开一个智能体」的默认结果是**跟它说话**。它与会话 / 群聊是同一件事的第三个
  形态：一段按时间排序的节点流 + 一个能发文字也能发图片的输入区——所以这里与
  `RoomChatPanel.vue` **同构**且共用同一批原语（`ChatInputArea` / `MessageNode`）：
  同样的头部 / 空态 / 加载态 / 失败重试、同样的图片惰性读、连类名与尺寸都对齐。
  差别只落在两处：

  - **节点流**：这里直接是 `ChatNode`（与会话转写同一模型，工具往返同一条流），
    渲染交给 `MessageNode`——智能体正在做什么（工具调用 / 返回 / 失败）就在
    对话里，不需要第二个「运行日志」视图；
  - **成员栏**：没有。成员固定为「我 + 这个智能体」，抽屉让位给配置——右上角
    的动作区（节点自述的 `configure`）就是配置入口。

  ## 图片

  与群聊同一套：字节不进工作区载荷，图片存在对话的 `attachments/` 下，节点只在
  `meta.images` 带地址与 MIME（取值口唯一在 `agentChat.conversationImagesOf`），
  这里按地址惰性读一次、拼 data URL 并缓存。

  ## 数据归属

  条目地址（`node.path`）一次 `read` 交回整份工作区载荷（智能体 / 对话 / 运行态，
  见 `agentChat.ts`），因此这里只有一个加载态、一个失败重试。订阅同一地址前缀的
  变更并防抖重读：智能体每 250ms 落一次流式正文，靠变更推送而不是轮询。

  发送**不走动作区**：它是这个渲染器自己的数据操作（`send`），与群聊面板发消息
  同一分工。动作区只放节点自述的动作（`configure`），由页面层机制执行——
  `emit('action', id, payload)` 之后发生什么，本组件不认识。
-->
<template>
  <div class="agent-chat-panel">
    <header class="chat-header">
      <div class="header-left">
        <h2 class="agent-name" :title="title">{{ title }}</h2>
        <span v-if="statusLabel" class="agent-status" :data-status="workspace?.status">
          {{ statusLabel }}
        </span>
        <span v-if="readOnly" class="status-readonly">● 只读</span>
      </div>
      <div class="header-right">
        <!-- 动作区 = 节点自述的动作（configure），与「作用于本页」的分隔线分开 -->
        <div v-if="actions.length" class="header-actions">
          <VdfsActions
            :actions="actions"
            :busy="busyFlags"
            :disabled="actionDisabled"
            @run="(action) => emit('action', action.id, action.payload)"
          />
        </div>
      </div>
    </header>

    <div class="chat-body">
      <div v-if="loading && !workspace" class="chat-loading">
        <p>正在读取对话…</p>
      </div>

      <div v-else-if="loadError" class="load-error" role="alert">
        <p class="load-error-icon">⚠</p>
        <p class="load-error-title">加载对话失败</p>
        <p class="load-error-desc">{{ loadError }}</p>
        <div class="load-error-actions">
          <button class="load-error-btn primary" @click="reload">重试</button>
        </div>
      </div>

      <template v-else>
        <div ref="messagesRef" class="messages" aria-live="polite">
          <p v-if="!nodes.length" class="empty-chat">还没有对话，先说点什么吧。</p>
          <!-- 节点流与会话转写同一模型、同一渲染器：工具请求 / 返回 / 失败都在
               这条流里，`MessageNode` 按 wire 五值分派（面板不做 if 链）。 -->
          <div
            v-for="node in nodes"
            :key="node.id"
            class="agent-node"
            :class="{ 'is-self': isSelf(node) }"
          >
            <MessageNode :node="node" :depth="0" />
            <!-- 用户消息带的图：`MessageNode` 不解释图片（会话转写里图片走收件箱），
                 这里与群聊同一套惰性读补上。 -->
            <div v-if="imagesOf(node).length" class="node-images">
              <template v-for="image in imagesOf(node)" :key="image.path">
                <img
                  v-if="imageSrcOf(image)"
                  class="node-image"
                  :src="imageSrcOf(image)"
                  :alt="image.name || '图片'"
                  :title="image.name || undefined"
                />
                <span v-else class="node-image-pending">
                  {{ imageFailedOf(image) ? '图片无法显示' : '正在加载图片…' }}
                </span>
              </template>
            </div>
          </div>
          <!-- 运行中的提示不是占位节点：状态是后端给的（`workspace.status`），
               前端不猜「它是不是在跑」。 -->
          <p v-if="isWorking" class="working-hint">正在处理…</p>
        </div>

        <!-- 停用的智能体不收消息（后端恒拒绝），输入面让位给说明文案：
             摆一个点了必然失败输入框，只会让用户以为界面坏了。 -->
        <div v-if="canCompose" class="composer">
          <ChatInputArea
            ref="inputRef"
            v-model="draft"
            v-model:attached-images="attachedImages"
            :is-loading="isWorking"
            autofocus
            @submit="onSubmit"
          />
        </div>
        <p v-else class="composer-readonly">
          {{ workspace && !workspace.agent.enabled ? '这个智能体已停用：启用后才能对话。' : '当前只读：可以看对话，不能发言。' }}
        </p>
      </template>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import ChatInputArea from './ChatInputArea.vue'
import MessageNode from '@/components/MessageNode.vue'
import VdfsActions from '@/components/vdfs/VdfsActions.vue'
import { useToast } from '@/composables/useToast'
import { useGenerationGuard } from '@/composables/useGenerationGuard'
import { READBACK_REASON } from '@/services/readback'
import { readVdfs, runVdfsAction } from '@/services/vdfs'
import { subscribeVdfsChanged } from '@/services/eventBus'
import type { ImageAttachment } from '@/types'
import type { DetailAction, VdfsItem } from '@/schemas/vdfs'
import type { ChatNode } from '@/schemas/chat_node'
import {
  conversationImagesOf,
  parseAgentWorkspace,
  type AgentWorkspace,
  type ConversationImage,
} from './agentChat'

const props = withDefaults(
  defineProps<{
    /** 智能体条目（`ext = agent`）；地址即数据来源 */
    node: VdfsItem
    /** 条目自有动作（由 VdfsAgentDetail 从节点定义投影而来，本组件不解释） */
    actions?: DetailAction[]
    /** 与 `actions` 等长且按索引对齐的禁用标记 */
    actionDisabled?: boolean[]
    /** 动作执行中（只让该按钮显示进行中文案） */
    busyActionId?: string | null
    /** 只读（访问位不含 `w`）：不出现输入面，对话照常可读 */
    readOnly?: boolean
  }>(),
  { actions: () => [], actionDisabled: () => [], busyActionId: null, readOnly: false },
)

const emit = defineEmits<{
  /** 动作上抛（`id` + 声明载荷）；执行与后续动作归页面层机制 */
  (e: 'action', id: string, payload?: unknown): void
  /** 渲染器自己完成的事 → 交给页面执行的后续动作 */
  (e: 'effect', effect: unknown): void
}>()

const { showToast } = useToast()

const agentPath = computed(() => props.node.path)
const workspace = ref<AgentWorkspace | null>(null)
const loading = ref(false)
const loadError = ref('')
const draft = ref('')
const attachedImages = ref<ImageAttachment[]>([])
const sending = ref(false)
const messagesRef = ref<HTMLElement | null>(null)
const inputRef = ref<{ resetHeight: () => void } | null>(null)

const title = computed(
  () => workspace.value?.agent.name || props.node.title || props.node.name,
)
const nodes = computed(() => workspace.value?.messages ?? [])
const isWorking = computed(() => workspace.value?.status === 'working')
/** 运行态标签：后端 `status` 的展示词（口径唯一，不按场景字段猜） */
const statusLabel = computed(() => {
  switch (workspace.value?.status) {
    case 'working':
      return '● 处理中'
    case 'failed':
      return '● 上轮失败'
    case 'disabled':
      return '● 已停用'
    default:
      return ''
  }
})
const busyFlags = computed(() => props.actions.map((a) => a.id === props.busyActionId))

/** 能不能打字：只读（访问位）或停用（后端恒拒绝 `send`）都不给输入面 */
const canCompose = computed(
  () => !props.readOnly && Boolean(workspace.value?.agent.enabled !== false),
)

/** 这条节点是不是「我」发的（判据来自后端载荷的 `self_id`，与群聊同一格） */
function isSelf(node: ChatNode): boolean {
  const me = workspace.value?.self_id
  return Boolean(me) && node.principal?.id === me
}

// ==================== 读取 ====================

const guard = useGenerationGuard()
let refreshTimer: ReturnType<typeof setTimeout> | null = null
let unsubscribe: (() => void) | null = null

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

/** 读一次条目地址（代次守卫与群聊同一机制：连点两个智能体时丢弃过期响应） */
async function load(): Promise<void> {
  const path = agentPath.value
  if (!path) return
  const rev = guard.advance()
  loading.value = true
  try {
    const content = await readVdfs(READBACK_REASON.VDFS_BROWSER, path)
    if (guard.revision() !== rev) return
    if (!content) {
      loadError.value = '读取失败：后端未返回内容'
      return
    }
    workspace.value = parseAgentWorkspace(content.text ?? '')
    loadError.value = ''
  } catch (error) {
    if (guard.revision() !== rev) return
    loadError.value = `读取失败：${errorText(error)}`
  } finally {
    if (guard.revision() === rev) loading.value = false
  }
}

/** 变更到达后合并成一次读：流式正文每 250ms 一写，靠防抖把一条消息的多条变更并成一次 */
function queueReload(): void {
  if (refreshTimer) clearTimeout(refreshTimer)
  refreshTimer = setTimeout(() => {
    refreshTimer = null
    void load()
  }, 120)
}

// ==================== 图片（与群聊同一套惰性读） ====================

const imageSrc = ref<Record<string, string>>({})
const imageFailed = ref<Record<string, boolean>>({})

function imageKeyOf(image: ConversationImage): string {
  return `${agentPath.value}/${image.path}`
}

function imagesOf(node: ChatNode): ConversationImage[] {
  return conversationImagesOf(node)
}

function imageSrcOf(image: ConversationImage): string {
  return imageSrc.value[imageKeyOf(image)] ?? ''
}

function imageFailedOf(image: ConversationImage): boolean {
  return imageFailed.value[imageKeyOf(image)] === true
}

/** 读取所有尚未缓存的图片；单张读不到不弹错、不吞消息 */
async function loadImages(): Promise<void> {
  if (!agentPath.value) return
  const pending = nodes.value
    .flatMap((node) => imagesOf(node))
    .filter((image) => !imageSrcOf(image) && !imageFailedOf(image))
  for (const image of pending) {
    const key = imageKeyOf(image)
    try {
      const content = await readVdfs(READBACK_REASON.VDFS_BROWSER, key)
      if (!content?.b64) throw new Error('后端未返回内容')
      imageSrc.value = { ...imageSrc.value, [key]: `data:${image.mime};base64,${content.b64}` }
    } catch {
      imageFailed.value = { ...imageFailed.value, [key]: true }
    }
  }
}

function reload(): void {
  void load()
}

watch(
  agentPath,
  (path) => {
    workspace.value = null
    loadError.value = ''
    unsubscribe?.()
    unsubscribe = path
      ? subscribeVdfsChanged({ prefix: path }, queueReload, queueReload)
      : null
    void load()
  },
  { immediate: true },
)

/** 新节点（流式正文落定 / 图片落盘）→ 贴到底部、补读图片 */
watch(
  nodes,
  async () => {
    await nextTick()
    if (messagesRef.value) messagesRef.value.scrollTop = messagesRef.value.scrollHeight
    void loadImages()
  },
  { immediate: true },
)

onBeforeUnmount(() => {
  guard.advance()
  unsubscribe?.()
  if (refreshTimer) clearTimeout(refreshTimer)
})

// ==================== 写（本渲染器自己的数据操作） ====================

/// 输入区在跑的时候那个按钮是「停止」，不是「再发一条」：
/// 会话面板同一语义，智能体对话不另造一套。
function onSubmit(): void {
  if (isWorking.value) void stop()
  else void send()
}

async function stop(): Promise<void> {
  if (sending.value || props.readOnly) return
  sending.value = true
  try {
    const response = await runVdfsAction(agentPath.value, 'abort')
    if (!response.ok) throw new Error(response.message || '停止失败')
    await load()
  } catch (error) {
    showToast('error', `停止失败：${errorText(error)}`)
  } finally {
    sending.value = false
  }
}

async function send(): Promise<void> {
  const text = draft.value.trim()
  const images = attachedImages.value
  // 一张图不配字也是合法消息（与后端 `send` 的判据一致）
  if ((!text && images.length === 0) || sending.value || props.readOnly) return
  sending.value = true
  try {
    const response = await runVdfsAction(agentPath.value, 'send', {
      text,
      images: images.map((image) => ({
        mime: image.mimeType,
        b64: image.base64,
        name: image.fileName,
      })),
    })
    if (!response.ok) throw new Error(response.message || '发送失败')
    draft.value = ''
    attachedImages.value = []
    inputRef.value?.resetHeight()
    await load()
  } catch (error) {
    // 发送失败保留草稿与图片：清掉输入框等于让用户重打一遍、重选一遍图
    showToast('error', errorText(error))
  } finally {
    sending.value = false
  }
}
</script>

<style scoped>
/* 与群聊面板同一套骨架：整块占满详情栏、头部固定、主体滚动 */
.agent-chat-panel {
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

.agent-status,
.status-readonly {
  font-size: 0.75rem;
  color: var(--text-muted);
  white-space: nowrap;
}

.agent-status[data-status='working'] {
  color: var(--accent);
}

.agent-status[data-status='failed'] {
  color: var(--danger-fg);
}

.header-right {
  display: flex;
  align-items: center;
  gap: 0.25rem;
  margin-left: auto;
  flex-wrap: wrap;
  justify-content: flex-end;
  row-gap: 0.25rem;
}

.header-actions {
  display: flex;
  align-items: center;
  gap: 0.25rem;
  margin-left: 0.5rem;
  padding-left: 0.5rem;
  border-left: 1px solid var(--border-default);
}

.chat-body {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

.messages {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 1rem;
  display: flex;
  flex-direction: column;
  gap: 1rem;
}

.empty-chat {
  margin: auto;
  color: var(--text-muted);
  font-size: 0.9rem;
}

/* 自己（用户）的发言靠右——与会话 / 群聊同一约定；判据只有 `self_id` */
.agent-node.is-self {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
}

.working-hint {
  margin: 0;
  padding: 0.25rem 0.5rem;
  color: var(--text-muted);
  font-size: var(--font-size-xs);
}

/* 图片条：与群聊同一套缩略图与占位（图未读到不吞消息） */
.node-images {
  display: flex;
  flex-wrap: wrap;
  gap: 0.4rem;
  margin-top: 0.35rem;
}

.node-image {
  max-width: 15rem;
  max-height: 15rem;
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  object-fit: contain;
  background: var(--surface-sunken);
}

.node-image-pending {
  display: inline-flex;
  align-items: center;
  padding: 0.5rem 0.75rem;
  border: 1px dashed var(--border-default);
  border-radius: var(--radius-md);
  color: var(--text-muted);
  font-size: var(--font-size-xs);
}

.composer {
  flex-shrink: 0;
  padding: 0.5rem 1rem 0.75rem;
  border-top: 1px solid var(--border-default);
}

.composer-readonly {
  flex-shrink: 0;
  margin: 0;
  padding: 0.65rem 1rem;
  border-top: 1px solid var(--border-default);
  color: var(--text-muted);
  font-size: 0.8rem;
  text-align: center;
}

.chat-loading {
  display: flex;
  align-items: center;
  justify-content: center;
  height: 100%;
  color: var(--text-muted);
  font-size: 0.9rem;
}

/* 失败态与群聊同一套：标题 + 原样错误 + 一个重试 */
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
}

.load-error-btn.primary {
  background: var(--accent);
  color: var(--text-on-accent);
  border-color: var(--accent);
}
</style>
