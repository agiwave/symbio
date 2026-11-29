<!--
  VdfsTextDetail — VDFS 文本类渲染器（ext ∈ text | json | md）

  节点的内容经 `vdfs/read` 取回后由本组件承载编辑；保存 emit 纯文本，
  由页面写回 `vdfs/write`。本组件不含任何资源语义，渲染器对所有挂载点通用。

  动作区只有**本渲染器自有**的两项（保存 / 还原）；重命名、删除是机制级默认
  动作，由页面单点算好后经 `mechanism-actions` 注入，由 DetailShell 合并渲染
  （渲染器不再自己拼一遍——那曾是同一组动作的第 3、4 份实现）。
-->
<template>
  <DetailShell
    :title="node.title || node.name"
    :actions="actions"
    :busy="busy"
    :disabled="disabledFlags"
    :error="error"
    @run="onAction"
  >
    <template #meta>
      <code class="path">{{ node.path }}</code>
    </template>

    <div class="editor-wrap">
      <CodeEditor
        :model-value="draft"
        :file-path="node.path"
        :readonly="readonly || saving"
        @update:model-value="draft = $event"
        @request-save="save"
      />
    </div>
  </DetailShell>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import CodeEditor from '@/components/CodeEditor.vue'
import DetailShell from './DetailShell.vue'
import type { VdfsRendererProps } from './rendererContract'
import { vdfsAccessOf, type DetailAction } from '@/schemas/vdfs'
import { declaredActionsOf } from '@/schemas/vdfs-form'

const props = defineProps<VdfsRendererProps>()

const emit = defineEmits<{
  /** 动作上抛（保存交正文；其余如删除由后端 / 页面机制执行） */
  (e: 'action', id: string, payload?: unknown): void
  (e: 'dirty-change', dirty: boolean): void
}>()

const readonly = computed(() => !vdfsAccessOf(props.node).write)
const base = computed(() => (typeof props.data === 'string' ? props.data : ''))
const draft = ref(base.value)
const dirty = computed(() => draft.value !== base.value)

/**
 * 本渲染器自有动作 = 保存 / 还原；节点自述里的动作（后端按访问位注入的删除等）
 * 原样跟在后面——按钮由**后端**决定，渲染器只补自己特有的两个。
 */
const actions = computed<DetailAction[]>(() => {
  const own: DetailAction[] = [
    { id: 'save', label: '保存', style: 'primary', busy_label: '保存中…' },
    { id: 'reset', label: '还原', style: 'secondary' },
  ]
  const ids = new Set(own.map((a) => a.id))
  return [...own, ...declaredActionsOf(props.node).filter((a) => !ids.has(a.id))]
})

/** 动作的进行中标记（按索引对齐；保存看 `saving`，其余动作看 `testing`） */
const busy = computed(() =>
  actions.value.map((a) =>
    a.id === 'save'
      ? Boolean(props.saving)
      : props.busyActionId
        ? props.busyActionId === a.id
        : Boolean(props.testing),
  ),
)

/** 动作的禁用条件（保存键在无改动或只读时不可用；还原键在只读时也无文本可还） */
const disabledFlags = computed(() =>
  actions.value.map((a) =>
    a.id === 'save' ? !dirty.value || readonly.value : a.id === 'reset' ? readonly.value : false
  )
)

/** 自有动作就地处理；其余（如删除）原样上抛给页面机制 */
function onAction(a: DetailAction): void {
  if (a.id === 'save') save()
  else if (a.id === 'reset') reset()
  else emit('action', a.id, a.payload)
}

// 节点切换 ⇒ 一定重置草稿；同一节点的后端内容帧 ⇒ 仅在未编辑时同步。
// 编辑到一半时外部 content 帧到达不该冲掉用户正在写的内容（多端/多进程写入下
// 尤其常见）——那是静默丢数据，保存后由 markSaved/select 收敛即可。
//
// ⚠️ 判据必须是**「草稿仍等于上一份基线」（`draft === prev`），不能是
// 「草稿和这一份新基线不等」**。选中节点的那一刻正文还没读回来（`data` 是空串），
// 组件先以空串挂载；读数到达时 `base` 由 `''` 变成正文——若拿**新**基线比，
// 空草稿当然「不等于」新正文，于是被判定成「用户正在编辑」，同步被跳过，
// 编辑器就永远停在占位符上（用户报的「文件内容始终为空」）。拿**旧**基线比才对：
// 那一刻草稿仍是上一份基线，说明它没被编辑过，理应跟随。
watch(
  () => props.node.path,
  () => {
    draft.value = base.value
  }
)
watch(base, (next, prev) => {
  if (draft.value === prev) draft.value = next
})

// 未保存改动上抛：页面据此在切换节点/目录离开前拦截。dirty 翻转才发，避免刷屏。
watch(dirty, (d) => emit('dirty-change', d), { immediate: true })

function save() {
  if (readonly.value) return
  emit('action', 'save', draft.value)
}
function reset() {
  draft.value = base.value
}
</script>

<style scoped>
.path {
  font-size: 0.68rem;
  font-family: var(--font-mono);
  color: var(--text-muted);
  background: var(--surface-sunken);
  padding: 0.15rem 0.5rem;
  border-radius: var(--radius-sm);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

/* 编辑区吃掉剩余高度（CodeEditor 自带滚动条），外壳因此不会被撑出滚动 */
.editor-wrap {
  flex: 1;
  min-height: 14rem;
  display: flex;
}

.editor-wrap :deep(.code-editor) {
  flex: 1;
  height: 100%;
}
</style>
