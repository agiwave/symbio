/**
 * 智能体级 UI 状态（纯前端，按 agentAdr 记忆）——**唯一实现**
 *
 * ## 为什么要有它
 *
 * 智能体面板是**按地址重挂载**的（`ChatMainPanel` 用 `:key="store.activeAdr"`，
 * 见那里的说明）。切走再切回时组件是全新的：输入框草稿、滚动位置一并不见。
 * 这不影响正确性，却是「切一下再回来，刚才写的东西没了」这类最高频的挫败感。
 *
 * 状态因此搬到一个**按 id 索引**的 store：面板重挂载后自取，不需要记住任何
 * 「上一个智能体是谁」。放在 store 而不是某个上层组件里，也是因为两个消费点
 * （输入框在 `ModelChatPanel`，滚动容器在同文件）各自重挂载，没有共同祖先可传。
 *
 * ## 边界（写清楚，避免它长成第二个消息缓存）
 *
 * - 只放**纯 UI 状态**：不进后端、不参与任何判据、不参与消息的顺序与内容。
 *   渲染窗口条数也在其列——它只决定「这次挂载从哪一条开始铺」，不决定铺什么；
 * - **不缓存消息**：消息的权威来源仍是 VDFS 变更 → `stores/agents`，这里多一份
 *   就是第二个真相；
 * - **附件（图片）刻意不在其列**：`ImageAttachment.thumbnailUrl` 是 object URL，
 *   所有权随载荷移交并在**发送后**才 revoke（见 `stores/agents` 的
 *   `PendingFirstMessage` 契约）。把它留在按 id 的 map 里等于把「谁负责 revoke」
 *   变成两处，提前 revoke 的表现就是裂图——宁可少记这一项。
 *
 * ## 为什么不需要守卫
 *
 * 读写的都是「本智能体自己的」值，键由调用方给（面板只知道自己的 `agentAdr`）。
 * 面板 A 永远读不到面板 B 的状态，故不存在「慢响应覆盖新智能体」那类竞态
 * （那类问题的唯一来源是**共享单例**，见 `useGenerationGuard`）。
 */

import { defineStore } from 'pinia'
import { ref } from 'vue'

export const useAgentUiStateStore = defineStore('agentUiState', () => {
  /** agentAdr → 输入框草稿（无记录 = 空串，不存空串） */
  const drafts = ref<Record<string, string>>({})
  /** agentAdr → 消息区**离底距离**（像素；无记录 = 从未滚动过） */
  const scrollGaps = ref<Record<string, number>>({})
  /** agentAdr → 渲染窗口铺出来的根节点条数（无记录 = 用首屏默认值） */
  const windowSizes = ref<Record<string, number>>({})

  /** 该智能体的输入草稿（无记录 ⇒ 空串） */
  function draftOf(agentAdr: string): string {
    return (agentAdr && drafts.value[agentAdr]) || ''
  }

  /**
   * 记一份草稿。
   *
   * 空串 = **清除**该条，而不是留一条空记录：用户把输入框清空之后，这份状态就该
   * 与「从没写过」完全一样（否则 `forget` / 容量统计都要额外区分「空记录」）。
   */
  function setDraft(agentAdr: string, text: string): void {
    if (!agentAdr) return
    if (draftOf(agentAdr) === text) return
    const next = { ...drafts.value }
    if (text) next[agentAdr] = text
    else delete next[agentAdr]
    drafts.value = next
  }

  /**
   * 该智能体的阅读位置 = **离底多少像素**；`null` = 没有记录（调用方按「贴底」处理）。
   *
   * 记的不是 `scrollTop`：智能体流的尾部在长，而渲染层还有一道窗口（只铺最近若干条
   * 根节点），于是「从顶部量」在这两件事上都对不上——同一条消息，隔一次挂载换算了
   * 起点就不再是那个数字。离底距离的两个端点都稳定（最新的一条恒在 DOM 里）。
   * 表示本身只有一份实现：`composables/useChatScroll` 的 `gapFromBottom`。
   */
  function scrollGapOf(agentAdr: string): number | null {
    const v = scrollGaps.value[agentAdr]
    return typeof v === 'number' && Number.isFinite(v) ? v : null
  }

  /** 记一次阅读位置（非有限值一律忽略——那是布局中间态，不是用户位置） */
  function setScrollGap(agentAdr: string, gap: number): void {
    if (!agentAdr || !Number.isFinite(gap)) return
    if (scrollGaps.value[agentAdr] === gap) return
    scrollGaps.value = { ...scrollGaps.value, [agentAdr]: gap }
  }

  /**
   * 该智能体上次的渲染窗口条数；`null` = 没有记录（调用方用首屏默认值）。
   *
   * 它与离底距离是**一对**：窗口决定 DOM 里有多少内容，位置决定落在这段内容的哪一处。
   * 只还原位置不还原窗口，往上翻过的位置会因为内容不够而落到窗口顶部。
   */
  function windowSizeOf(agentAdr: string): number | null {
    const v = windowSizes.value[agentAdr]
    return typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : null
  }

  /** 记一次渲染窗口条数（与记录值相同则不写——滚动是高频事件） */
  function setWindowSize(agentAdr: string, size: number): void {
    if (!agentAdr || !Number.isFinite(size) || size <= 0) return
    if (windowSizes.value[agentAdr] === size) return
    windowSizes.value = { ...windowSizes.value, [agentAdr]: size }
  }

  /** 丢弃某智能体的 UI 状态（智能体被删除时调用，避免按智能体数无限增长） */
  function forget(agentAdr: string): void {
    if (!agentAdr) return
    const drop = <T>(map: Record<string, T>): Record<string, T> | null => {
      if (!(agentAdr in map)) return null
      const next = { ...map }
      delete next[agentAdr]
      return next
    }
    const nextDrafts = drop(drafts.value)
    if (nextDrafts) drafts.value = nextDrafts
    const nextGaps = drop(scrollGaps.value)
    if (nextGaps) scrollGaps.value = nextGaps
    const nextWindows = drop(windowSizes.value)
    if (nextWindows) windowSizes.value = nextWindows
  }

  return { draftOf, setDraft, scrollGapOf, setScrollGap, windowSizeOf, setWindowSize, forget }
})
