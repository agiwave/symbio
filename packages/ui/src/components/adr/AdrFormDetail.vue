<!--
  AdrFormDetail — VDFS `form` 渲染器（定义驱动表单）

  职责：把节点的 `schema`（宿主方言的呈现描述，此处为 DetailDefinition）交给
  通用渲染器 DetailForm 动态生成表单，并把保存桥接到 VDFS 传输。

  ## 两个入参各归各位

  - **定义** = `node.schema`（provider 下发，VDFS 只透传）；
  - **取值** = `data` —— 页面层 `vdfs.read` 拿到的 `AdrContent.text` 经 JSON
    parse 后的**表单模型对象**，显式传给渲染器的 `values` 入参。
    节点自身不携带正文，取值只有这一条来源。

  ## 通道适配

  VDFS 的通道是 `vdfs.read` / `vdfs.write`：预填来自 `values`，保存交回字段值
  由页面写回 `vdfs.write`。**binding 原样保留后端声明**（漏声明才兜底 `option`）：
  `upload` 是清单型资源的自述——DetailForm 据此在保存载荷里带上按 `id_from`
  派生的 id，草稿新建因此能具名写入（「配置型资源的地址就是它的身份」）。
  曾把它一律归一成 `option`，等于丢弃后端声明，新建保存永远匿名、名字对不上。

  校验仍由 provider 自持（`vdfs.write` 失败带回字段级错误）。

  ## 动作

  本渲染器**不计算机制动作**：重命名 / 删除由页面单点算好后经 `mechanism-actions`
  传入（DetailShell 负责与定义声明的动作合并、同 id 去重）。定义里声明的
  `vdfs.delete` 因此不会和机制兜底的 `vdfs.delete` 变成两个按钮——那条去重规则只有一份实现。
-->
<template>
  <div class="vdfs-form">
    <!-- 字段级校验横幅：provider 自持校验的产物，机制只负责展示 -->
    <div v-if="error || fieldErrors.length" class="vdfs-banner">
      <p v-if="error" class="banner-msg">{{ error }}</p>
      <ul v-if="fieldErrors.length" class="banner-fields">
        <li v-for="f in fieldErrors" :key="f.field">
          <code>{{ fieldLabelOf(f.field) }}</code>
          <span>{{ f.message }}</span>
        </li>
      </ul>
    </div>
    <p v-if="!capabilities.mutable" class="readonly-note">系统管理，不可编辑</p>
    <DetailForm
      :definition="definition"
      :node="node"
      :values="values"
      :field-errors="fieldErrors"
      :capabilities="capabilities"
      :readonly="!capabilities.mutable"
      :saving="saving"
      :testing="testing"
      :busy-action-id="busyActionId"
      @action="onAction"
      @dirty-change="(dirty) => $emit('dirty-change', dirty)"
    />
  </div>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import DetailForm from './DetailForm.vue'
import type { AdrRendererProps } from './rendererContract'
import {
  ADR_ACTION_SANDBOX_COPY,
  VDFS_ACT_DELETE,
  VDFS_ACTION_EXPORT,
  VDFS_ACTION_TEST,
  isAdrDraft,
  adrAccessOf,
  type DetailDefinition,
} from '@/schemas/adr'

const props = withDefaults(defineProps<AdrRendererProps>(), {
  // `data` 刻意不给默认值：它的类型是 `unknown`（文本 / 字段对象都可能），
  // 而 `withDefaults` 只接受工厂函数形式的默认值——给 `null` 会让 `data` 的
  // 解析类型退化成 `null`。缺省即 `undefined`，`values` 计算属性已把
  // `undefined` 归一为 `null`（与其余三个渲染器的口径一致）。
  error: '',
  fieldErrors: () => [],
  saving: false,
  testing: false,
})

const emit = defineEmits<{
  /** 转发动作标识、声明载荷与可选文件；执行与结果归页面层。 */
  (e: 'action', id: string, payload?: unknown, file?: File): void
  (e: 'dirty-change', dirty: boolean): void
}>()

/** 动作原样上抛：本渲染器不实现执行方式（保存 / 删除 / 导航归页面层机制）。 */
function onAction(id: string, payload?: unknown, file?: File): void {
  if (file) emit('action', id, payload, file)
  else emit('action', id, payload)
}

const access = computed(() => adrAccessOf(props.node))

/** 后端字段级错误的机器 key → 表单里的中文 label（表格追加行号与列名） */
function fieldLabelOf(key: string): string {
  const [fieldKey, rowIndex, columnKey] = key.split('.')
  for (const sec of (props.node.schema as DetailDefinition | undefined)?.sections ?? []) {
    const field = sec.fields.find((x) => x.key === fieldKey)
    if (!field) continue
    if (rowIndex === undefined || columnKey === undefined) return field.label || key
    const row = Number(rowIndex)
    if (!Number.isSafeInteger(row) || row < 0) return key
    const column = field.columns?.find((x) => x.key === columnKey)
    return `${field.label || fieldKey} · 第 ${row + 1} 行 · ${column?.label || columnKey}`
  }
  return key
}

/** 草稿只禁用依赖已存在资源的动作；测试连接可验证当前字段。 */
const DRAFT_UNAVAILABLE_ACTIONS = new Set<string>([
  VDFS_ACT_DELETE,
  VDFS_ACTION_EXPORT,
  'open-container',
  ADR_ACTION_SANDBOX_COPY,
])

/**
 * 通道适配：数据一律由 VDFS 承载（`vdfs.read` 取值、`vdfs.write` 保存）。
 * **binding 保留后端声明**（漏声明才兜底 `option`）：`upload` 是自述「保存交回
 * id + 完整字段值」，DetailForm 据此派生 id——草稿新建因此具名写入，名字即身份。
 * 不可写节点同时剥掉写相关的定义动作（避免渲染出无效的「保存」按钮）。
 */
const definition = computed<DetailDefinition>(() => {
  const raw = (props.node.schema ?? {}) as DetailDefinition
  const draft = isAdrDraft(props.node)
  return {
    ...raw,
    // 防御：provider 漏挂 schema 时仍在 sections 上给空数组——DetailForm 直接
    // 遍历它渲染字段，缺了会 TypeError 白屏。这是机制兜底，不替代 provider
    // 正确下发 schema（见 sandbox 插件 archive_node 的修复）。
    sections: raw.sections ?? [],
    binding: raw.binding || 'option',
    // 只读节点原先整表剥掉动作（避免渲染出无效的「保存」/「删除」），但
    // **不依赖原条目写权限**的动作必须保留：「浏览内部」是纯导航，
    // 「测试连接」是只读自检，「导出」是只读打包，「复制」新建另一份档案。
    // 写动作仍由 provider 的可信管理上下文把关，不由前端授权。
    actions: (access.value.write
      ? raw.actions
      : (raw.actions ?? []).filter(
          (a) =>
            a.id === 'open-container' || a.id === ADR_ACTION_SANDBOX_COPY || a.id === VDFS_ACTION_TEST || a.id === VDFS_ACTION_EXPORT
        )
    )?.filter((a) => !draft || !DRAFT_UNAVAILABLE_ACTIONS.has(a.id)),
  }
})

/**
 * 详情定义**声明了**「测试连接」⇒ 能力位为真。
 *
 * 定义是后端下发（`detail_definition`），故「该资源能否自检」的知识仍在后端；
 * 前端只把它翻译成 DetailForm 的条件键（`cap.test_connection`），不自行猜测。
 */
const testable = computed(() =>
  (definition.value.actions ?? []).some((a) => a.id === VDFS_ACTION_TEST)
)

/** 表单模型对象：页面层 `vdfs.read` 的文本按 JSON 解析后的字段值 */
const values = computed<Record<string, unknown> | null>(() =>
  props.data && typeof props.data === 'object' ? (props.data as Record<string, unknown>) : null
)

/** 访问位 → 能力（VDFS 里能力就是访问位，不存在类型特判） */
const capabilities = computed<Record<string, boolean>>(() => ({
  mutable: access.value.write,
  test_connection: testable.value,
}))
</script>

<style scoped>
.vdfs-form {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
}
.vdfs-banner {
  flex-shrink: 0;
  margin: 0.5rem 1rem 0;
  padding: 0.5rem 0.75rem;
  border: 1px solid var(--danger-border);
  border-radius: var(--radius-md);
  background: var(--danger-subtle-bg);
}
.readonly-note {
  flex-shrink: 0;
  margin: 0.5rem 1rem 0;
  font-size: 0.78rem;
  color: var(--text-muted);
}
.banner-msg {
  margin: 0;
  font-size: 0.8rem;
  color: var(--danger-fg);
}
.banner-fields {
  margin: 0.35rem 0 0;
  padding-left: 1.1rem;
  font-size: 0.75rem;
  color: var(--text-secondary);
}
.banner-fields code {
  font-family: var(--font-mono);
  margin-right: 0.4rem;
  color: var(--text-primary);
}
</style>
