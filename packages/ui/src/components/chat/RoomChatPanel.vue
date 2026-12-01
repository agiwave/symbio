<!--
  RoomChatPanel — 群聊房间工作区（VDFS `ext = room` 渲染器的呈现主体）

  ## 为什么长这样

  群聊与**单人会话**是同一件事的两个形态：一段按时间排序的消息流 + 一个能发文字
  也能发图片的输入区。会话只是「成员里多了工具与模型」的房间——所以这里与
  `components/session/ChatMainPanel.vue` **同构**且共用同一批原语
  （`ChatInputArea` / `ChatAvatar`）：同样的头部（标题 / 内联重命名 / 图标按钮 /
  动作区分隔线）、同样的空态 / 加载态 / 失败重试、同样的右侧抽屉（那里是读数与
  变更，这里是成员），连类名与尺寸都对齐。差别只落在两处：消息来源（这里是房间
  地址的 `send` 动作，会话是会话收件箱）与成员栏（这里列的是人 / 智能体）。

  ## 图片

  群聊和会话一样能发图。字节不进工作区载荷：房间是目录，图片存在 `attachments/`
  下（后端 `MessageImage`），消息只带地址与 MIME，这里按地址惰性读一次、拼 data URL
  并缓存——「读一份工作区」的体积因此不随图片数量增长。

  ## 数据归属

  房间地址（`node.path`）一次 `read` 交回整份工作区载荷（房间 / 成员 / 消息 /
  可邀请候选，见 `roomChat.ts`），因此这里只有**一个**加载态、**一个**失败重试。
  订阅同一地址前缀的变更并防抖重读：别人（别的成员、别的进程）发来的消息不必刷新
  页面就会出现。

  发送 / 加入 / 退出 / 改名**不走动作区**：它们是这个渲染器自己的数据操作，与
  会话面板自己发消息同一分工。动作区只放节点自述的动作（进入下一级 / 删除），
  由页面层机制执行——`emit('action', id, payload)` 之后发生什么，本组件不认识。
-->
<template>
  <div class="room-chat-panel">
    <header class="chat-header">
      <div class="header-left">
        <!-- 内联重命名：原地把标题变成输入框（与会话头同一个形态与键位）。 -->
        <input
          v-if="renaming"
          ref="renameInputRef"
          v-model="draftTitle"
          class="rename-input"
          aria-label="群聊名称"
          spellcheck="false"
          :disabled="renamingBusy"
          @keydown.enter="onRenameEnter"
          @keydown.esc="onRenameEsc"
          @blur="cancelRename"
        />
        <template v-else>
          <h2 class="room-name" :title="title">{{ title }}</h2>
          <span v-if="workspace" class="room-members">{{ workspace.members.length }} 位成员</span>
          <span v-if="readOnly" class="status-readonly">● 只读</span>
        </template>
      </div>
      <div class="header-right">
        <button
          class="header-btn"
          :class="{ 'is-active': membersOpen }"
          :aria-expanded="membersOpen"
          title="成员"
          aria-label="成员"
          @click="membersOpen = !membersOpen"
        >
          <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2">
            <path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" />
            <circle cx="9" cy="7" r="4" />
            <path d="M22 21v-2a4 4 0 0 0-3-3.87" />
          </svg>
        </button>
        <button
          v-if="!renaming && !readOnly"
          class="header-btn"
          title="重命名"
          aria-label="重命名"
          @click="startRename"
        >
          <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2">
            <path d="M12 20h9" />
            <path d="M16.5 3.5a2.121 2.121 0 1 1 3 3L7 19l-4 1 1-4 12.5-12.5z" />
          </svg>
        </button>
        <!-- 动作区 = 节点自述的动作（进入下一级 / 删除），与前面「作用于本页」的
             小图标按钮用一道分隔线分开：它是本页唯一的**导航**出口。
             分隔线挂在这一层 div 上，不能传给 VdfsActions（多根片段，class 无处合并）。 -->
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
        <p>正在读取群聊…</p>
      </div>

      <div v-else-if="loadError" class="load-error" role="alert">
        <p class="load-error-icon">⚠</p>
        <p class="load-error-title">加载群聊失败</p>
        <p class="load-error-desc">{{ loadError }}</p>
        <div class="load-error-actions">
          <button class="load-error-btn primary" @click="reload">重试</button>
        </div>
      </div>

      <template v-else>
        <div ref="messagesRef" class="messages" aria-live="polite">
          <p v-if="!messages.length" class="empty-chat">还没有消息，先打个招呼吧。</p>
          <!-- 自己发的一律靠右、别人靠左（与所有聊天产品同一个约定）：判据只有
               节点给出的 `self_id`，不按名字猜、也不假设「第一个成员是我」。 -->
          <article
            v-for="message in messages"
            :key="message.id"
            class="message"
            :class="{ 'is-self': isSelf(message) }"
          >
            <ChatAvatar :title="principalName(message)" :avatar-ref="message.principal.avatar_ref" />
            <div class="message-main">
              <div class="message-meta">
                <!-- 自己的消息不重复写名字：头像与位置已经说明了「这是我」 -->
                <strong v-if="!isSelf(message)">{{ principalName(message) }}</strong>
                <time :datetime="isoTime(message.created_at)">
                  {{ displayTime(message.created_at) }}
                </time>
              </div>
              <p v-if="message.text" class="message-text">{{ message.text }}</p>
              <div v-if="message.images.length" class="message-images">
                <template v-for="image in message.images" :key="image.path">
                  <img
                    v-if="imageSrcOf(image)"
                    class="message-image"
                    :src="imageSrcOf(image)"
                    :alt="image.name || '图片'"
                    :title="image.name || undefined"
                  />
                  <!-- 图还没读到 / 读不到：留一个占位而不是把气泡留空，
                       用户至少要能看到「这里本来有一张图」。 -->
                  <span v-else class="message-image-pending">
                    {{ imageFailedOf(image) ? '图片无法显示' : '正在加载图片…' }}
                  </span>
                </template>
              </div>
            </div>
          </article>
        </div>

        <div v-if="!readOnly" class="composer">
          <!-- 输入区与会话**同一个控件、同一套能力**：群聊和单人会话都能发图片，
               差别只在谁在听（这里收到的是房间地址的 send 动作）。 -->
          <ChatInputArea
            ref="inputRef"
            v-model="draft"
            v-model:attached-images="attachedImages"
            :is-loading="false"
            autofocus
            @submit="send"
          />
        </div>
        <p v-else class="composer-readonly">这个群聊当前只读：可以看消息，不能发言。</p>
      </template>
    </div>

    <!-- 成员抽屉：与会话的读数 / 变更抽屉同一个容器形态（滑出、盖在对话区之上，
         不把消息流挤窄）。「成员」是群聊相对会话的那点细节差异，不该占掉主体版面。 -->
    <aside v-if="membersOpen" class="members-drawer" aria-label="成员">
      <header class="drawer-head">
        <span class="drawer-title">成员</span>
        <div class="drawer-actions">
          <button class="drawer-btn" :disabled="loading" title="重新读取" @click="reload">
            {{ loading ? '读取中…' : '刷新' }}
          </button>
          <button class="drawer-btn" title="关闭" @click="membersOpen = false">✕</button>
        </div>
      </header>

      <div class="drawer-body">
        <p v-if="loadError" class="drawer-error">{{ loadError }}</p>
        <p v-else-if="loading && !workspace" class="drawer-loading">正在读取成员…</p>
        <template v-else>
          <div v-for="member in members" :key="member.principal.id" class="member">
            <div class="member-head">
              <ChatAvatar :title="principalName(member)" :avatar-ref="member.principal.avatar_ref" />
              <div class="member-copy">
                <strong>{{ principalName(member) }}</strong>
                <span v-if="member.description" class="member-sub">{{ member.description }}</span>
                <span v-if="member.progress" class="member-progress">
                  <span class="member-status">{{ member.progress.status }}</span>
                  <span v-if="member.progress.text">{{ member.progress.text }}</span>
                </span>
              </div>
              <!-- 「能不能退出」只读后端的 `removable`（必留成员已归并进去），
                   不再拿 `required` 自己否决一次。 -->
              <button
                v-if="member.removable && !readOnly"
                class="drawer-btn danger"
                :disabled="memberBusy === member.principal.id"
                @click="askLeave(member)"
              >退出</button>
            </div>
          </div>

          <template v-if="joinable.length">
            <h3 class="join-heading">可加入</h3>
            <div v-for="candidate in joinable" :key="candidate.principal.id" class="member">
              <div class="member-head">
                <ChatAvatar :title="principalName(candidate)" :avatar-ref="candidate.principal.avatar_ref" />
                <div class="member-copy">
                  <strong>{{ principalName(candidate) }}</strong>
                  <span v-if="candidate.description" class="member-sub">{{ candidate.description }}</span>
                </div>
                <button
                  v-if="!readOnly"
                  class="drawer-btn"
                  :disabled="memberBusy === candidate.principal.id"
                  @click="join(candidate)"
                >加入</button>
              </div>
            </div>
          </template>
        </template>
      </div>
    </aside>

    <ConfirmDialog
      :visible="!!pendingLeave"
      title="退出群聊"
      :message="pendingLeave ? `确定让 ${principalName(pendingLeave)} 退出这个房间吗？` : ''"
      confirm-text="退出"
      danger
      :loading="!!memberBusy"
      @confirm="confirmLeave"
      @cancel="pendingLeave = null"
    />
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import ChatAvatar from './ChatAvatar.vue'
import ChatInputArea from './ChatInputArea.vue'
import VdfsActions from '@/components/vdfs/VdfsActions.vue'
import ConfirmDialog from '@/components/common/ConfirmDialog.vue'
import { useToast } from '@/composables/useToast'
import { useGenerationGuard } from '@/composables/useGenerationGuard'
import { READBACK_REASON } from '@/services/readback'
import { readVdfs, runVdfsAction } from '@/services/vdfs'
import { subscribeVdfsChanged } from '@/services/eventBus'
import { formatDateTime } from '@/utils/time'
import { isImeComposing } from '@/utils/keyboard'
import type { ImageAttachment } from '@/types'
import type { DetailAction, VdfsItem } from '@/schemas/vdfs'
import {
  parseRoomWorkspace,
  principalName,
  type ChatMember,
  type ChatMessageImage,
  type ChatParticipant,
  type ChatRoomWorkspace,
  type ChatTimestamp,
} from './roomChat'

const props = withDefaults(
  defineProps<{
    /** 房间条目（`ext = room`）；地址即数据来源 */
    node: VdfsItem
    /** 房间自有动作（由 VdfsRoomDetail 从节点定义投影而来，本组件不解释） */
    actions?: DetailAction[]
    /** 与 `actions` 等长且按索引对齐的禁用标记 */
    actionDisabled?: boolean[]
    /** 动作执行中（只让该按钮显示进行中文案） */
    busyActionId?: string | null
    /** 只读（访问位不含 `w`）：不出现输入面与写类按钮，消息照常可读 */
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

const roomPath = computed(() => props.node.path)
const workspace = ref<ChatRoomWorkspace | null>(null)
const loading = ref(false)
const loadError = ref('')
const draft = ref('')
const attachedImages = ref<ImageAttachment[]>([])
const sending = ref(false)
const membersOpen = ref(false)
const memberBusy = ref<string | null>(null)
const pendingLeave = ref<ChatMember | null>(null)
const messagesRef = ref<HTMLElement | null>(null)
const inputRef = ref<{ resetHeight: () => void } | null>(null)

// 顺序即后端口径（`store.list_messages` 按 `seq` 升序）；前端不重排——重排就是把
// 后端的决定再实现一遍，且一旦两边不一致，界面会替后端掩盖错误。
const messages = computed(() => workspace.value?.messages ?? [])
const members = computed(() => workspace.value?.members ?? [])
const title = computed(() => workspace.value?.room.title || props.node.title || props.node.name)
/** 这条消息是不是「我」发的（判据来自后端载荷的 `self_id`） */
function isSelf(message: { principal: { id: string } }): boolean {
  const me = workspace.value?.self_id
  return Boolean(me) && message.principal.id === me
}
const busyFlags = computed(() => props.actions.map((a) => a.id === props.busyActionId))

/**
 * 可加入的候选——**后端已经排掉了成员**（`RoomWorkspace.participants`）。
 *
 * 前端不再做「全部候选 − 成员」：那是同一条判据的第二次实现，两边一旦不一致，
 * 界面会给出一个点了必然失败的「加入」。
 */
const joinable = computed<ChatParticipant[]>(() => workspace.value?.participants ?? [])

// ==================== 读取 ====================

const guard = useGenerationGuard()
let refreshTimer: ReturnType<typeof setTimeout> | null = null
let unsubscribe: (() => void) | null = null

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

/**
 * 读一次房间地址。
 *
 * 代次守卫：连点两间房时，先发的那次可能后回来——它会用旧房间的消息盖掉新房间
 * 的界面。取号 → 回来比对 → 过期即丢（机制唯一实现，见 `useGenerationGuard`）。
 */
async function load(): Promise<void> {
  const path = roomPath.value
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
    workspace.value = parseRoomWorkspace(content.text ?? '')
    loadError.value = ''
  } catch (error) {
    if (guard.revision() !== rev) return
    loadError.value = `读取失败：${errorText(error)}`
  } finally {
    if (guard.revision() === rev) loading.value = false
  }
}

/** 变更到达后合并成一次读：一条消息会带来多条变更（消息 + 快照 + 通知） */
function queueReload(): void {
  if (refreshTimer) clearTimeout(refreshTimer)
  refreshTimer = setTimeout(() => {
    refreshTimer = null
    void load()
  }, 60)
}

// ==================== 图片 ====================
//
// 图片的**字节不在工作区载荷里**：房间是目录，图片是 `attachments/` 下的文件，
// 消息只带地址与 MIME（后端 `MessageImage`）。因此这里按地址惰性读一次二进制、
// 拼成 data URL；缓存按**地址**键控——重读工作区换掉的是引用对象，不是同一张图。
const imageSrc = ref<Record<string, string>>({})
const imageFailed = ref<Record<string, boolean>>({})

function imageKeyOf(image: ChatMessageImage): string {
  return `${roomPath.value}/${image.path}`
}

function imageSrcOf(image: ChatMessageImage): string {
  return imageSrc.value[imageKeyOf(image)] ?? ''
}

function imageFailedOf(image: ChatMessageImage): boolean {
  return imageFailed.value[imageKeyOf(image)] === true
}

/**
 * 读取所有尚未缓存的图片。
 *
 * 单张读不到**不弹错、不吞消息**：占位里写明「图片无法显示」，其余内容照常可读
 * ——一张图坏掉不该让整段对话变成错误页。
 */
async function loadImages(): Promise<void> {
  if (!roomPath.value) return
  const pending = messages.value
    .flatMap((message) => message.images)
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
  roomPath,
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

/** 消息有变化就贴到底部（与聊天界面同一个预期：最新的在视线里） */
watch(
  messages,
  async () => {
    await nextTick()
    if (messagesRef.value) messagesRef.value.scrollTop = messagesRef.value.scrollHeight
  },
  { immediate: true },
)

/** 新读到的消息带着新图片 → 补读它们的字节（已缓存的跳过） */
watch(messages, () => void loadImages(), { immediate: true })

onBeforeUnmount(() => {
  guard.advance()
  unsubscribe?.()
  if (refreshTimer) clearTimeout(refreshTimer)
})

// ==================== 写（本渲染器自己的数据操作） ====================

async function send(): Promise<void> {
  const text = draft.value.trim()
  const images = attachedImages.value
  // 一张图不配字也是合法消息（与后端 `send` 的判据一致）
  if ((!text && images.length === 0) || sending.value || props.readOnly) return
  sending.value = true
  try {
    const response = await runVdfsAction(roomPath.value, 'send', {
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
    // 发送失败**保留草稿与图片**：清掉输入框等于让用户重打一遍、重选一遍图。
    showToast('error', errorText(error))
  } finally {
    sending.value = false
  }
}

async function join(candidate: ChatParticipant): Promise<void> {
  if (memberBusy.value) return
  memberBusy.value = candidate.principal.id
  try {
    const response = await runVdfsAction(roomPath.value, 'join', {
      principal_id: candidate.principal.id,
    })
    if (!response.ok) throw new Error(response.message || '加入失败')
    await load()
  } catch (error) {
    showToast('error', errorText(error))
  } finally {
    memberBusy.value = null
  }
}

function askLeave(member: ChatMember): void {
  pendingLeave.value = member
}

async function confirmLeave(): Promise<void> {
  const member = pendingLeave.value
  if (!member || memberBusy.value) return
  memberBusy.value = member.principal.id
  try {
    const response = await runVdfsAction(roomPath.value, 'leave', {
      principal_id: member.principal.id,
    })
    if (!response.ok) throw new Error(response.message || '退出失败')
    pendingLeave.value = null
    await load()
  } catch (error) {
    showToast('error', errorText(error))
  } finally {
    memberBusy.value = null
  }
}

// ==================== 重命名（与会话头同一个内联形态） ====================

const renaming = ref(false)
const renamingBusy = ref(false)
const draftTitle = ref('')
const renameInputRef = ref<HTMLInputElement | null>(null)

async function startRename(): Promise<void> {
  draftTitle.value = title.value
  renaming.value = true
  await nextTick()
  renameInputRef.value?.select()
}

function cancelRename(): void {
  if (renamingBusy.value) return
  renaming.value = false
}

/** Enter 走 keydown：输入法上屏发生在 keyup 之前，keyup 时 `isComposing` 会漏判 */
function onRenameEnter(event: KeyboardEvent): void {
  if (isImeComposing(event)) return
  event.preventDefault()
  void submitRename()
}

function onRenameEsc(event: KeyboardEvent): void {
  if (isImeComposing(event)) return
  cancelRename()
}

/**
 * 改名 = 房间的 `update` 动作（后端声明、后端执行）。
 *
 * 失败时**保留编辑态**：关掉输入框会让用户连重试的机会都没有，而他刚打进去的
 * 名字会一起消失（与会话重命名同一处置）。
 */
async function submitRename(): Promise<void> {
  const next = draftTitle.value.trim()
  if (!next || renamingBusy.value) return
  if (next === title.value) {
    renaming.value = false
    return
  }
  renamingBusy.value = true
  try {
    const response = await runVdfsAction(roomPath.value, 'update', { title: next })
    if (!response.ok) throw new Error(response.message || '重命名失败')
    renaming.value = false
    await load()
  } catch (error) {
    showToast('error', `重命名失败：${errorText(error)}`)
    await nextTick()
    renameInputRef.value?.focus()
  } finally {
    renamingBusy.value = false
  }
}

// ==================== 时间 ====================

// 时间戳是**毫秒**（后端 `now_ms()`）；字符串形态是后端已排好版的文案，原样显示。
// 不按数值大小猜单位——猜错会安静地把时间显示成 1970，把后端的单位错误盖掉。
function displayTime(value: ChatTimestamp): string {
  return typeof value === 'number' ? formatDateTime(value) : value
}

function isoTime(value: ChatTimestamp): string | undefined {
  return typeof value === 'number' ? new Date(value).toISOString() : value
}
</script>

<style scoped>
/* 与会话面板同一套骨架：整块占满详情栏、头部固定、主体滚动、抽屉绝对定位 */
.room-chat-panel {
  position: relative;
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

.room-name {
  font-size: 0.95rem;
  font-weight: 500;
  color: var(--text-primary);
  margin: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 16.25rem;
}

.room-members,
.status-readonly {
  font-size: 0.75rem;
  color: var(--text-muted);
  white-space: nowrap;
}

.rename-input {
  font-family: inherit;
  font-size: 0.95rem;
  font-weight: 500;
  color: var(--text-primary);
  background: var(--surface-sunken);
  border: 1px solid var(--accent);
  border-radius: 0.375rem;
  padding: 0.15rem 0.5rem;
  width: 16.25rem;
  max-width: 100%;
  outline: none;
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

.header-btn {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 2rem;
  height: 2rem;
  border: none;
  background: transparent;
  border-radius: 0.375rem;
  cursor: pointer;
  color: var(--text-secondary);
  transition: all 0.15s;
}

.header-btn:hover {
  background: var(--surface-hover);
  color: var(--text-primary);
}

.header-btn.is-active {
  color: var(--text-primary);
  background: var(--surface-hover);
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

.message {
  display: flex;
  align-items: flex-start;
  gap: 0.75rem;
}

/* 自己发的靠右：整条（头像 + 内容）从右往左排，正文仍左起读——与常见聊天
   产品一致（把整块推到右侧，而不是把文字逐行右对齐）。 */
.message.is-self {
  flex-direction: row-reverse;
}

.message.is-self .message-meta {
  justify-content: flex-end;
}

.message-main {
  min-width: 0;
  /* 一条消息不铺满整行：左右两侧因此有肉眼可见的「谁在说」的余地 */
  max-width: 78%;
}

.message.is-self .message-main {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
}

.message.is-self .message-text {
  text-align: left;
}

.message-meta {
  display: flex;
  align-items: baseline;
  gap: 0.5rem;
  margin-bottom: 0.15rem;
}

.message-meta time {
  color: var(--text-muted);
  font-size: var(--font-size-xs);
}

.message-text {
  margin: 0;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  line-height: var(--line-height-normal);
  color: var(--text-primary);
}

/* 图片气泡：并排缩略图，宽度随内容但不撑破气泡（长图 / 宽图都由 max-* 收住） */
.message-images {
  display: flex;
  flex-wrap: wrap;
  gap: 0.4rem;
  margin-top: 0.35rem;
}

.message-image {
  max-width: 15rem;
  max-height: 15rem;
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  object-fit: contain;
  background: var(--surface-sunken);
}

.message-image-pending {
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

/* ── 失败态（与会话面板同一套：标题 + 原样错误 + 一个重试） ───────────── */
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

/* ── 成员抽屉：与会话的读数 / 变更抽屉同一个容器 ─────────────────────── */
.members-drawer {
  position: absolute;
  top: 0;
  right: 0;
  bottom: 0;
  width: min(360px, 42vw);
  display: flex;
  flex-direction: column;
  background: var(--surface-panel);
  border-left: 1px solid var(--border-default);
  box-shadow: -8px 0 24px rgba(0, 0, 0, 0.12);
  z-index: 5;
}

.drawer-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 0.5rem 0.75rem;
  border-bottom: 1px solid var(--border-default);
  flex-shrink: 0;
}

.drawer-title {
  font-size: 0.8rem;
  font-weight: 600;
}

.drawer-actions {
  display: flex;
  align-items: center;
  gap: 4px;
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

.drawer-btn.danger {
  color: var(--danger-fg);
}

.drawer-btn:disabled {
  opacity: 0.5;
  cursor: default;
}

.drawer-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 0.75rem;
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

.member {
  padding: 0.35rem 0;
}

.member-head {
  display: flex;
  align-items: flex-start;
  gap: 0.5rem;
}

.member-copy {
  display: flex;
  flex-direction: column;
  min-width: 0;
  flex: 1;
  gap: 0.1rem;
  font-size: 0.8rem;
}

.member-copy strong {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.member-sub,
.member-progress {
  color: var(--text-muted);
  font-size: var(--font-size-xs);
  line-height: var(--line-height-normal);
}

.member-progress {
  display: flex;
  gap: 0.35rem;
}

.member-status {
  color: var(--accent);
}

.join-heading {
  margin: 0.75rem 0 0.25rem;
  font-size: 0.75rem;
  color: var(--text-muted);
  font-weight: 500;
}
</style>
