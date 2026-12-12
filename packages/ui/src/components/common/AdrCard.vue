<!--
  AdrCard — 通用"列表项"卡片（VDFS 节点的一张卡）

  适用于工作台中栏列表：模型 / MCP / 技能 / 智能体 / 设置分区…
  一切由 `vdfs.list` 下发的节点，卡片本身不认识资源类型。

  视觉风格对齐会话卡片：
  - 状态点 + 标题行
  - 副标题（描述预览）
  - 元信息行（来源/类型/其他标签）
-->
<template>
  <div
    class="vdfs-card"
    :class="{ active: isActive, disabled }"
    role="option"
    :tabindex="disabled || !tabStop ? -1 : 0"
    :aria-selected="isActive"
    :aria-disabled="disabled"
    :aria-label="accessibleLabel"
    @click="activate"
    @keydown.enter="activate"
    @keydown.space.prevent="activate"
  >
    <!-- 状态条 + 类型图标 + 标题（状态点可由后端控制隐藏） -->
    <div class="card-header">
      <div v-if="showStatus" class="status-area">
        <span :class="['status-dot', statusClass]" :title="statusTitle" />
      </div>
      <Icon v-if="icon" :value="icon" class="card-icon" />
      <div class="title-row">
        <span class="title-text" :title="title">{{ title }}</span>
        <span v-if="badge" class="activity-text" :class="badgeClass">{{ badge }}</span>
      </div>
    </div>

    <!-- 副标题（描述） -->
    <div v-if="previewText" class="card-preview">
      <span class="preview-text">{{ previewText }}</span>
    </div>

    <!-- 元信息行 -->
    <div v-if="$slots.meta || tags.length" class="card-meta">
      <slot name="meta" />
      <template v-for="(tag, i) in tags" :key="i">
        <span class="tag" :class="`tag-${tag.kind || 'default'}`" :title="tag.title">{{ tag.label }}</span>
      </template>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import Icon from './Icon.vue'

interface Tag {
  label: string
  kind?: 'default' | 'primary' | 'success' | 'warn' | 'info' | 'muted'
  title?: string
}

interface AdrCardProps {
  title: string
  subtitle?: string
  status?: 'active' | 'working' | 'disabled' | 'warning' | 'error' | 'muted'
  statusTitle?: string
  badge?: string
  badgeKind?: 'default' | 'primary' | 'success' | 'warn' | 'info'
  isActive?: boolean
  disabled?: boolean
  tags?: Tag[]
  /** 类型图标字符串（后端自报的 `plugin_icon`；解析与兜底见 `icons/`） */
  icon?: string
  /** 是否显示状态点（由节点 status 决定；无状态的类型由调用方关闭） */
  showStatus?: boolean
  /** 长列表按 roving tabindex：只有当前浏览项进入 Tab 顺序 */
  tabStop?: boolean
}

const props = withDefaults(defineProps<AdrCardProps>(), {
  status: 'active',
  statusTitle: '',
  badgeKind: 'default',
  isActive: false,
  disabled: false,
  tags: () => [],
  showStatus: true,
  tabStop: true,
})

const emit = defineEmits<{
  (e: 'click'): void
}>()

const statusClass = computed(() => `status-${props.status}`)
const badgeClass = computed(() => `kind-${props.badgeKind}`)

/**
 * 列表预览：把描述收成一行纯文本。
 *
 * `subtitle` 是用户消息 / 模型回复的原文，常带 Markdown 强调、行内代码、
 * 标题与列表前缀。卡片预览不做 Markdown 渲染（它是列表，不是正文），
 * 原样显示就会出现「**16 个目录**」这种裸露标记。这里只做展示层清洗：
 * 去掉标记、压平空白，让两行预览读起来像一句话；内容语义不变。
 */
const previewText = computed(() => plainPreview(props.subtitle ?? ''))

function plainPreview(text: string): string {
  return text
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
    .replace(/^#{1,6}\s+/gm, '')
    .replace(/^>\s?/gm, '')
    .replace(/^[-*+]\s+/gm, '')
    .replace(/^\d+\.\s+/gm, '')
    .replace(/(\*\*|__|~~|`)/g, '')
    .replace(/\s+/g, ' ')
    .trim()
}

/**
 * 可访问名称带上状态：状态点只有鼠标 `title`，读屏用户只看得到标题，
 * 听不到「运行中 / 失败 / 已禁用」。
 */
const accessibleLabel = computed(() => {
  const parts = [props.title]
  const status = props.statusTitle || props.badge
  if (status) parts.push(status)
  parts.push(...props.tags.map((tag) => tag.label))
  return [...new Set(parts)].join('，')
})

function activate() {
  if (!props.disabled) emit('click')
}
</script>

<style scoped>
.vdfs-card {
  margin: var(--space-1) var(--space-2);
  padding: var(--space-2) var(--space-3);
  background: var(--surface-overlay);
  border: 1px solid var(--border-default);
  border-radius: var(--radius-lg);
  cursor: pointer;
  transition: background-color var(--motion-fast) var(--motion-ease),
    border-color var(--motion-fast) var(--motion-ease),
    box-shadow var(--motion-fast) var(--motion-ease);
  user-select: none;
}

/* hover 只给轻微的边框加深与阴影，不用 accent；选中态才是 accent 边框 +
   背景填充的强信号。两者同色时，鼠标停在哪一项上，看起来都像「已选中」，
   在「列表未选中但详情铺着新建草稿」的场景下尤其误导。 */
.vdfs-card:hover {
  border-color: var(--border-strong);
  box-shadow: var(--shadow-1);
}

.vdfs-card.active {
  border-color: var(--accent);
  background: var(--surface-selected);
}

.vdfs-card.disabled {
  opacity: 0.55;
}

/* 状态条 + 标题 */
.card-header {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  margin-bottom: var(--space-1);
}

.status-area {
  display: flex;
  align-items: center;
  flex-shrink: 0;
}

.status-dot {
  display: inline-block;
  width: 0.4375rem;
  height: 0.4375rem;
  border-radius: var(--radius-full);
  background: var(--text-disabled);
  flex-shrink: 0;
}
.status-dot.status-active { background: var(--success-solid); }
/* working：工作中（如会话处理中）——accent 色脉冲点 */
.status-dot.status-working {
  background: var(--accent);
  animation: status-pulse 1.4s var(--motion-ease, ease-in-out) infinite;
}
@keyframes status-pulse {
  0%, 100% { box-shadow: 0 0 0 0 transparent; opacity: 1; }
  50% { box-shadow: 0 0 0 0.25rem var(--accent-subtle-bg, rgba(0, 0, 0, 0.15)); opacity: 0.75; }
}
@media (prefers-reduced-motion: reduce) {
  .status-dot.status-working { animation: none; }
}
.status-dot.status-disabled { background: var(--border-strong); }
.status-dot.status-warning { background: var(--warning-solid); }
.status-dot.status-error { background: var(--danger-solid); }
.status-dot.status-muted { background: var(--text-disabled); }

/* 类型图标 */
.card-icon {
  /* 列表内图标 16px：`Icon` 不写死尺寸（根元素即 `<svg>`，class 直接命中），
     由本容器定，与侧栏的 20px 各自成立而互不影响。 */
  width: 1rem;
  height: 1rem;
  flex-shrink: 0;
  color: var(--text-secondary);
}

.title-row {
  flex: 1;
  display: flex;
  align-items: center;
  gap: var(--space-2);
  min-width: 0;
}

.title-text {
  font-size: var(--font-size-base);
  font-weight: var(--font-weight-semibold);
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex: 1;
}

.activity-text {
  font-size: var(--font-size-xs);
  color: var(--text-muted);
  flex-shrink: 0;
}
.activity-text.kind-primary { color: var(--accent); }
.activity-text.kind-success { color: var(--success-fg); }
.activity-text.kind-warn { color: var(--warning-fg); }
.activity-text.kind-info { color: var(--info-fg); }

/* 副标题 */
.card-preview {
  margin: var(--space-1) 0;
  font-size: var(--font-size-xs);
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* 元信息：保持单行。原先 flex-wrap:wrap 在窄屏（列表被压到 ~8rem）时把
   「来源 / 条数 / 时间」拆成三行，一张卡被撑得又高又碎。现在不换行、溢出省略，
   meta 是辅助信息，窄屏下截断优于逐行堆叠。 */
.card-meta {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  flex-wrap: nowrap;
  overflow: hidden;
  margin-top: var(--space-1);
  font-size: var(--font-size-xs);
  color: var(--text-muted);
}

.card-meta > * {
  flex-shrink: 0;
}

.tag {
  padding: 0.1rem 0.4rem;
  background: var(--surface-sunken);
  border-radius: var(--radius-sm);
  /* 元信息已经压到 11px 的下限，别再小一号：0.65rem（10.4px）在浅色令牌的
     --text-muted 上偏细，读「3 条 / 1 小时前」要眯眼。用字体令牌与别处对齐。 */
  font-size: var(--font-size-xs);
}
.tag-primary { background: var(--accent-subtle-bg); color: var(--accent); }
.tag-success { background: var(--success-bg); color: var(--success-fg); }
.tag-warn    { background: var(--warning-bg); color: var(--warning-fg); }
.tag-info    { background: var(--info-bg); color: var(--info-fg); }
.tag-muted   { background: var(--surface-sunken); color: var(--text-muted); }

/* 描述给两行：列表卡片宽度受 Workbench 中栏约束（窄屏还会进一步收缩），
   单行 nowrap 会把「当前目录下共有 **27 个条目**（13 个目录…」这类有用信息
   砍成半句。两行截断既能读全意图，又不会让卡片无限变高。标题仍保持单行——
   标题是身份，被截断有 title 属性兜底；描述是辅助信息，两行足够。

   `white-space: normal` 不能省：父级 .card-preview 是单行的 nowrap，span 会继承；
   在 nowrap 下 -webkit-line-clamp 失效，实测变成「一行硬裁、连省略号都没有」，
   与上面这句两行的承诺不符。显式恢复换行才让 clamp 与末尾省略号真正生效。 */
.preview-text {
  font-size: var(--font-size-xs);
  color: var(--text-secondary);
  line-height: 1.4;
  overflow: hidden;
  white-space: normal;
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  line-clamp: 2;
}
</style>
