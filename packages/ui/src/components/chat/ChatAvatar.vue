<template>
  <span class="chat-avatar" aria-hidden="true">
    <img v-if="src" :src="src" alt="" />
    <span v-else>{{ initial }}</span>
  </span>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { readVdfs } from '@/services/vdfs'
import { READBACK_REASON } from '@/services/readback'

const props = defineProps<{ title: string; avatarRef?: string | null }>()
const src = ref('')
const initial = computed(() => props.title.trim().slice(0, 1) || '?')
let loadVersion = 0

watch(
  () => props.avatarRef,
  async (addr) => {
    const version = ++loadVersion
    src.value = ''
    if (!addr) return
    try {
      const content = await readVdfs(READBACK_REASON.VDFS_BROWSER, addr)
      if (version !== loadVersion || !content?.b64) return
      src.value = `data:${content.mime || 'image/png'};base64,${content.b64}`
    } catch {
      if (version === loadVersion) src.value = ''
    }
  },
  { immediate: true },
)
</script>

<style scoped>
.chat-avatar {
  width: 2rem;
  height: 2rem;
  flex: 0 0 2rem;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  overflow: hidden;
  border-radius: var(--radius-full);
  background: var(--accent-subtle-bg);
  color: var(--accent);
  font-size: var(--font-size-sm);
  font-weight: var(--font-weight-semibold);
}
.chat-avatar img {
  width: 100%;
  height: 100%;
  object-fit: cover;
}
</style>
