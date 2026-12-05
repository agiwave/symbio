<template>
  <div class="stream-detail">
    <p v-if="error" class="stream-error">{{ error }}</p>
    <section class="transcript" aria-label="工作消息">
      <article v-for="message in messages" :key="message.path" class="message">
        <header>
          <span class="role" :class="`role-${message.role}`">{{ message.roleLabel }}</span>
          <span v-if="message.typeLabel" class="type">{{ message.typeLabel }}</span>
          <span class="status" :class="`status-${message.status}`">{{ message.statusLabel }}</span>
        </header>
        <pre>{{ message.text || '（无正文）' }}</pre>
      </article>
      <p v-if="!messages.length" class="empty">暂无工作消息</p>
    </section>
    <aside class="participants" aria-label="参与角色">
      <h4>参与角色</h4>
      <p v-if="!participants.length" class="empty">暂无</p>
      <div v-for="principal in participants" :key="principal.principal_adr" class="participant">
        <strong>{{ principal.title || principal.principal_adr }}</strong>
        <small>{{ principal.principal_adr }}</small>
      </div>
    </aside>
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { listVdfs, readVdfs } from '@/services/vdfs'
import { subscribeVdfsChanged } from '@/services/eventBus'
import { READBACK_REASON } from '@/services/readback'
import { nodeKindOf, roleOfPrincipal, type Principal } from '@/schemas/chat_node'
import { isBodyKind, messageRoleLabel, messageStatusLabel, messageTypeLabel } from '@/registry/messageTypes'
import { isMessageExt } from '@/registry/vdfsTypes'
import type { VdfsRendererProps } from './rendererContract'

const props = defineProps<VdfsRendererProps>()
defineEmits<{ (e: 'save', payload: unknown): void; (e: 'delete'): void }>()

interface StreamMessage {
  path: string
  role: string
  roleLabel: string
  typeLabel: string
  status: string
  statusLabel: string
  text: string
}

const messages = ref<StreamMessage[]>([])
const error = ref('')
let stopped = false
let timer: ReturnType<typeof setTimeout> | undefined
let release: (() => void) | undefined

const participants = computed(() => {
  const unique = new Map<string, Principal>()
  for (const principal of principalAdrs.value) {
    unique.set(principal.principal_adr, principal)
  }
  return [...unique.values()]
})
const principalAdrs = ref<Principal[]>([])

async function load() {
  const response = await listVdfs(READBACK_REASON.VDFS_BROWSER, props.node.path)
  if (stopped) return
  const items = response.items.filter((item) => isMessageExt(item.ext))
  const loaded = await Promise.all(items.map(async (item): Promise<StreamMessage> => {
    const content = await readVdfs(READBACK_REASON.VDFS_BROWSER, item.path)
    const principal = item.principal as Principal | undefined
    const role = roleOfPrincipal(principal) ?? 'unknown'
    const kind = nodeKindOf(String(item.type ?? 'body'))
    return {
      path: item.path,
      role,
      roleLabel: messageRoleLabel(role),
      typeLabel: isBodyKind(kind) ? '' : messageTypeLabel(kind),
      status: String(item.status ?? 'unknown'),
      statusLabel: messageStatusLabel(String(item.status ?? 'unknown')),
      text: content?.text ?? '',
    }
  }))
  if (stopped) return
  messages.value = loaded
  principalAdrs.value = items.map((item) => item.principal as Principal).filter((item) => item && typeof item.principal_adr === 'string')
}

function refresh() {
  if (timer) clearTimeout(timer)
  timer = setTimeout(() => { void load().catch((cause) => { error.value = String(cause) }) }, 100)
}

onMounted(() => {
  void load().catch((cause) => { error.value = String(cause) })
  release = subscribeVdfsChanged({ prefix: props.node.path }, refresh, refresh)
})
onBeforeUnmount(() => {
  stopped = true
  release?.()
  if (timer) clearTimeout(timer)
})
</script>

<style scoped>
.stream-detail { display: grid; grid-template-columns: minmax(0, 1fr) 12rem; min-height: 100%; }
.stream-error { color: var(--danger-fg); }
.transcript { min-width: 0; padding: 1rem; }
.message { padding: .7rem 0; border-bottom: 1px solid var(--border-default); }
.message header { display: flex; gap: .5rem; align-items: center; margin-bottom: .35rem; }
.message pre { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; font: inherit; line-height: 1.6; }
.role { font-size: .72rem; color: var(--accent); }
.role-tool { color: var(--text-secondary); }
.type, .status { font-size: .68rem; color: var(--text-muted); }
.status-failed { color: var(--danger-fg); }
.participants { border-left: 1px solid var(--border-default); padding: 1rem; }
.participants h4 { margin-top: 0; font-size: .8rem; }
.participant { display: flex; flex-direction: column; padding: .4rem 0; }
.participant small { color: var(--text-muted); overflow-wrap: anywhere; }
.empty { color: var(--text-muted); font-size: .8rem; }
@media (max-width: 800px) { .stream-detail { grid-template-columns: 1fr; } .participants { border-left: 0; border-top: 1px solid var(--border-default); } }
</style>
