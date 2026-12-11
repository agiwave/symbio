<!--
  Icon — 图标字符串的**唯一渲染件**

  输入是一个字符串（四种合法形态：SVG 图元片段 / `vap` 地址 / emoji /
  前端内置标识），输出是画好的 `<svg>` 或一个 emoji 字符。**解析全部在本组件内部
  完成**：调用方不判断形态、不剪枝、不拼 SVG，只把插件给的（或自己选的内置标识）
  原样传进来。

  ```vue
  <Icon :value="node.plugin_icon" class="card-icon" />
  <Icon value="folder" />
  ```

  尺寸交给容器 CSS（根元素就是 `<svg>`，外部 class 直接命中）；描边宽度默认 2，
  需要更细的场合传 `:stroke-width="1.75"`。

  各形态的取图路径：

  - `svg` / `builtin`：同步解析，首帧就有图；
  - `emoji`：当文本画（后端可以只给 emoji，前端不要求每个插件都出 SVG）；
  - `vap`：异步读一次资源文件（缓存 + 在途去重，见 `icons/assets`），
    读到之前不占位——图标是装饰，晚一帧出现好过闪一个空框；
  - 非法 / 空：什么都不画（调用方决定要不要兜底，本组件不猜）。
-->
<template>
  <svg
    v-if="inner"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    :stroke-width="strokeWidth"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
    v-html="inner"
  />
  <span v-else-if="emoji" class="icon-emoji" aria-hidden="true">{{ emoji }}</span>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { iconSvgOf, isEmojiIcon, isRemoteIcon, parseIcon, resolveIcon } from '@/icons'

const props = withDefaults(
  defineProps<{
    /** 图标字符串（四种形态之一；非法值按「没有图标」处理） */
    value?: unknown
    /** 描边宽度（24×24 视口下的线宽） */
    strokeWidth?: number | string
  }>(),
  { value: undefined, strokeWidth: 2 },
)

/** `vap` 取回来的图元片段（其它形态用不到） */
const remote = ref<string | undefined>(undefined)
/** 在途取图的序号：地址连续变化时，只有最后一次的结果算数 */
let pending = 0

const inner = computed(() => iconSvgOf(props.value) ?? remote.value)
/** emoji 形态：原样当文本画（SVG 形态走 `inner`） */
const emoji = computed(() => (isEmojiIcon(props.value) ? parseIcon(props.value)?.text : undefined))

watch(
  () => props.value,
  async (value) => {
    const seq = ++pending
    remote.value = undefined
    if (!isRemoteIcon(value)) return
    const svg = await resolveIcon(value)
    if (seq === pending) remote.value = svg
  },
  { immediate: true },
)
</script>

<style scoped>
/*
 * emoji 图标：与 `<svg>` 图标同一格子里居中。
 *
 * **不写 `font-size`**：emoji 的大小就是容器给的字号（消费方的 class 直接落在
 * 这个元素上），这里再写一个 `1em` 只会与消费方的字号在相同特异性上打架，
 * 结果是「谁后注入谁生效」——那不是一个能预测的尺寸。
 */
.icon-emoji {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  line-height: 1;
}
</style>
