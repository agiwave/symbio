<template>
  <div class="room-chat">
    <section class="chat-pane" aria-label="聊天区">
      <header class="chat-header">
        <div class="chat-heading">
          <button v-if="roomId" class="text-button" type="button" @click="goRooms">全部房间</button>
          <template v-if="snapshot && !renaming">
            <h1>{{ snapshot.room.title }}</h1>
            <button class="text-button" type="button" :disabled="!!busy" @click="startRename">重命名</button>
          </template>
          <form v-else-if="renaming" class="rename-form" @submit.prevent="saveTitle">
            <input v-model="titleDraft" class="text-input" aria-label="房间标题" />
            <button class="primary-button" type="submit" :disabled="!!busy || !titleDraft.trim()">保存</button>
            <button class="text-button" type="button" :disabled="!!busy" @click="renaming = false">取消</button>
          </form>
          <h1 v-else>群聊</h1>
        </div>
        <div class="header-actions">
          <button
            class="icon-btn"
            type="button"
            :aria-label="membersOpen ? '收拢成员列表' : '展开成员列表'"
            :title="membersOpen ? '收拢成员列表' : '展开成员列表'"
            @click="membersOpen = !membersOpen"
          >
            <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" />
              <circle cx="9" cy="7" r="4" />
              <path d="M22 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75" />
            </svg>
          </button>
          <button class="primary-button" type="button" @click="openCreate">创建房间</button>
        </div>
      </header>

      <div v-if="loading && !snapshot && !index" class="empty-state">正在读取群聊…</div>
      <div v-else-if="loadError" class="empty-state error-state" role="alert">
        <p>{{ loadError }}</p>
        <button class="secondary-button" type="button" @click="refreshSnapshot">重试</button>
      </div>
      <div v-else-if="!roomId" class="room-list">
        <p v-if="!index?.rooms.length" class="empty-state">还没有房间，创建一个开始群聊。</p>
        <button
          v-for="item in index?.rooms ?? []"
          :key="item.id"
          class="room-card"
          type="button"
          @click="openRoom(item.id)"
        >
          <span class="room-card-title">{{ item.title }}</span>
          <span class="room-card-meta">{{ item.message_count }} 条消息</span>
          <span v-if="item.last_message" class="room-card-preview">{{ item.last_message }}</span>
        </button>
      </div>
      <template v-else>
        <div ref="messagesRef" class="messages" aria-live="polite">
          <p v-if="!orderedMessages.length" class="empty-state">还没有消息。</p>
          <article v-for="message in orderedMessages" :key="message.id" class="message">
            <ChatAvatar :title="message.principal.title" :avatar-ref="message.principal.avatar_ref" />
            <div class="message-main">
              <div class="message-meta">
                <strong>{{ message.principal.title }}</strong>
                <time :datetime="isoTime(message.created_at)">{{ displayTime(message.created_at) }}</time>
              </div>
              <p v-if="!isLong(message.text) || expanded.has(message.id)" class="message-text">{{ message.text }}</p>
              <template v-else>
                <p class="message-text">{{ preview(message.text) }}</p>
                <button class="text-button" type="button" @click="toggleMessage(message.id)">展开全文</button>
              </template>
              <button v-if="isLong(message.text) && expanded.has(message.id)" class="text-button" type="button" @click="toggleMessage(message.id)">收起</button>
            </div>
          </article>
        </div>
        <form class="composer" @submit.prevent="sendMessage">
          <textarea
            v-model="draft"
            class="composer-input"
            aria-label="消息内容"
            placeholder="发送消息"
            rows="3"
            :disabled="busy === 'send'"
            @keydown.enter.exact.prevent="sendMessage"
          />
          <button class="primary-button" type="submit" :disabled="busy === 'send' || !draft.trim()">
            {{ busy === 'send' ? '发送中…' : '发送' }}
          </button>
        </form>
      </template>
    </section>

    <aside v-if="membersOpen" class="members-pane" aria-label="成员列表">
      <header class="members-header">
        <h2>{{ snapshot ? '成员' : '参与者' }}</h2>
        <span>{{ memberItems.length }}</span>
      </header>
      <div class="members-scroll">
        <div v-for="member in memberItems" :key="member.principal.id" class="member">
          <button
            class="member-open"
            type="button"
            :disabled="!member.detail_ref"
            :title="member.detail_ref ? '查看成员详情' : '暂无成员详情'"
            @click="openMember(member)"
          >
            <ChatAvatar :title="member.principal.title" :avatar-ref="member.principal.avatar_ref" />
            <span class="member-copy">
              <strong>{{ member.principal.title }}</strong>
              <span v-if="member.source_plugin" class="member-source">{{ member.source_plugin }}</span>
              <span v-if="member.description" class="member-description">{{ member.description }}</span>
              <span v-if="member.progress" class="member-progress">
                <span class="member-status">{{ member.progress.status }}</span>
                <span v-if="member.progress.text">{{ member.progress.text }}</span>
                <time v-if="member.progress.updated_at != null" :datetime="isoTime(member.progress.updated_at)">
                  {{ displayTime(member.progress.updated_at) }}
                </time>
              </span>
            </span>
          </button>
          <button
            v-if="snapshotMember(member)?.removable && !snapshotMember(member)?.required"
            class="text-button member-action"
            type="button"
            :disabled="!!busy"
            @click="requestLeave(member)"
          >退出</button>
        </div>

        <template v-if="snapshot">
          <h3 v-if="joinableParticipants.length" class="join-heading">可加入</h3>
          <div v-for="participant in joinableParticipants" :key="participant.principal.id" class="member joinable">
            <button
              class="member-open"
              type="button"
              :disabled="!participant.detail_ref"
              @click="openMember(participant)"
            >
              <ChatAvatar :title="participant.principal.title" :avatar-ref="participant.principal.avatar_ref" />
              <span class="member-copy">
                <strong>{{ participant.principal.title }}</strong>
                <span v-if="participant.description" class="member-description">{{ participant.description }}</span>
              </span>
            </button>
            <button class="text-button member-action" type="button" :disabled="!!busy" @click="joinParticipant(participant)">加入</button>
          </div>
        </template>
      </div>
      <footer v-if="profile" class="profile-card">
        <div class="profile-heading">
          <strong>{{ profile.name || '我' }}</strong>
          <button class="text-button" type="button" @click="openProfile">编辑资料</button>
        </div>
        <p v-if="profile.bio">{{ profile.bio }}</p>
      </footer>
    </aside>

    <BaseModal :visible="createOpen" panel-class="create-room" :dismissable="!busy" @close="closeCreate">
      <h2 id="create-room-title">创建房间</h2>
      <form class="create-form" @submit.prevent="createRoom">
        <label class="field">
          <span>标题</span>
          <input v-model="createTitle" class="text-input" aria-label="房间标题" :disabled="!!busy" />
        </label>
        <fieldset class="participant-fields" :disabled="!!busy">
          <legend>参与者</legend>
          <label v-for="participant in index?.participants ?? []" :key="participant.principal.id" class="check-field">
            <input v-model="selectedMembers" type="checkbox" :value="participant.principal.id" />
            <span>{{ participant.principal.title }}</span>
          </label>
          <p v-if="!index?.participants.length" class="muted">暂无可选参与者。</p>
        </fieldset>
        <footer class="dialog-actions">
          <button class="secondary-button" type="button" :disabled="!!busy" @click="closeCreate">取消</button>
          <button class="primary-button" type="submit" :disabled="!!busy || !createTitle.trim()">
            {{ busy === 'create' ? '创建中…' : '创建' }}
          </button>
        </footer>
      </form>
    </BaseModal>

    <BaseModal :visible="profileOpen" panel-class="profile-dialog" :dismissable="!busy" @close="closeProfile">
      <h2 id="profile-dialog-title">我的资料</h2>
      <form class="create-form" @submit.prevent="saveProfile">
        <label class="field">
          <span>名称</span>
          <input v-model="profileName" class="text-input" aria-label="我的名称" maxlength="40" :disabled="!!busy" />
        </label>
        <label class="field">
          <span>介绍</span>
          <textarea v-model="profileBio" class="composer-input" aria-label="我的介绍" rows="3" maxlength="300" :disabled="!!busy" />
        </label>
        <label class="field">
          <span>头像（PNG、JPEG、GIF、WebP，最大 2 MiB）</span>
          <input type="file" accept="image/png,image/jpeg,image/gif,image/webp" :disabled="!!busy" @change="chooseAvatar" />
        </label>
        <footer class="dialog-actions">
          <button class="secondary-button" type="button" :disabled="!!busy" @click="closeProfile">取消</button>
          <button class="primary-button" type="submit" :disabled="!!busy || !profileName.trim()">
            {{ busy === 'profile' ? '保存中…' : '保存' }}
          </button>
        </footer>
      </form>
    </BaseModal>

    <ConfirmDialog
      :visible="!!pendingLeave"
      title="退出群聊"
      :message="pendingLeave ? `确定让 ${pendingLeave.principal.title} 退出这个房间吗？` : ''"
      confirm-text="退出"
      danger
      :loading="busy === 'leave'"
      @confirm="confirmLeave"
      @cancel="pendingLeave = null"
    />
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import BaseModal from '@/components/common/BaseModal.vue'
import ConfirmDialog from '@/components/common/ConfirmDialog.vue'
import ChatAvatar from '@/components/chat/ChatAvatar.vue'
import { useToast } from '@/composables/useToast'
import { READBACK_REASON } from '@/services/readback'
import { readVdfs, runVdfsAction, writeVdfs, arrayBufferToBase64 } from '@/services/vdfs'
import { subscribeVdfsChanged } from '@/services/eventBus'
import { vdfsBrowserPathOf } from '@/schemas/vdfsAddress'
import { vdfsBase, vdfsJoin, vdfsParent } from '@/schemas/vdfs'
import { vdfsRoot } from '@/schemas/vdfsRoot'
import { formatDateTime } from '@/utils/time'
import {
  chatMemberDetailRef,
  parseChatIndex,
  parseChatProfile,
  parseChatRoom,
  sortChatMessages,
  type ChatIndex,
  type ChatMember,
  type ChatParticipant,
  type ChatProfile,
  type ChatRoomSnapshot,
  type ChatTimestamp,
} from '@/components/chat/roomChat'

const route = useRoute()
const router = useRouter()
const { showToast } = useToast()

const roomId = computed(() => {
  const value = route.params.room
  return typeof value === 'string' && value ? value : null
})
const chatRoot = computed(() => vdfsJoin(vdfsRoot(), 'chat'))
const roomRoot = computed(() => roomId.value ? vdfsJoin(chatRoot.value, roomId.value) : '')
const avatarPath = computed(() => vdfsJoin(vdfsJoin(vdfsJoin(vdfsRoot(), 'profile'), 'me'), 'avatar'))
const profilePath = computed(() => vdfsJoin(vdfsJoin(vdfsJoin(vdfsRoot(), 'profile'), 'me'), 'profile.json'))

const index = ref<ChatIndex | null>(null)
const snapshot = ref<ChatRoomSnapshot | null>(null)
const profile = ref<ChatProfile | null>(null)
const loading = ref(false)
const loadError = ref('')
const busy = ref<'send' | 'create' | 'join' | 'leave' | 'update' | 'profile' | null>(null)
const membersOpen = ref(true)
const draft = ref('')
const messagesRef = ref<HTMLElement | null>(null)
const expanded = ref(new Set<string>())
const createOpen = ref(false)
const createTitle = ref('')
const selectedMembers = ref<string[]>([])
const renaming = ref(false)
const titleDraft = ref('')
const pendingLeave = ref<ChatMember | null>(null)
const profileOpen = ref(false)
const profileName = ref('')
const profileBio = ref('')
let pendingAvatar: { b64: string; mime: string } | null = null

const orderedMessages = computed(() => sortChatMessages(snapshot.value?.messages ?? []))
const memberItems = computed(() => snapshot.value?.members ?? [])
const joinableParticipants = computed(() => {
  const memberIds = new Set(memberItems.value.map((item) => item.principal.id))
  return (index.value?.participants ?? []).filter((item) => !memberIds.has(item.principal.id))
})

let loadVersion = 0
let refreshTimer: ReturnType<typeof setTimeout> | null = null
let unsubscribe: (() => void) | null = null

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

async function readJson<T>(path: string, parse: (input: unknown) => T): Promise<T> {
  const content = await readVdfs(READBACK_REASON.VDFS_BROWSER, path)
  if (!content) throw new Error(`无法读取 ${path}`)
  return parse(content.text)
}

async function refreshSnapshot(): Promise<void> {
  const version = ++loadVersion
  const id = roomId.value
  loading.value = true
  try {
    const [nextIndex, nextRoom] = await Promise.all([
      readJson(vdfsJoin(chatRoot.value, 'room.json'), parseChatIndex),
      id ? readJson(vdfsJoin(roomRoot.value, 'room.json'), parseChatRoom) : Promise.resolve(null),
    ])
    if (version !== loadVersion) return
    index.value = nextIndex
    snapshot.value = nextRoom
    loadError.value = ''
    if (id && nextRoom && id !== nextRoom.room.id) {
      snapshot.value = null
      loadError.value = '房间不存在'
    }
  } catch (error) {
    if (version !== loadVersion) return
    loadError.value = `群聊读取失败：${errorText(error)}`
    if (!index.value) snapshot.value = null
  } finally {
    if (version === loadVersion) loading.value = false
  }
}

async function loadProfile(): Promise<void> {
  try {
    const content = await readVdfs(READBACK_REASON.VDFS_BROWSER, profilePath.value)
    profile.value = content ? parseChatProfile(content.text) : null
  } catch {
    profile.value = null
  }
}

function queueRefresh(): void {
  if (refreshTimer) clearTimeout(refreshTimer)
  refreshTimer = setTimeout(() => {
    refreshTimer = null
    void refreshSnapshot()
  }, 60)
}

watch(roomId, () => {
  snapshot.value = null
  expanded.value.clear()
  renaming.value = false
  void refreshSnapshot()
}, { immediate: true })

watch(orderedMessages, async () => {
  await nextTick()
  if (messagesRef.value) messagesRef.value.scrollTop = messagesRef.value.scrollHeight
})

onMounted(() => {
  void loadProfile()
  if (chatRoot.value) {
    unsubscribe = subscribeVdfsChanged({ prefix: chatRoot.value }, queueRefresh, queueRefresh)
  }
})

onBeforeUnmount(() => {
  loadVersion += 1
  unsubscribe?.()
  if (refreshTimer) clearTimeout(refreshTimer)
})

async function perform(
  path: string,
  action: 'send' | 'create' | 'join' | 'leave' | 'update',
  payload: Record<string, unknown>,
  kind: NonNullable<typeof busy.value>,
): Promise<boolean> {
  if (busy.value) return false
  busy.value = kind
  try {
    const response = await runVdfsAction(path, action, payload)
    if (!response.ok) throw new Error(response.message || `动作 ${action} 失败`)
    await refreshSnapshot()
    return true
  } catch (error) {
    showToast('error', errorText(error))
    return false
  } finally {
    busy.value = null
  }
}

async function sendMessage(): Promise<void> {
  const text = draft.value.trim()
  if (!roomId.value || !text || busy.value) return
  if (await perform(roomRoot.value, 'send', { text }, 'send')) draft.value = ''
}

function openCreate(): void {
  createTitle.value = ''
  selectedMembers.value = []
  createOpen.value = true
}

function closeCreate(): void {
  if (!busy.value) createOpen.value = false
}

async function createRoom(): Promise<void> {
  const title = createTitle.value.trim()
  if (!title || busy.value) return
  if (await perform(chatRoot.value, 'create', { title, members: selectedMembers.value }, 'create')) {
    createOpen.value = false
    showToast('success', '房间已创建')
  }
}

function openRoom(id: string): void {
  void router.push(`/chat/${encodeURIComponent(id)}`)
}

function goRooms(): void {
  void router.push('/chat')
}

function openMember(member: ChatMember | ChatParticipant): void {
  const target = chatMemberDetailRef(member)
  if (!target) return
  // 资源详情住在三栏右栏：地址形态是「父目录 + ?select=末段名」（§4.5），
  // 不能把资源地址本身当页面地址 push——那会落到它的子级浏览。
  void router.push({
    path: vdfsBrowserPathOf(vdfsParent(target)),
    query: { select: vdfsBase(target) },
  })
}

function snapshotMember(member: ChatMember | ChatParticipant): ChatMember | undefined {
  return snapshot.value?.members.find((item) => item.principal.id === member.principal.id)
}

function requestLeave(member: ChatMember | ChatParticipant): void {
  const current = snapshotMember(member)
  if (current) pendingLeave.value = current
}

async function confirmLeave(): Promise<void> {
  const member = pendingLeave.value
  if (!member || busy.value) return
  if (await perform(roomRoot.value, 'leave', { principal_id: member.principal.id }, 'leave')) {
    pendingLeave.value = null
  }
}

async function joinParticipant(participant: ChatParticipant): Promise<void> {
  await perform(roomRoot.value, 'join', { principal_id: participant.principal.id }, 'join')
}

function startRename(): void {
  if (!snapshot.value) return
  titleDraft.value = snapshot.value.room.title
  renaming.value = true
}

async function saveTitle(): Promise<void> {
  const title = titleDraft.value.trim()
  if (!title || busy.value) return
  if (await perform(roomRoot.value, 'update', { title }, 'update')) renaming.value = false
}

function openProfile(): void {
  if (!profile.value) return
  profileName.value = profile.value.name
  profileBio.value = profile.value.bio ?? ''
  pendingAvatar = null
  profileOpen.value = true
}

function closeProfile(): void {
  if (!busy.value) profileOpen.value = false
}

async function chooseAvatar(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  if (!file) return
  if (file.size > 2 * 1024 * 1024) {
    showToast('error', '头像不能超过 2 MiB')
    input.value = ''
    return
  }
  try {
    const bytes = await file.arrayBuffer()
    pendingAvatar = { b64: arrayBufferToBase64(bytes), mime: file.type }
  } catch (error) {
    showToast('error', errorText(error))
  }
}

async function saveProfile(): Promise<void> {
  const name = profileName.value.trim()
  if (!name || busy.value) return
  busy.value = 'profile'
  try {
    if (pendingAvatar) {
      const uploaded = await runVdfsAction(avatarPath.value, 'upload', pendingAvatar)
      if (!uploaded.ok) throw new Error(uploaded.message || '头像上传失败')
    }
    await writeVdfs(profilePath.value, JSON.stringify({ name, bio: profileBio.value.trim() }))
    await Promise.all([loadProfile(), refreshSnapshot()])
    profileOpen.value = false
    pendingAvatar = null
    showToast('success', '资料已保存')
  } catch (error) {
    showToast('error', errorText(error))
  } finally {
    busy.value = null
  }
}

const LONG_TEXT = 600
function isLong(text: string): boolean {
  return text.length > LONG_TEXT || text.split('\n').length > 10
}
function preview(text: string): string {
  return text.length > 260 ? `${text.slice(0, 260)}…` : text
}
function toggleMessage(id: string): void {
  const next = new Set(expanded.value)
  if (next.has(id)) next.delete(id)
  else next.add(id)
  expanded.value = next
}
function displayTime(value: ChatTimestamp): string {
  return typeof value === 'number' ? formatDateTime(value) : value
}
function isoTime(value: ChatTimestamp): string | undefined {
  if (typeof value !== 'number') return value
  const millis = value < 1e12 ? value * 1000 : value
  return new Date(millis).toISOString()
}
</script>

<style scoped>
.room-chat {
  display: flex;
  flex: 1;
  min-width: 0;
  min-height: 0;
  background: var(--color-chat-bg);
  color: var(--text-primary);
}
.chat-pane {
  display: flex;
  flex: 1;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
}
.chat-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
  min-height: 4rem;
  padding: var(--space-3) var(--space-4);
  border-bottom: 1px solid var(--border-default);
  background: var(--surface-panel);
}
.chat-heading,
.header-actions,
.rename-form,
.dialog-actions {
  display: flex;
  align-items: center;
  gap: var(--space-2);
}
.chat-heading { min-width: 0; }
.chat-heading h1 {
  margin: 0;
  overflow: hidden;
  font-size: var(--font-size-lg);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.rename-form { flex: 1; min-width: 0; }
.primary-button,
.secondary-button,
.text-button {
  border-radius: var(--radius-md);
  font-size: var(--font-size-base);
  cursor: pointer;
}
.primary-button,
.secondary-button {
  padding: var(--space-2) var(--space-4);
  border: 1px solid var(--border-default);
}
.primary-button {
  border-color: var(--accent);
  background: var(--accent);
  color: var(--text-on-accent);
}
.primary-button:hover:not(:disabled) { background: var(--accent-hover); }
.secondary-button { background: var(--surface-overlay); color: var(--text-primary); }
.text-button {
  padding: 0.2rem 0.35rem;
  border: none;
  background: transparent;
  color: var(--accent);
}
.primary-button:disabled,
.secondary-button:disabled,
.text-button:disabled { opacity: 0.5; cursor: not-allowed; }
.room-list {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(15rem, 1fr));
  align-content: start;
  gap: var(--space-3);
  padding: var(--space-4);
}
.room-list .empty-state { grid-column: 1 / -1; }
.room-card {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  padding: var(--space-4);
  border: 1px solid var(--border-default);
  border-radius: var(--radius-lg);
  background: var(--surface-panel);
  color: var(--text-primary);
  text-align: left;
  cursor: pointer;
}
.room-card:hover { background: var(--surface-hover); }
.room-card-title { font-size: var(--font-size-md); font-weight: var(--font-weight-semibold); }
.room-card-meta,
.room-card-preview { color: var(--text-muted); font-size: var(--font-size-sm); }
.room-card-preview {
  display: -webkit-box;
  overflow: hidden;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
}
.messages {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: var(--space-4);
  display: flex;
  flex-direction: column;
  gap: var(--space-4);
}
.message { display: flex; align-items: flex-start; gap: var(--space-3); }
.message-main { min-width: 0; flex: 1; }
.message-meta { display: flex; align-items: baseline; gap: var(--space-2); margin-bottom: var(--space-1); }
.message-meta time { color: var(--text-muted); font-size: var(--font-size-xs); }
.message-text {
  margin: 0;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  line-height: var(--line-height-normal);
}
.composer {
  display: flex;
  align-items: flex-end;
  gap: var(--space-2);
  padding: var(--space-3) var(--space-4);
  border-top: 1px solid var(--border-default);
  background: var(--surface-panel);
}
.composer-input {
  flex: 1;
  min-width: 0;
  resize: vertical;
  padding: var(--space-2) var(--space-3);
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  background: var(--surface-sunken);
  color: var(--text-primary);
  font: inherit;
  line-height: var(--line-height-normal);
}
.composer-input:focus { outline: none; border-color: var(--accent); }
.members-pane {
  width: 18rem;
  flex: 0 0 18rem;
  min-height: 0;
  display: flex;
  flex-direction: column;
  border-left: 1px solid var(--border-default);
  background: var(--surface-panel);
}
.members-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: var(--space-3) var(--space-4);
  border-bottom: 1px solid var(--border-default);
}
.members-header h2 { margin: 0; font-size: var(--font-size-md); }
.members-header span { color: var(--text-muted); font-size: var(--font-size-sm); }
.members-scroll { flex: 1; min-height: 0; overflow-y: auto; padding: var(--space-2); }
.member { display: flex; align-items: flex-start; gap: var(--space-1); border-radius: var(--radius-md); }
.member:hover { background: var(--surface-hover); }
.joinable { margin-top: var(--space-1); }
.member-open {
  display: flex;
  flex: 1;
  min-width: 0;
  gap: var(--space-2);
  padding: var(--space-2);
  border: none;
  background: transparent;
  color: inherit;
  text-align: left;
  cursor: pointer;
}
.member-open:disabled { cursor: default; }
.member-copy { display: flex; flex-direction: column; min-width: 0; gap: 0.15rem; font-size: var(--font-size-sm); }
.member-copy strong { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.member-source,
.member-description,
.member-progress time { color: var(--text-muted); font-size: var(--font-size-xs); }
.member-progress { display: flex; flex-direction: column; gap: 0.1rem; color: var(--text-secondary); }
.member-status { color: var(--accent); font-weight: var(--font-weight-medium); }
.member-action { flex-shrink: 0; margin-top: var(--space-2); }
.join-heading { margin: var(--space-3); color: var(--text-muted); font-size: var(--font-size-sm); }
.profile-card { padding: var(--space-3) var(--space-4); border-top: 1px solid var(--border-default); font-size: var(--font-size-sm); }
.profile-heading { display: flex; align-items: center; justify-content: space-between; gap: var(--space-2); }
.profile-card p { margin: var(--space-1) 0 0; color: var(--text-muted); white-space: pre-wrap; }
.empty-state { padding: var(--space-5); color: var(--text-muted); text-align: center; }
.error-state { color: var(--danger-fg); }
.muted { color: var(--text-muted); font-size: var(--font-size-sm); }
:global(.modal-panel.create-room) {
  width: min(30rem, 92vw);
  padding: var(--space-4);
  border: 1px solid var(--border-default);
}
.create-room h2,
.profile-dialog h2 { margin: 0 0 var(--space-4); font-size: var(--font-size-md); }
.create-form { display: flex; flex-direction: column; gap: var(--space-4); }
.field { display: flex; flex-direction: column; gap: var(--space-2); }
.participant-fields { display: flex; flex-direction: column; gap: var(--space-2); margin: 0; padding: 0; border: none; }
.participant-fields legend { margin-bottom: var(--space-2); font-size: var(--font-size-sm); }
.check-field { display: flex; align-items: center; gap: var(--space-2); font-size: var(--font-size-base); }
.dialog-actions { justify-content: flex-end; }
@media (max-width: 48rem) {
  .members-pane { position: absolute; right: 0; top: 0; bottom: 0; z-index: var(--z-overlay); box-shadow: var(--shadow-2); }
}
</style>
