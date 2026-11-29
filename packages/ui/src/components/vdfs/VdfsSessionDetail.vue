<!--
  VdfsSessionDetail — VDFS `session` 渲染器（会话工作区）

  薄适配层：会话的呈现已由 `components/vdfs/Session.vue` 实现，本组件只做两件事
  —— 把节点原样交给它（不再映射成另一种摘要形状），以及把会话**自有动作**投影出来。

  ## 动作归属

  - 动作**全部来自节点自述**（`node.schema.actions`，后端声明）：`plugins/session/
    options::session_detail_actions` 声明「重置 / 进入下一级 / 删除」——「删除」写在
    定义里而不是交给访问层补，因为这份定义两处投递（条目 `schema` 与草稿
    `new_type.schema`），必须逐字节一致。本组件只做**投影**——按机制键 `is_existing`
    求值 `when` / `disabled_when`（唯一实现 `projectDetailActions`），草稿（新建态）
    因此自然不出现依赖已落盘的动作。
  - 执行侧由**访问层注入**的 `schema.client_action_effects` 决定：「进入下一级」
    在其中（纯前端打开地址页）；其余动作送 `vdfs/action`，后续动作由
    `data.effects` 回答。本组件不硬编码任何一条类型专属动作，也不计算「机制动作」。

  这正是「ext 决定渲染器」这一约定的价值：详情实现只有一份。
-->
<template>
  <Session
    :node="node"
    :actions="projected.actions"
    :action-disabled="projected.disabled"
    :saving="saving"
    :testing="testing"
    :busy-action-id="busyActionId"
    @action="(id: string, payload?: unknown) => $emit('action', id, payload)"
    @effect="(effect) => $emit('effect', effect)"
  />
</template>

<script setup lang="ts">
import { computed } from 'vue'
import Session from './Session.vue'
import type { VdfsRendererProps } from './rendererContract'
import { isVdfsDraft, vdfsAccessOf, type DetailDefinition } from '@/schemas/vdfs'
import {
  DETAIL_ACTION_OPEN_CONTAINER,
  mechanismDetailValueOf,
  projectDetailActions,
} from '@/schemas/vdfs-form'

const props = defineProps<VdfsRendererProps>()

defineEmits<{
  /** 会话动作上抛（`id` + 声明载荷）；执行与后续动作归页面层机制 */
  (e: 'action', id: string, payload?: unknown): void
  /** 渲染器自己完成的事（如首条消息创建成功）→ 交给页面执行的后续动作 */
  (e: 'effect', effect: unknown): void
}>()

/**
 * 会话自有动作 = 会话节点 `schema` 里**后端声明的**动作（经 `when` / `disabled_when`
 * 投影）。
 *
 * 作用域只有机制键 `is_existing`（`schemas/vdfs-form.mechanismDetailValueOf`）：
 * 已落盘 = true、草稿 = false。于是「草稿不出现『进入下一级』」这条判据由**定义**
 * 表达（`when = is_existing`），前端不再按草稿特判。
 *
 * ## 只读节点只保留导航动作
 *
 * 只读由**节点访问位**表达（不含 `w`：归档备份 / 子会话记录）。机制语义是
 * 「不可写 ⇒ 不做任何会写的事」，故只留纯导航的「进入下一级」；写类动作
 * （重置等）在这一页不出现——它们本会被后端拒绝，摆出来只是给用户一个必然
 * 失败、且没有说明原因的按钮。
 */
const projected = computed(() => {
  const p = projectDetailActions(
    (props.node.schema as DetailDefinition | undefined)?.actions,
    mechanismDetailValueOf(!isVdfsDraft(props.node)),
  )
  if (vdfsAccessOf(props.node).write) return p
  const idx = p.actions
    .map((a, i) => (a.id === DETAIL_ACTION_OPEN_CONTAINER ? i : -1))
    .filter((i) => i >= 0)
  return {
    actions: idx.map((i) => p.actions[i]),
    disabled: idx.map((i) => p.disabled[i]),
  }
})
</script>
