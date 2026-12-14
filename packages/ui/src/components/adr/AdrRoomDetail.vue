<!--
  AdrRoomDetail — VDFS `room` 渲染器（群聊房间工作区）

  薄适配层：群聊的呈现已由 `components/chat/RoomChatPanel.vue` 实现，本组件只做
  两件事——把节点原样交给它，以及把房间**自有动作**投影出来。

  ## 动作归属

  - 动作**全部来自节点自述**（`node.schema.actions`，后端声明）：群聊声明
    「进入下一级」（房间同名目录：消息 / 成员 / 参与方扩展数据），「删除」由
    前端 `declaredActionsOf` 按可写 + 可删推导默认动作。本组件只做**投影**——按
    机制键 `is_existing` 求值 `when` / `disabled_when`（唯一实现
    `projectDetailActions`）。
  - 执行侧由节点 `schema.client_action_effects` 与前端机制内置规则决定（「进入
    下一级」= 纯前端打开地址页）；其余动作送到节点 adr。本组件不硬编码任何一条
    房间专属动作。
  - **只读房间**（访问位不含 `w`）只留纯导航动作：写类动作本会被后端拒绝，
    摆出来只是给用户一个必然失败的按钮。

  与 `AdrAgentDetail` 是同一分工、同一判据——群聊与单人智能体在这一层没有区别，
  差别只在渲染器背后那张面板（成员 / 消息来源不同）。
-->
<template>
  <RoomChatPanel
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
import RoomChatPanel from '@/components/chat/RoomChatPanel.vue'
import type { AdrRendererProps } from './rendererContract'
import { isAdrDraft, adrAccessOf, type DetailDefinition } from '@/schemas/adr'
import {
  mechanismDetailValueOf,
  projectDetailActions,
  projectReadOnlyActions,
} from '@/schemas/adrForm'

const props = defineProps<AdrRendererProps>()

defineEmits<{
  /** 房间动作上抛（`id` + 声明载荷）；执行与后续动作归页面层机制 */
  (e: 'action', id: string, payload?: unknown): void
  /** 渲染器自己完成的事 → 交给页面执行的后续动作 */
  (e: 'effect', effect: unknown): void
}>()

/** 房间动作 = 节点 `schema` 里**后端声明的**动作（经 `when` / `disabled_when` 投影） */
const projected = computed(() => {
  const p = projectDetailActions(
    (props.node.schema as DetailDefinition | undefined)?.actions,
    mechanismDetailValueOf(!isAdrDraft(props.node)),
  )
  // 只读 ⇒ 只留纯导航动作（规则唯一实现在 `projectReadOnlyActions`，与智能体渲染器
  // 共用；各写一遍的后果是同一个只读节点在两种详情里给出两种能力）
  return adrAccessOf(props.node).write ? p : projectReadOnlyActions(p)
})

/** 只读判据只看访问位（与所有渲染器同源），不看任何场景字段 */
const isReadOnlyNode = computed(() => !adrAccessOf(props.node).write)
</script>
