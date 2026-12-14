<!--
  AdrReadingDetail — `ext = reading` 的详情渲染器（只读状态页）

  节点正文就是后端排好的 `ReadingPanel` 方言；本组件只做两件事：把文本收成
  面板、交给通用渲染器。它不认识「用量」「上下文」「token」中的任何一个，
  产者换一族读数零改动。

  为什么是 VDFS 叶子而不是智能体头上的又一块面板：状态是一种可读资源，进入
  它的方式与进入其它详情相同（地址 + 渲染器），工作区因此只负责对话。
-->
<template>
  <div class="reading-detail">
    <ReadingPanel v-if="panel" :panel="panel" />
    <p v-else class="reading-error">{{ error ?? '读数不可用' }}</p>
  </div>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import ReadingPanel from '@/components/common/ReadingPanel.vue'
import { readingPanelOf } from '@/schemas/reading'
import type { AdrRendererProps } from './rendererContract'

const props = defineProps<AdrRendererProps>()

const panel = computed(() => readingPanelOf(props.data))
</script>

<style scoped>
.reading-detail {
  min-height: 0;
  overflow-y: auto;
  padding: 1rem 1.25rem;
}
.reading-error {
  margin: 0;
  color: var(--text-secondary);
  font-size: var(--font-size-sm);
}
</style>
