<!--
  VdfsAgentDetail — VDFS `agent` 渲染器（智能体对话工作区）

  薄适配层：智能体对话的呈现已由 `components/chat/AgentChatPanel.vue` 实现，
  本组件只做两件事——把节点原样交给它，以及把条目**自有动作**投影出来。

  ## 动作归属

  - 动作**全部来自节点自述**（`node.schema.actions`，后端声明）：智能体条目只
    声明「配置」（打开 `<id>/agent.json`），「删除」由访问层按访问位 `w` 补。
    本组件只做**投影**——按机制键 `is_existing` 求值 `when` / `disabled_when`
    （唯一实现 `projectDetailActions`）。
  - 执行侧：`configure` 是 provider 动作，结果里的 `data.effects`（`open`）
    由页面层机制执行——本组件不认识「配置页在哪儿」。
  - **只读条目**（访问位不含 `w`）只留纯导航动作：写类动作本会被后端拒绝，
    摆出来只是给用户一个必然失败的按钮。

  与 `VdfsRoomDetail` / `VdfsSessionDetail` 是同一分工、同一判据——三个工作区
  在这一层没有区别，差别只在渲染器背后那张面板。
-->
<template>
  <AgentChatPanel
    :node="node"
    :actions="projected.actions"
    :action-disabled="projected.disabled"
    :busy-action-id="busyActionId"
    :read-only="isReadOnlyNode"
    @action="(id: string, payload?: unknown) => $emit('action', id, payload)"
  />
</template>

<script setup lang="ts">
import { computed } from 'vue'
import AgentChatPanel from '@/components/chat/AgentChatPanel.vue'
import type { VdfsRendererProps } from './rendererContract'
import { isVdfsDraft, vdfsAccessOf, type DetailDefinition } from '@/schemas/vdfs'
import {
  mechanismDetailValueOf,
  projectDetailActions,
  projectReadOnlyActions,
} from '@/schemas/vdfs-form'

const props = defineProps<VdfsRendererProps>()

defineEmits<{
  /** 条目动作上抛（`id` + 声明载荷）；执行与后续动作归页面层机制 */
  (e: 'action', id: string, payload?: unknown): void
  /** 渲染器自己完成的事 → 交给页面执行的后续动作 */
  (e: 'effect', effect: unknown): void
}>()

/** 条目动作 = 节点 `schema` 里**后端声明的**动作（经 `when` / `disabled_when` 投影） */
const projected = computed(() => {
  const p = projectDetailActions(
    (props.node.schema as DetailDefinition | undefined)?.actions,
    mechanismDetailValueOf(!isVdfsDraft(props.node)),
  )
  // 只读 ⇒ 只留纯导航动作（规则唯一实现在 `projectReadOnlyActions`，与另外两个
  // 工作区渲染器共用；各写一遍的后果是同一个只读节点在三种详情里给出三种能力）
  return vdfsAccessOf(props.node).write ? p : projectReadOnlyActions(p)
})

/** 只读判据只看访问位（与所有渲染器同源），不看任何场景字段 */
const isReadOnlyNode = computed(() => !vdfsAccessOf(props.node).write)
</script>
