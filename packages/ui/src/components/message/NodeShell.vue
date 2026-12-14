<!--
  统一折叠式节点外壳 —— 智能体流里**所有内容节点**的共同外观与交互

  职责边界（只做外壳，不碰内容）：
  - 容器与层级：`.msg` 包装、`type-*` / `status-*` 修饰类、`nested` 缩进与引导竖线；
  - 折叠头部：图标 + 标题 + 心跳标 + 收起态摘要 + 状态标签（含运行中动效与秒数）
    + 悬停操作（编辑 / 就地重试 / 删除）+ 分支切换器（同一问题的第几支，常驻）；
  - 折叠交互：默认态与深层级策略查 `registry/messageTypes`，本组件只持有**交互态**；
  - 折叠体：**不关心内容**，由调用方经默认插槽填入（气泡 / Markdown / 工具卡 / 表单…）；
  - 子流：`subtree` 插槽落在折叠体**之外**（折叠收起的是本节点的内容，不是后代的内容）。
    要把子流放折叠体内的渲染器（骨架）自己消费该插槽，不经本组件转发。

  这样「哪种节点长什么样」只有一份实现，个体渲染器只负责「折叠体里放什么」。
  头部是否渲染由 `facets.responseText` 决定：骨架的直接正文子节点内联直排，
  重复一个「助手」行头属于冗余。

  判定（图标 / 标题 / 标签 / 色调 / 折叠策略）**全部**来自 `registry/messageTypes`，
  本组件不含任何「哪个类型显示什么」的判定。
-->
<template>
  <div class="msg" :class="[typeClass, statusClass, isUser ? 'user' : '', nested ? 'nested' : '']">
    <!--
      节点头 = 折叠开关。用真正的 <button>：键盘可达是折叠控件的底线
      （此前是裸 div，Tab 永远走不到，只能用鼠标展开工具调用）。
      操作按钮（编辑 / 重试 / 删除）**不能**嵌在它里面——button 不能嵌套 button，
      读屏会把内部按钮当成无意义内容。于是拆成同一行的兄弟：开关按钮 + 操作区。
    -->
    <div v-if="!facets.responseText" class="node-head-row">
      <button
        type="button"
        class="node-head"
        :class="headClass"
        :aria-expanded="effectiveOpen"
        :aria-label="headAriaLabel"
        @click="toggle"
        @keydown.enter.prevent="toggle"
        @keydown.space.prevent="toggle"
      >
      <Icon class="node-icon" :value="icon" />
      <span class="node-title">{{ title }}</span>
      <span v-if="isHeartbeat" class="node-heartbeat" title="系统心跳任务自动发送">♥ 心跳</span>
      <!-- 收起态展示单行摘要（深层级 / 子步骤默认收起时，让用户无需展开即知内容）。
           裁哪一端由文本取自哪一端决定：流式中取的是**末端**（走马灯），
           因此必须裁**左端**，最新的字才会留在可见区（见下方 .node-preview）。 -->
      <span
        v-if="!effectiveOpen && summaryPreview.text"
        class="node-preview"
        :class="{ live: summaryPreview.liveEdge }"
      >
        <span class="node-preview-text">{{ summaryPreview.text }}</span>
      </span>
      <span v-if="statusTag" class="node-tag" :class="tagClass">
        <span v-if="isRunningAction" class="tag-dots"><span /><span /><span /></span>{{ statusTag
        }}<span v-if="isRunningAction && runningDuration" class="tag-elapsed">{{ runningDuration }}</span>
      </span>
      <span v-if="showsLiveBadge" class="node-live">回复中…</span>
      </button>

      <!-- 分支切换器：同一个问题的第几支答复。**常驻**而非悬停——「还有另一支」
           是这条回答的状态，藏进 hover 就等于没有（用户不会去悬停一条他以为
           只有一份答案的消息）。两端都到头时按钮置灰而不是消失：读数 `1/2`
           保持稳定，控件不因位置而改变形状。 -->
      <span v-if="branch" class="node-branch" @click.stop>
        <button
          class="node-act neutral"
          :disabled="!prevBranch"
          title="上一支"
          aria-label="上一支答复"
          @click.stop="switchTo(prevBranch)"
        >‹</button>
        <span class="branch-count">{{ branch.index + 1 }}/{{ branch.total }}</span>
        <button
          class="node-act neutral"
          :disabled="!nextBranch"
          title="下一支"
          aria-label="下一支答复"
          @click.stop="switchTo(nextBranch)"
        >›</button>
      </span>
      <!-- 悬停 / 键盘聚焦操作：用户消息可编辑；失败工具可就地重试；仅 root 级节点可删除 -->
      <span class="node-actions" @click.stop>
        <button v-if="isUser" class="node-act" title="编辑" :aria-label="'编辑'" @click.stop="emit('edit', node.id)">✎</button>
        <button v-if="canRetry" class="node-act" title="重试此工具" :aria-label="'重试此工具'" @click.stop="emit('retry', node.id)">↻</button>
        <!-- 压缩记忆不给删除：它是系统写下的记忆，删掉它等于让智能体失去唯一的历史依托，
             而这个动作不该藏在悬停里（它与「删掉一条对话」不是一回事）。 -->
        <button v-if="!node.parent_id && !facets.compacted" class="node-act" title="删除" :aria-label="'删除'" @click.stop="emit('delete', node.id)">🗑</button>
      </span>
    </div>

    <div v-if="effectiveOpen" class="node-body">
      <slot />
    </div>

    <!-- 子流：由分派器经渲染器转交。落在折叠体**之外**——
         折叠一个节点头收起的是它自己的内容，不是它后代各自独立的内容。
         骨架是唯一把子流放折叠体内的形态（它自己消费 subtree 插槽，不经这里）。 -->
    <div v-if="$slots.subtree" class="node-subtree">
      <slot name="subtree" />
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, inject, onScopeDispose, ref, watch } from 'vue'
import { type ChatNode } from '@/schemas/chat_node'
import Icon from '@/components/common/Icon.vue'
import { useMessageContent } from '@/composables/useMessageContent'
import { useRunningClock } from '@/composables/useRunningClock'
import { SWITCH_BRANCH_KEY } from '@/composables/useChatConnection'
import {
  agentNameOf,
  canRetryTool,
  effectiveOpenOf,
  isUserFacet,
  messageBranchNeighbor,
  messageBranchOf,
  messageHeadModifier,
  messageIcon,
  messageIsHeartbeat,
  messageIsRunningAction,
  messageShowsLiveBadge,
  messageStartedAt,
  messageStatusTag,
  messageStatusTone,
  messageTitle,
  nextOpenOf,
  type MessageFacets,
} from '@/registry/messageTypes'

const props = defineProps<{
  node: ChatNode
  /** 呈现判定入参（由分派器算好传入，避免同一节点被算两遍） */
  facets: MessageFacets
  /** 嵌套深度：0 = 主智能体根级；>0 = 工具 / 子 agent 内部的子智能体流层级 */
  depth?: number
}>()

const emit = defineEmits<{
  retry: [messageId: string]
  delete: [messageId: string]
  edit: [messageId: string]
  /**
   * 折叠态**变化**（不含初值）：骨架渲染器据此本地释放 / 按需重取子树
   * （[] 惰性重取，`SKELETON_LAZY_KEY`）。发在 shell 这一层是因为折叠态住在这里
   * （`effectiveOpen`）；哪些渲染器要理会它，由它们自己绑 `@collapse`——其余
   * 形态（正文 / 折叠叶）没有子树可释放，忽略即可。
   */
  collapse: [open: boolean]
}>()

// 压缩后的历史记忆虽是 `user` 角色（后端为了让对话以 user 开头），但它是**系统产出的
// 记忆**：不能按用户消息对待——右对齐的气泡、头像「你」、悬停可编辑/删除都会把
// 「系统替你说了一句话」坐实。这里排掉它，`memory` 渲染器只是同一份判定的消费方。
const isUser = computed(() => isUserFacet(props.facets) && !props.facets.compacted)
/** 分形层级：仅 depth ≥ 2 施加缩进 + 左侧引导竖线（depth=1 与根级头部左缘齐平） */
const nested = computed(() => (props.depth ?? 0) > 1)
const typeClass = computed(() => `type-${props.facets.type}`)
const statusClass = computed(() => `status-${props.facets.status}`)

// ── 头部展示信息（全部查表，见文件头注释）──────────────────
const agentName = computed(() => agentNameOf(props.node, props.facets.subAgent))
const icon = computed(() => messageIcon(props.facets))
const title = computed(() => messageTitle(props.facets, agentName.value))
const statusTag = computed(() => messageStatusTag(props.facets))
const tagClass = computed(() => messageStatusTone(props.facets))
const headClass = computed(() => messageHeadModifier(props.facets))
const showsLiveBadge = computed(() => messageShowsLiveBadge(props.facets))
const isHeartbeat = computed(() => messageIsHeartbeat(props.node))
const canRetry = computed(() => canRetryTool(props.facets))

// ── 分支切换（重试留下的并存两支）────────────────────────────
//
// 数据来源只有后端盖的标注（`meta.branch`，读取集中在 `registry/messageFacts`），
// 本组件不认识「重试」「分支」这些业务词该在什么状态下出现——后端没盖就是没有。
// 动作经注入打到 composable：切换器在所有渲染器共用的外壳里，而智能体地址与 store
// 都在那里（与 `RESUME_KEY` 同一条理由）。
const switchBranch = inject(SWITCH_BRANCH_KEY, null)
const branch = computed(() => messageBranchOf(props.node))
const prevBranch = computed(() =>
  branch.value ? messageBranchNeighbor(branch.value, -1) : null,
)
const nextBranch = computed(() =>
  branch.value ? messageBranchNeighbor(branch.value, 1) : null,
)
/** 交回后端的是**候选节点 id**：前端不解它的含义，后端按 id 认人。 */
function switchTo(to: string | null) {
  if (to) switchBranch?.(props.node.id, to)
}

// ── 折叠状态 ───────────────────────────────────────────────
//
// 折叠**策略**（默认态、深层级、用户覆盖的组合）在 `registry/messageTypes`——
// 它是「哪种消息默认展开」这条知识的唯一落点。本组件只持有**交互态**。
const userToggled = ref(false)
const userOpen = ref(true)

const effectiveOpen = computed(() =>
  effectiveOpenOf(props.facets, props.depth ?? 0, userToggled.value, userOpen.value),
)

// 折叠态变化 ⇒ 通知渲染器（骨架：释放 / 重取子树）。watch 而不是只在 `toggle()`
// 里发：`effectiveOpen` 也会被**状态迁移**间接改变（待审批 ⇒ 默认展开），那条路径
// 同样要让骨架知道。`immediate` 刻意不开——初值不是「变化」，且首帧时子树还没装配。
watch(effectiveOpen, (open) => emit('collapse', open))

function toggle() {
  // 基于「当前实际展示态」取反，而非固定初始值：否则默认收起节点首次点击会从
  // 初始 userOpen(true) 翻成 false，展示态不变（仍收起），表现为"第一次点击无反应"。
  // 该语义封装在 `nextOpenOf` 里并有单测锁死。
  userOpen.value = nextOpenOf(props.facets, props.depth ?? 0, userToggled.value, userOpen.value)
  userToggled.value = true
}

const { summaryPreview } = useMessageContent(
  () => props.node,
  () => props.facets,
)

// ── 运行中计时（共享秒级时钟）──────────────────────────────
//
// 「运行中」是一个**断言**，「已运行 47s」才是**判据**：工具执行可能持续几十秒到
// 几分钟（首次语义索引、长命令、子智能体），用户需要靠它区分"还在跑"与"卡住了"。
//
// 时钟本体是**模块级共享单例**（`useRunningClock`）：智能体流是递归结构，
// 每实例一个定时器会让数量随智能体长度线性增长。见该模块的注释。
const isRunningAction = computed(() => messageIsRunningAction(props.facets))
const { nowMs, acquire, release } = useRunningClock()
watch(
  isRunningAction,
  (running) => {
    if (running) acquire()
    else release()
  },
  { immediate: true },
)
onScopeDispose(() => {
  // 卸载兜底：漏 release 会让时钟永不停止（功能不错，只是白耗电）
  if (isRunningAction.value) release()
})

/** 运行中已持续的秒数；无锚点时返回 null（不显示时长，而不是编一个） */
const runningSeconds = computed(() => {
  if (!isRunningAction.value) return null
  const anchor = messageStartedAt(props.node)
  if (anchor === null) return null
  return Math.max(0, Math.floor((nowMs.value - anchor) / 1000))
})
/** 时长文案：60s 内用秒，之后用「分m秒s」（长任务最常见的就是分钟级） */
const runningDuration = computed(() => {
  const s = runningSeconds.value
  if (s === null) return ''
  if (s < 60) return `${s}s`
  return `${Math.floor(s / 60)}m${String(s % 60).padStart(2, '0')}s`
})

/**
 * 头部可访问名称：原来只有「标题，展开/收起」，覆盖了内部状态文本——
 * 读屏用户听不到「运行中 12 秒 / 失败 / 第 2 支共 3 支」。
 */
const headAriaLabel = computed(() => {
  const parts: string[] = [title.value]
  if (isHeartbeat.value) parts.push('心跳任务')
  if (statusTag.value) {
    parts.push(
      isRunningAction.value && runningDuration.value
        ? `${statusTag.value} ${runningDuration.value}`
        : statusTag.value,
    )
  }
  if (branch.value) parts.push(`第 ${branch.value.index + 1} 支，共 ${branch.value.total} 支`)
  parts.push(effectiveOpen.value ? '收起' : '展开')
  return parts.join('，')
})
</script>

<style scoped>
/* 不写 width:100%——嵌套层（.msg.nested）有 margin-left，写死 100% 会让
   盒子按「父级内容盒宽」取宽再整体右移一个外边距，右缘超出父级；每嵌套一层
   累积一次，深层级（子智能体 / 团队智能体转播挂在工具节点下）整段内容被推出
   窗口右缘。本节点的父容器全部是纵向 flex（.column-body / .node-body /
   .node-subtree / .skeleton-body），默认 stretch 已把宽度算成
   「容器宽 − 外边距」：margin-left 吃进宽度而不是叠加溢出。 */
.msg {
  min-width: 0;
}
/* 分形层级：仅用「缩进 + 左侧引导竖线」表达嵌套深度（类邮件/论坛主题串），
   不再叠加任何外框，彻底避免「竖线 + 外框」的视觉冲突。
   注意：缩进只作用于 depth>=2 的层级（见 nested 判定）。depth=1 的子步骤（思考过程 /
   工具调用）保持与根级头部（AI 头像）左边缘齐平 —— 这是「头像与思考过程左对齐」的关键：
   顶层骨架头部 icon 位于 msg 容器左缘（x=0），depth=1 子节点不再缩进，故内容左缘同样为 x=0，
   二者天然对齐；更深层级才施加统一缩进并绘制引导竖线。 */
.msg.nested {
  margin-left: var(--nest-indent, 0.7rem);
  padding-left: var(--nest-indent, 0.7rem);
  border-left: 0.125rem solid var(--color-nested-line);
}

/* 思考行流式动效：标题呼吸闪烁（单行态，不展开内容）。
   思考中 **与工具执行中** 共用（`headClass.thinking`）——两者都是"正在进行、
   内容尚未成形"的行，同一手法保证观感一致。 */
.node-head.thinking .node-title {
  animation: think-pulse 1.4s ease-in-out infinite;
}
@keyframes think-pulse {
  0%,
  100% {
    opacity: 0.55;
  }
  50% {
    opacity: 1;
  }
}

/* ── 统一节点头部（所有节点一致）── */
/* 头部一行 = 折叠按钮（占满剩余宽度）+ 分支切换 + 操作区（同为兄弟节点，
   避免 button 嵌套 button 的非法结构）。 */
.node-head-row {
  display: flex;
  align-items: center;
  gap: 0.25rem;
}
.node-head {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 0.4rem;
  cursor: pointer;
  user-select: none;
  padding: 0.16rem 0.3rem;
  margin: 0 -0.3rem;
  border: none;
  border-radius: 0.375rem;
  background: transparent;
  color: inherit;
  font: inherit;
  font-size: 0.8rem;
  text-align: left;
  transition: background 0.12s ease;
}
.node-head:hover {
  background: rgba(99, 102, 241, 0.06);
}

/*
 * 键盘焦点环：只在键盘导航时出现（`:focus-visible`），鼠标点击不画。
 * 用 outline 而非 box-shadow——面板与消息气泡各有底色，outline 永远画在最上层，
 * 不会像 box-shadow 那样被相邻元素的背景盖住。
 */
.node-head:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}
/* 用户消息整体右对齐；头像置于文字右侧（主流 IM 习惯），折叠箭头在最右。
   用 order 重排而非 row-reverse，避免箭头被推到最左。 */
.node-head.user {
  justify-content: flex-end;
}
.node-head.user .node-title {
  order: 1;
}
.node-head.user .node-icon {
  order: 2;
}
.node-icon {
  /* 图标是 `<svg>`（三种形态由 `<Icon>` 解析）：内边距让图形落在 chip 中间，
     视觉重量与原先 0.62rem 字号的字符相当。 */
  width: 1.125rem;
  height: 1.125rem;
  padding: 0.1875rem;
  box-sizing: border-box;
  border-radius: 0.375rem;
  flex-shrink: 0;
  background: var(--color-chip-bg);
  color: var(--color-chip-fg);
}
.node-head.user .node-icon {
  background: var(--color-chip-user-bg);
  color: var(--color-chip-user-fg);
}
.node-head.sub .node-icon {
  background: var(--color-chip-sub-bg);
  color: var(--color-chip-sub-fg);
}
.node-head.skeleton .node-icon {
  background: var(--color-chip-tool-bg);
  color: var(--color-chip-tool-fg);
}
.node-head.notice .node-icon {
  background: var(--color-chip-notice-bg);
  color: var(--color-chip-notice-fg);
}
.node-title {
  font-weight: 500;
  font-size: 0.8rem;
  color: var(--text-secondary);
  flex-shrink: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.node-head.sub .node-title {
  color: var(--color-chip-sub-fg);
}
/* 收起态单行摘要（标题之后、状态标签之前）。
   裁哪一端由文本取自哪一端决定（两者由 `useMessageContent` 一起给出）：
   摘要态裁**右端**（尾部省略号），流式态裁**左端**（最新的字留在可见区）。 */
.node-preview {
  flex: 1;
  min-width: 0;
  display: flex;
  font-size: 0.74rem;
  color: var(--text-muted);
  overflow: hidden;
}
.node-preview-text {
  flex: 0 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* 流式（live edge）：文字整行铺开并**溢出容器左缘**，由 `.node-preview` 的
   `overflow: hidden` 裁掉——只有 `flex-end` + 不可收缩的子项才能把溢出留在左侧
   （`text-align: right` 与 `direction: rtl` 都不行：前者对 nowrap 溢出无效，
   后者会按 bidi 规则重排引号 / 括号 / 路径里的标点）。
   `margin-right: auto` 负责"短内容不跑偏"：正剩余空间先被自动外边距吸收，
   于是文字仍然贴左缘；只有真的溢出（剩余空间为负）时才轮到 `flex-end` 生效。 */
.node-preview.live {
  justify-content: flex-end;
}
.node-preview.live .node-preview-text {
  flex: 0 0 auto;
  margin-right: auto;
}
.node-live {
  font-size: 0.72rem;
  color: var(--color-chip-tool-fg);
}
.node-head.sub .node-live {
  color: var(--color-chip-sub-fg);
}

/* ── 悬停 / 聚焦操作（编辑 / 重试 / 删除）──
   默认隐藏，鼠标悬停整条消息、或节点头获得键盘焦点时显示在头部右侧。
   后者不可省：键盘用户 Tab 到头部却看不到操作按钮，等于这些操作对他不存在。
   用 @click.stop 阻止冒泡触发头部折叠。 */
.node-actions {
  display: none;
  align-items: center;
  gap: 0.15rem;
  margin-left: 0.25rem;
  flex-shrink: 0;
}
.msg:hover > .node-head-row .node-actions,
.node-head-row:focus-within .node-actions {
  display: inline-flex;
}

/* 触屏 / 无悬停设备：没有 hover 这回事，操作按钮只能常显。
   否则「编辑 / 重试 / 删除」在这些设备上等于不存在（键盘用户靠 focus-within
   仍可达，但触屏用户既无 hover 也无 Tab）。 */
@media (hover: none) {
  .msg > .node-head-row .node-actions {
    display: inline-flex;
  }
}
/* ── 分支切换器（常驻，非悬停）──
   读数 `i/n` 夹在两个箭头中间：用户先看见「这是一组里的第几支」，再决定点不点。
   箭头按钮共用全局微操作类 `.node-act.neutral`（见 `styles/controls.css`）。 */
.node-branch {
  display: inline-flex;
  align-items: center;
  gap: 0.15rem;
  margin-left: 0.35rem;
  flex-shrink: 0;
}
.branch-count {
  font-size: 0.68rem;
  color: var(--color-chip-fg);
  font-variant-numeric: tabular-nums;
}
.node-tag {
  font-size: 0.68rem;
  padding: 0.05rem 0.4rem;
  border-radius: 62.4375rem;
}
.node-tag.sub {
  background: var(--color-tag-sub-bg);
  color: var(--color-tag-sub-fg);
}
/* 工具调用「运行中」：主色 + 三点脉动 + 已运行时长。
   三点与 `.skeleton-pending-dots` 同一手法（同节奏、同三点，仅尺寸缩到标签内），
   使"正在跑"在智能体流里无论出现在等待骨架还是工具行，观感都是同一件事。
   时长是**判据**而非装饰：用户靠它区分"还在跑"与"卡住了"。 */
.node-tag.run {
  display: inline-flex;
  align-items: center;
  gap: 0.25rem;
  background: var(--accent-subtle-bg);
  color: var(--accent);
}
.tag-dots {
  display: inline-flex;
  gap: 0.15rem;
}
.tag-dots span {
  width: 0.25rem;
  height: 0.25rem;
  border-radius: 50%;
  background: currentColor;
  animation: skeleton-pulse 1.2s infinite ease-in-out;
}
.tag-dots span:nth-child(2) {
  animation-delay: 0.2s;
}
.tag-dots span:nth-child(3) {
  animation-delay: 0.4s;
}
@keyframes skeleton-pulse {
  0%,
  80%,
  100% {
    opacity: 0.25;
    transform: scale(0.85);
  }
  40% {
    opacity: 1;
    transform: scale(1);
  }
}
/* 时长用等宽数字，避免每秒跳动时标签宽度抖动 */
.tag-elapsed {
  font-variant-numeric: tabular-nums;
  opacity: 0.75;
}
.node-tag.warn {
  background: var(--color-tag-warn-bg);
  color: var(--color-tag-warn-fg);
}
.node-tag.err {
  background: var(--color-tag-err-bg);
  color: var(--color-tag-err-fg);
}
.node-heartbeat {
  display: inline-flex;
  align-items: center;
  font-size: 0.7rem;
  font-weight: 500;
  /* 语义令牌：与危险/错误色同源，深色主题下自动换成对比度达标的亮红 */
  color: var(--danger-fg);
  background: var(--danger-subtle-bg);
  border-radius: 0.25rem;
  padding: 0 0.35rem;
  margin-left: 0.25rem;
  flex-shrink: 0;
}

/* ── 折叠体 ──
   兄弟元素（思考过程 / 工具调用 / 文本回复）之间、以及头部到首个子元素的纵向间隔，
   全部引用统一变量 --msg-gap，确保「助手 ↔ 思考过程」与「思考过程 ↔ 工具调用」等
   所有间隔完全一致（机制化保障，而非散落硬编码）。 */
.node-body {
  display: flex;
  flex-direction: column;
  gap: var(--msg-gap, 0.6rem);
  padding: var(--msg-gap, 0.6rem) 0 0;
}

/* 子流区域：与折叠体同一套纵向节奏（同一个 --msg-gap），因此「用户气泡 ↔ 回答」
   与「骨架 ↔ 子步骤」的间隔完全一致。只在真有子流时渲染，空区域不留间距。 */
.node-subtree {
  display: flex;
  flex-direction: column;
  gap: var(--msg-gap, 0.6rem);
  padding: var(--msg-gap, 0.6rem) 0 0;
}

/* ── 响应流排版（现代扁平 agent 风格）──
   非用户响应节点（正文 / 折叠叶 / 容器骨架）统一无框扁平：
   直接落在聊天背景上，仅由「节点头（图标 + 名称 + 折叠箭头）」分组，
   去掉背景卡片与外描边，消除「卡片内边距 + 条目间距」双层空白叠加造成的稀疏感。
   代码块（.json / markdown pre）属于内容块，保留底色以保证可读性；
   交互类卡片（待响应提问 / 补充参数）保留淡表面以维持操作可辨识性。 */
.msg.type-body:not(.user),
.msg.type-notice,
.msg.type-skeleton {
  padding: 0.12rem var(--card-pad-x, 0.5rem);
}
</style>
