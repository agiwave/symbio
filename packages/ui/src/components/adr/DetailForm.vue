<!--
  DetailForm — 定义驱动的通用详情渲染器（机制内置，唯一实现）

  消费后端下发的 DetailDefinition（经 VDFS 节点的 `schema` 字段透传；预设联动 / 动态候选 /
  密码显隐 / 数字范围 / 折叠分区 / 条件徽标动作 / id·name 派生回落链），
  动态生成交互不复杂的详情页——新增此类详情 = 后端下发定义即可，
  前端零页面/零 ts 开发。

  两个入参分工明确（VDFS 口径）：
  - `node`    —— 被编辑的**资源节点**（AdrNode）：提供 kind / name / title 与
                 场景扩展字段（flatten 到顶层），参与标题回落链与条件求值；
  - `values`  —— **表单模型对象**：字段当前值。它来自 `vdfs.read` 的
                 `AdrContent.text`（JSON 文本由数据层 parse）或选项节点的 `data`。
                 节点自身不携带正文——正文只有 `vdfs.read` 这一条来源。

  绑定模式（definition.binding）：
  - upload  ：清单型资源。保存 emit `save`，首个参数含派生/回显的 id 与全部字段值；
              动作 payload 作为第二个参数独立交出，不混入字段值。
  - info    ：只读概览。无保存，static 字段取值优先来自 `values`，
              缺省时取节点顶层的扩展字段，动作仅限 open-container / delete 等
              机制通道动作（如 agent 目录概览）。
  - option  ：数据来自外部、保存只交回纯字段值——VDFS 的 `form` 节点
              （AdrFormDetail 适配）与级联选项表单都走这一形态。

  结构化 widget 表单模型约定（与后端 validate_manifest 两侧一致）：
  list = 字符串数组（编辑态每行一项）；map = 键值对（编辑态每行 KEY=VALUE）。

  解析顺序（详情页分发）：按 ext 命中的专属渲染器 → 本渲染器（ext = form）
  → 通用兜底（registry/adrRenderers 登记）。
  智能体聊天工作区 / appearance 即时生效 / about 信息展示等复杂详情
  不适用本渲染器，各自登记专属组件。
-->
<template>
  <DetailShell
    :actions="visibleActions"
    :busy="busyFlags"
    :disabled="disabledFlags"
    panel
    @run="runAction"
  >
    <!-- 标题栏只占一行：副标题与字段内容重复，仅保留在悬浮提示中。 -->
    <template #title>
      <div
        class="title-line"
        :title="subtitleParts.length ? [displayTitle, ...subtitleParts].join(' · ') : displayTitle"
      >
        <h2 class="title-text">{{ displayTitle }}</h2>
        <span v-for="(b, i) in visibleBadges" :key="i" class="badge" :class="b.style">
          {{ b.label }}
        </span>
      </div>
    </template>

    <!-- 表单主体：分区（可折叠）+ 字段行 -->
    <div v-overlay-scrollbar class="form-body">
      <!-- 必填预检的错误行：后端校验仍是最终权威，这里只差一步往返与定位 -->
      <p v-if="requiredError" class="form-required-error" role="alert">{{ requiredError }}</p>
      <template v-for="(sec, si) in definition.sections" :key="si">
        <button
          v-if="sec.title && sectionVisible(sec)"
          type="button"
          class="advanced-toggle"
          :aria-expanded="!collapsed[si]"
          @click="toggleSection(si)"
        >
          <span class="chevron" :class="{ open: !collapsed[si] }">▸</span>
          {{ sec.title }}
        </button>
        <div v-if="sectionVisible(sec)" v-show="!collapsed[si]" class="setting-group" :class="{ 'advanced-group': sec.title }">
          <template v-for="f in sec.fields" :key="f.key">
            <div v-if="fieldVisible(f)" class="setting-item" :class="{ column: widgetIsFullWidth(f), 'field-invalid': fieldHasError(f) }">
            <div class="setting-info">
              <label :for="isLabelable(f) ? fieldControlId(f) : undefined">{{ f.label }}<span v-if="f.required" class="required">*</span></label>
              <p v-if="f.description" :id="fieldDescriptionId(f)" class="setting-desc">{{ f.description }}</p>
              <p v-if="fieldErrorText(f)" :id="fieldErrorId(f)" class="field-error" role="alert">{{ fieldErrorText(f) }}</p>
            </div>

            <!-- static（只读展示：info 绑定概览 / 只读字段；options 作值→标签映射） -->
            <div v-if="specOf(f).tag === 'static'" class="static-value">{{ staticDisplayOf(f, form[f.key]) }}</div>

            <!-- form（结构化子对象：摘要 + 打开子表单） -->
            <div v-else-if="specOf(f).tag === 'form'" class="input-row">
              <span class="sub-summary">{{ subSummaryOf(f, form[f.key]) }}</span>
              <button
                type="button"
                class="icon-btn"
                :title="`配置「${f.label}」`"
                :aria-describedby="fieldDescribedBy(f)"
                :disabled="fieldDisabled(f)"
                @click="openSubForm(f)"
              >
                <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2">
                  <path d="M12 20h9" />
                  <path d="M16.5 3.5a2.121 2.121 0 1 1 3 3L7 19l-4 1 1-4 12.5-12.5z" />
                </svg>
              </button>
            </div>

            <!-- table（对象数组：按 columns 渲染可编排行表格） -->
            <div v-else-if="specOf(f).tag === 'table'" class="table-widget">
              <div class="table-scroll" tabindex="0" role="region" :aria-label="`${f.label}表格`">
                <table class="table-grid">
                <thead>
                  <tr>
                    <th v-for="c in f.columns ?? []" :key="c.key">{{ c.label }}</th>
                    <th class="table-ops-head" aria-label="操作"></th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="(row, ri) in tableRowsOf(f)" :key="tableRowKey(row)">
                    <td v-for="c in f.columns ?? []" :key="c.key">
                      <select
                        v-if="(c.widget || 'text') === 'select'"
                        v-model="row[c.key]"
                        :class="{ 'input-invalid': tableCellErrorText(f, ri, c.key) }"
                        :aria-invalid="Boolean(tableCellErrorText(f, ri, c.key))"
                        :aria-describedby="tableCellDescribedBy(f, ri, c.key)"
                        :aria-label="c.label"
                        :disabled="fieldDisabled(f)"
                      >
                        <option value="">请选择</option>
                        <option v-for="o in c.options ?? []" :key="o.value" :value="o.value">
                          {{ o.label }}
                        </option>
                      </select>
                      <template v-else-if="c.widget === 'datalist'">
                        <input
                          v-model="row[c.key]"
                          :list="`table-dl-${uid}-${f.key}-${ri}`"
                          :class="{ 'input-invalid': tableCellErrorText(f, ri, c.key) }"
                          :aria-invalid="Boolean(tableCellErrorText(f, ri, c.key))"
                          :aria-describedby="tableCellDescribedBy(f, ri, c.key)"
                          :aria-label="c.label"
                          :placeholder="c.placeholder ?? ''"
                          :disabled="fieldDisabled(f)"
                        />
                        <datalist :id="`table-dl-${uid}-${f.key}-${ri}`">
                          <option v-for="o in c.options ?? []" :key="o.value" :value="o.value" />
                        </datalist>
                      </template>
                      <input
                        v-else
                        v-model="row[c.key]"
                        :class="{ 'input-invalid': tableCellErrorText(f, ri, c.key) }"
                        :aria-invalid="Boolean(tableCellErrorText(f, ri, c.key))"
                        :aria-describedby="tableCellDescribedBy(f, ri, c.key)"
                        :type="(c.widget || 'text') === 'number' ? 'number' : 'text'"
                        :aria-label="c.label"
                        :placeholder="c.placeholder ?? ''"
                        :disabled="fieldDisabled(f)"
                      />
                      <span v-if="tableCellErrorText(f, ri, c.key)" :id="tableCellErrorId(f, ri, c.key)" class="field-error" role="alert">
                        {{ tableCellErrorText(f, ri, c.key) }}
                      </span>
                    </td>
                    <td class="table-ops">
                      <div class="table-row-actions">
                        <button
                          type="button"
                          class="icon-btn"
                          :title="`上移第 ${ri + 1} 行`"
                          :aria-label="`上移第 ${ri + 1} 行`"
                          :disabled="fieldDisabled(f) || ri === 0"
                          @click="moveTableRow(f, ri, ri - 1)"
                        >↑</button>
                        <button
                          type="button"
                          class="icon-btn"
                          :title="`下移第 ${ri + 1} 行`"
                          :aria-label="`下移第 ${ri + 1} 行`"
                          :disabled="fieldDisabled(f) || ri === tableRowsOf(f).length - 1"
                          @click="moveTableRow(f, ri, ri + 1)"
                        >↓</button>
                        <button
                          type="button"
                          class="icon-btn"
                          :title="`复制第 ${ri + 1} 行`"
                          :aria-label="`复制第 ${ri + 1} 行`"
                          :disabled="fieldDisabled(f)"
                          @click="duplicateTableRow(f, ri)"
                        >⧉</button>
                        <button
                          type="button"
                          class="icon-btn danger"
                          :title="`删除第 ${ri + 1} 行`"
                          :aria-label="`删除第 ${ri + 1} 行`"
                          :disabled="fieldDisabled(f)"
                          @click="removeTableRow(f, ri)"
                        >
                          ×
                        </button>
                      </div>
                    </td>
                  </tr>
                </tbody>
              </table>
              </div>
              <p v-if="tableRowsOf(f).length === 0" class="table-empty">
                暂无行，点击「添加一行」开始配置
              </p>
              <button
                type="button"
                class="table-add"
                :disabled="fieldDisabled(f)"
                @click="addTableRow(f)"
              >
                + 添加一行
              </button>
            </div>

            <!-- toggle -->
            <label v-else-if="specOf(f).tag === 'toggle'" class="toggle">
              <input
                type="checkbox"
                v-model="form[f.key]"
                :aria-label="f.label"
                :aria-required="f.required ? 'true' : undefined"
                :aria-describedby="fieldDescribedBy(f)"
                :disabled="fieldDisabled(f)"
              />
              <span class="toggle-slider" />
            </label>

            <!-- select（静态或预设动态选项） -->
            <select
              v-else-if="specOf(f).tag === 'select'"
              :id="fieldControlId(f)"
              v-model="form[f.key]"
              :aria-label="f.label"
              :aria-required="f.required ? 'true' : undefined"
              :aria-describedby="fieldDescribedBy(f)"
              :disabled="fieldDisabled(f)"
              @change="onPresetFieldChange(f)"
            >
              <option v-for="o in fieldOptions(f)" :key="o.value" :value="o.value">{{ o.label }}</option>
            </select>

            <!-- multi_select（多选下拉：值是字符串数组，候选项由后端下发） -->
            <select
              v-else-if="specOf(f).tag === 'multi_select'"
              :id="fieldControlId(f)"
              v-model="form[f.key]"
              multiple
              :size="Math.min(6, fieldOptions(f).length) || 3"
              :aria-label="f.label"
              :aria-required="f.required ? 'true' : undefined"
              :aria-describedby="fieldDescribedBy(f)"
              :disabled="fieldDisabled(f)"
            >
              <option v-for="o in fieldOptions(f)" :key="o.value" :value="o.value">{{ o.label }}</option>
            </select>

            <!-- textarea / list（每行一项）/ map（每行 KEY=VALUE） -->
            <textarea
              v-else-if="specOf(f).tag === 'textarea'"
              :id="fieldControlId(f)"
              v-model="form[f.key]"
              :aria-label="f.label"
              :aria-required="f.required ? 'true' : undefined"
              :aria-describedby="fieldDescribedBy(f)"
              :rows="f.rows ?? 3"
              :placeholder="widgetPlaceholderOf(f)"
              :disabled="fieldDisabled(f)"
              spellcheck="false"
            />

            <!-- text / password / number / datalist / path（path 可带统一取值入口） -->
            <div v-else-if="specOf(f).revealable" class="input-row">
              <input
                :id="fieldControlId(f)"
                v-model="form[f.key]"
                :type="reveal[f.key] ? 'text' : 'password'"
                :aria-label="f.label"
                :aria-required="f.required ? 'true' : undefined"
                :aria-describedby="fieldDescribedBy(f)"
                :placeholder="f.placeholder"
                :disabled="fieldDisabled(f)"
              />
              <button
                type="button"
                class="icon-btn"
                :title="reveal[f.key] ? '隐藏' : '显示'"
                :disabled="fieldDisabled(f)"
                @click="reveal[f.key] = !reveal[f.key]"
              >
                <svg v-if="reveal[f.key]" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2">
                  <path d="M17.94 17.94A10.07 10.07 0 0 1 12 20c-7 0-11-8-11-8a18.45 18.45 0 0 1 5.06-5.94M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a18.5 18.5 0 0 1-2.16 3.19m-6.72-1.07a3 3 0 1 1-4.24-4.24" />
                  <line x1="1" y1="1" x2="23" y2="23" />
                </svg>
                <svg v-else viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2">
                  <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z" />
                  <circle cx="12" cy="12" r="3" />
                </svg>
              </button>
            </div>

            <input
              v-else-if="specOf(f).inputType === 'number'"
              :id="fieldControlId(f)"
              v-model.number="form[f.key]"
              type="number"
              :aria-label="f.label"
              :aria-required="f.required ? 'true' : undefined"
              :aria-describedby="fieldDescribedBy(f)"
              :min="f.min"
              :max="f.max"
              :step="f.step"
              :placeholder="widgetPlaceholderOf(f)"
              :disabled="fieldDisabled(f)"
            />

            <div v-else-if="specOf(f).datalist" class="input-wrap">
              <input
                :id="fieldControlId(f)"
                v-model="form[f.key]"
                type="text"
                :list="`dl-${uid}-${f.key}`"
                :aria-label="f.label"
                :aria-required="f.required ? 'true' : undefined"
                :aria-describedby="fieldDescribedBy(f)"
                :placeholder="f.placeholder"
                :disabled="fieldDisabled(f)"
              />
              <datalist :id="`dl-${uid}-${f.key}`">
                <option v-for="(s, i) in fieldSuggestions(f)" :key="i" :value="s" />
              </datalist>
            </div>

            <div v-else class="input-row">
              <input
                :id="fieldControlId(f)"
                v-model="form[f.key]"
                :type="specOf(f).inputType ?? 'text'"
                :aria-label="f.label"
                :aria-required="f.required ? 'true' : undefined"
                :aria-describedby="fieldDescribedBy(f)"
                :placeholder="widgetPlaceholderOf(f)"
                :disabled="fieldDisabled(f)"
              />
              <!-- 统一路径取值（embedded 原生对话框 / browser Server 目录选择器） -->
              <button
                v-if="f.pick"
                type="button"
                class="icon-btn"
                :title="f.pick === DETAIL_PICK_DIRECTORY ? '选择目录' : '选择文件'"
                :disabled="fieldDisabled(f)"
                @click="onPick(f)"
              >
                <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2">
                  <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
                </svg>
              </button>
            </div>
            </div>
          </template>
        </div>
      </template>
    </div>

    <!-- 结构化子对象（widget = form）的编辑承载：递归复用本渲染器，保存回写父字段键 -->
    <Teleport to="body">
      <BaseModal v-if="subField" :visible="true" panel-class="sub-form-dialog" @close="closeSubForm">
        <DetailForm
          :definition="subDefinitionOf(subField)"
          :node="null"
          :values="subValues"
          :capabilities="EMPTY_CAPABILITIES"
          :readonly="readonly"
          @action="onSubAction"
          @cancel="closeSubForm"
        />
      </BaseModal>
    </Teleport>

    <!-- 动作载荷来自本地文件（DetailAction.pack）：原生文件选择器只能由渲染器唤起，
         故这里挂一个不可见的 input，由 openPack 按需 click。 -->
    <input
      ref="packInput"
      type="file"
      class="pack-input"
      tabindex="-1"
      aria-hidden="true"
      aria-label="选择动作载荷文件"
      @change="onPackChange"
    />

    <DirectoryPicker
      v-if="pickerField"
      :visible="true"
      :title="`选择${pickerField.label}`"
      :initial-path="typeof form[pickerField.key] === 'string' ? form[pickerField.key] : ''"
      @close="pickerField = null"
      @select="onDirectorySelected"
    />
  </DetailShell>
</template>

<script setup lang="ts">
import { computed, nextTick, onMounted, reactive, ref, watch } from 'vue'
import { vOverlayScrollbar } from '@/directives/overlayScrollbar'
import DetailShell from './DetailShell.vue'
import BaseModal from '@/components/common/BaseModal.vue'
import DirectoryPicker from '@/components/common/DirectoryPicker.vue'
import { useToast } from '@/composables/useToast'
import { pickPath } from '@/services/nativePick'
import {
  detailPresetFieldOptions,
  detailPresetFieldSuggestions,
  detailPresetOf,
  detailPresetPatch,
  evalDetailCondition,
  parseJsonText,
  projectDetailActions,
  tableNewRow,
  tableRemoveRow,
  tableRows,
  tableMoveRow,
  tableDuplicateRow,
  DETAIL_PICK_DIRECTORY,
  type DetailPick,
} from '@/schemas/adrForm'
import {
  widgetInitialOf,
  widgetIsFullWidth,
  widgetIsLabelable,
  widgetPlaceholderOf,
  widgetSpecOf,
  widgetToEdit,
} from '@/registry/formWidgets'
import { VDFS_ACTION_TEST } from '@/schemas/adr'
import { buildSave, type SaveContext } from './detailForm/save'
import { staticDisplayOf, subDefinitionOf, subSummaryOf } from './detailForm/display'
import type {
  DetailAction,
  DetailBadge,
  DetailCondition,
  DetailDefinition,
  DetailField,
  DetailSection,
  AdrFieldError,
  AdrNode,
} from '@/schemas/adr'

const props = withDefaults(
  defineProps<{
    /** 下发的详情页定义（本渲染器的唯一形态来源） */
    definition: DetailDefinition
    /** 被编辑的资源节点（null = 新建模式） */
    node: AdrNode | null
    /**
     * 表单模型对象（字段名 → 当前值）：来自 `vdfs.read` 内容的 JSON parse，
     * 或级联选项节点的 `data`。异步到位（挂载后才返回）时会触发一次预填。
     */
  values?: Record<string, unknown> | null
  /** 后端字段级校验错误（供逐字段就地高亮；机器 key → 文案） */
  fieldErrors?: AdrFieldError[]
  capabilities: Record<string, boolean>
    /** 资源只读态：由调用方从 cap.mutable 适配；无资源语义的子表单不启用。 */
  readonly?: boolean
  saving?: boolean
  testing?: boolean
  /** 正在执行的动作 id（精确到按钮；缺省时退回 `testing` 的整体忙态） */
  busyActionId?: string | null
  /** 新建模式下用于 ID 去重的现有 id 列表 */
  existingIds?: string[]
}>(),
  {
    values: null,
    fieldErrors: () => [],
    readonly: false,
    saving: false,
    testing: false,
    busyActionId: null,
    existingIds: () => [],
  }
)

const emit = defineEmits<{
  /**
   * 动作上抛（**与自定义渲染器同一契约**）：`id` + 声明载荷（可选文件）。
   * 保存 / 删除 / 进入下一级 / provider 动作都走这一个通道——本渲染器不实现
   * 执行方式，由页面层统一决定（写回 / 节点动作 / 导航）。
   */
  action: [id: string, payload?: unknown, file?: File]
  cancel: []
  /**
   * 表单是否有未保存改动。页面据此在切换节点 / 目录离开前弹确认，避免静默丢弃。
   * 只在值真的偏离预填基线时翻转（刷新同一节点不会误报）。
   */
  'dirty-change': [dirty: boolean]
}>()

const uid = Math.random().toString(36).slice(2, 8)

// ==================== 表单模型 ====================
// 字段值统一 any：v-model 双向绑定跨 7 种 widget 类型（checkbox/select/number/text）
const form = reactive<Record<string, any>>({})
const reveal = reactive<Record<string, boolean>>({})
const collapsed = reactive<Record<number, boolean>>({})

const isExisting = computed(() => Boolean(props.node?.name))
const isDefault = computed(() => Boolean(props.node && props.node.is_default === true))
const isUpload = computed(() => props.definition.binding === 'upload')
const isInfo = computed(() => props.definition.binding === 'info')

// ==================== 条件求值 ====================
/** 求值键：表单字段 / is_existing / is_default / cap.<name> / 节点自述扩展字段 / 正文模型 */
function valueOf(key: string): unknown {
  if (key === 'is_existing') return isExisting.value
  if (key === 'is_default') return isDefault.value
  if (key.startsWith('cap.')) {
    const name = key.slice(4)
    return props.capabilities[name]
  }
  const v = form[key]
  if (v !== undefined) return v
  // 节点自述扩展字段（线上 flatten 到顶层）是**运行时状态**的唯一来源：
  // engine 的 `running`、external_agent 的 `bound` 等徽标条件都靠它求值，
  // 少了这一级回退，运行时徽标永远不亮（字段模型里不会有这些键）。
  const nv = (props.node as Record<string, unknown> | null | undefined)?.[key]
  if (nv !== undefined) return nv
  // 正文模型兜底：provider 在 read 结果里注入、但**没有声明成字段**的投影键
  // （插件管理的装配位 `plugin_enabled` / `plugin_required` / `plugin_can_disable`）。
  // 后端契约是「动作条件对重读回来的模型求值」（plugin_manager 模块文档），
  // 少了这一级，装配动作的条件永远取不到键、整组按钮静默消失。
  return props.values?.[key]
}

/** 条件求值：作用域 = 本表单的字段模型（+ 机制键 `is_existing` / `is_default` / `cap.*` + 节点扩展字段 + 正文模型） */
function evalCond(c: DetailCondition | null | undefined): boolean {
  return evalDetailCondition(c, valueOf)
}

/** 字段条件显隐（visible_when 不满足时整行不渲染） */
function fieldVisible(f: DetailField): boolean {
  return evalCond(f.visible_when)
}

/** 分区条件显隐（不满足时标题与字段整组不渲染；求值同字段级） */
function sectionVisible(sec: DetailSection): boolean {
  return evalCond(sec.visible_when)
}

/**
 * 字段是否**禁用**（资源只读，或 `disabled_when` 成立；缺省条件 = 不禁用）。
 *
 * 与 `visible_when` 的分工：隐藏 = 这一项与当前场景无关；禁用 = 这一项存在、
 * 但此刻不能改（原因写在 `description` 里）。资源只读由调用方从 `cap.mutable`
 * 适配为 `readonly`，所有输入、toggle、表格与子表单入口共用这一判据。
 *
 * 判空是必须的，理由与动作侧 `actionDisabled` 逐字相同：`evalCond` 对空条件返回
 * `true`（那是为 `when` / `visible_when` 的「缺省即显示」服务的），
 * 写成 `!evalCond(...)` 会把「无条件」与「条件成立」两种相反情形都解释成不禁用。
 */
function fieldDisabled(f: DetailField): boolean {
  return props.readonly || Boolean(f.disabled_when && evalCond(f.disabled_when))
}

// ==================== 机制原生取值原语（DetailField.pick） ====================
//
// 后端唤不起原生对话框，故闭集（DETAIL_PICKS）里这几个取值由前端实现：
// 先取值、写入本字段，再由调用方按自己的绑定提交。
const { showToast } = useToast()
const pickerField = ref<DetailField | null>(null)

async function onPick(f: DetailField) {
  if (fieldDisabled(f)) return
  // 原生取值也会失败（权限 / 路径失效 / 系统对话框异常）。失败必须说出来，
  // 否则用户点完「选择目录」看到的是毫无反应，只能反复点。
  try {
    const initial = form[f.key]
    const picked = await pickPath(f.pick as DetailPick | undefined, {
      initialPath: typeof initial === 'string' ? initial : '',
      onBrowserPick: () => { pickerField.value = f },
    })
    if (picked != null) form[f.key] = picked
  } catch (e) {
    showToast('error', `${f.label}取值失败：${e instanceof Error ? e.message : String(e)}`)
  }
}

function onDirectorySelected(path: string) {
  if (pickerField.value && !fieldDisabled(pickerField.value)) form[pickerField.value.key] = path
  pickerField.value = null
}

// ==================== 机制原生取值原语（DetailAction.pack） ====================
//
// 与字段的 `pick` 同类：都表示「这一步要一个本地路径 / 文件，后端给不了」。
// 区别在**取值去向**——`pick` 的结果是本字段的值（表单模型的一部分），
// `pack` 的结果是**动作载荷**：本渲染器只把 `File` 原样上抛，载荷怎么编码
// 是机制层的事（见 `useAdr.runPackAction`），渲染器不认识任何具体动作。
const packInput = ref<HTMLInputElement | null>(null)
/** 待文件动作及其声明载荷；原生选择器一次只服务一个动作。 */
const pendingPack = ref<{ id: string; payload?: Record<string, unknown> } | null>(null)

function openPack(action: DetailAction) {
  pendingPack.value = {
    id: action.id,
    payload: action.payload as Record<string, unknown> | undefined,
  }
  const el = packInput.value
  if (!el) return
  // 逐次设置而非绑在模板上：`accept` 要在 `click()` 之前就位，而模板更新是
  // 异步的（此时 DOM 还没 patch）。
  el.accept = action.pack ? `.${action.pack}` : ''
  // 清空才能让「同一个文件连选两次」也触发 change（值未变时不发事件）
  el.value = ''
  el.click()
}

function onPackChange(e: Event) {
  const file = (e.target as HTMLInputElement).files?.[0]
  const pending = pendingPack.value
  pendingPack.value = null
  if (file && pending) emit('action', pending.id, pending.payload, file)
}

// ==================== 结构化子对象（widget = form） ====================
//
// 子对象仍是**本表单模型的一个键**：子表单保存时把整份字段值回写到 `form[key]`，
// 随外层一次提交——不产生第二个写入入口。
const EMPTY_CAPABILITIES: Record<string, boolean> = { mutable: false, test_connection: false }

const subField = ref<DetailField | null>(null)
/** 打开子表单时**定格**的子对象快照：props 恒等 → 不触发子表单的重置门闩 */
const subValues = ref<Record<string, unknown>>({})

function openSubForm(f: DetailField) {
  if (fieldDisabled(f)) return
  const cur = form[f.key]
  subValues.value = cur && typeof cur === 'object' ? { ...(cur as Record<string, unknown>) } : {}
  subField.value = f
}

function closeSubForm() {
  subField.value = null
}

/**
 * 子表单的动作：只处理它自己的 `save` / `cancel`。
 *
 * 子表单与外层走同一个动作契约（`action`），没有第二条「save 事件」通道；
 * 它的保存结果仍是外层表单模型的一个键，随外层一次提交。
 */
function onSubAction(id: string, payload?: unknown) {
  if (id === 'cancel') {
    closeSubForm()
    return
  }
  if (id !== 'save' || !subField.value) return
  const fields =
    payload && typeof payload === 'object' && !Array.isArray(payload)
      ? (payload as { fields?: unknown }).fields
      : undefined
  if (!props.readonly && fields && typeof fields === 'object') {
    form[subField.value.key] = fields
  }
  subField.value = null
}

// ==================== 表格 widget（对象数组）的状态编排 ====================
//
// 纯函数规则住在 `schemas/adrForm`，本组件只做「读表单模型 → 改表单模型」的
// 状态编排。`v-model` 直接绑定行对象，单元格输入随外层一次提交。
function tableRowsOf(f: DetailField): Record<string, unknown>[] {
  return tableRows(form[f.key])
}

function fieldDescriptionId(f: DetailField): string {
  return `${fieldControlId(f)}-description`
}

function fieldErrorId(f: DetailField): string {
  return `${fieldControlId(f)}-error`
}

/** 控件同时读取字段说明与就地错误；只关联实际渲染出的节点。 */
function fieldDescribedBy(f: DetailField): string | undefined {
  const ids = [
    f.description ? fieldDescriptionId(f) : '',
    fieldErrorText(f) ? fieldErrorId(f) : '',
  ].filter(Boolean)
  return ids.length ? ids.join(' ') : undefined
}

function tableCellErrorId(f: DetailField, row: number, column: string): string {
  return `df-${uid}-${f.key}-${row}-${column}-error`
}

function tableCellDescribedBy(f: DetailField, row: number, column: string): string | undefined {
  const ids = [
    f.description ? fieldDescriptionId(f) : '',
    tableCellErrorText(f, row, column) ? tableCellErrorId(f, row, column) : '',
  ].filter(Boolean)
  return ids.length ? ids.join(' ') : undefined
}

function tableCellErrorText(f: DetailField, row: number, column: string): string {
  const key = `${f.key}.${row}.${column}`
  return props.fieldErrors?.find((error) => error.field === key)?.message ?? ''
}

// key 跟行对象走，排序时保留控件状态；不写入保存数据。
const tableRowKeys = new WeakMap<object, number>()
let nextTableRowKey = 0
function tableRowKey(row: object): number {
  let key = tableRowKeys.get(row)
  if (key === undefined) {
    key = nextTableRowKey++
    tableRowKeys.set(row, key)
  }
  return key
}

function addTableRow(f: DetailField) {
  const rows = tableRowsOf(f)
  rows.push(tableNewRow(f.columns))
  form[f.key] = rows
}

function moveTableRow(f: DetailField, from: number, to: number) {
  form[f.key] = tableMoveRow(tableRowsOf(f), from, to)
}

function duplicateTableRow(f: DetailField, i: number) {
  form[f.key] = tableDuplicateRow(tableRowsOf(f), i)
}

function removeTableRow(f: DetailField, i: number) {
  form[f.key] = tableRemoveRow(tableRowsOf(f), i)
}

// ==================== widget 查表（呈现与编解码的唯一来源） ====================
//
// 「哪种 widget 怎么呈现 / 怎么编解码 / 占不占整行 / 参不参与保存」一律查
// `registry/formWidgets`。本渲染器不再出现任何按 widget 名的分支——新增一种
// widget 只需在那张表加一行；未登记的回落到 `text`（页面永不空白）。

/** 字段的 widget 规格（模板与逻辑共用同一份查表结果） */
function specOf(f: DetailField) {
  return widgetSpecOf(f.widget)
}

/** 控件 id：让字段标签可以 `for` 到它（点击标签即聚焦控件） */
function fieldControlId(f: DetailField): string {
  return `df-${uid}-${f.key}`
}

/** 该字段是否有可被 label 关联的单一控件（形态判据在 registry/formWidgets） */
function isLabelable(f: DetailField): boolean {
  return widgetIsLabelable(f.widget)
}

/** 就地高亮的字段 key：只保存本地必填预检命中的项，补填后由字段 watcher 清除。 */
const requiredFieldKeys = ref(new Set<string>())
/** 必填汇总只列仍为空的项目，避免补填后错误文案残留。 */
const requiredError = computed(() => {
  const labels: string[] = []
  for (const sec of props.definition.sections) {
    if (!sectionVisible(sec)) continue
    for (const f of sec.fields) {
      if (requiredFieldKeys.value.has(f.key)) labels.push(f.label)
    }
  }
  return labels.length ? `请填写必填项：${labels.join('、')}` : ''
})

/** 必填空值：纯空白串与空串同义；0 / false 是有效值。 */
function requiredValueMissing(v: unknown): boolean {
  return v == null || (typeof v === 'string' && v.trim() === '') || (Array.isArray(v) && v.length === 0)
}

function clearResolvedRequiredErrors(): void {
  for (const sec of props.definition.sections) {
    if (!sectionVisible(sec)) continue
    for (const f of sec.fields) {
      if (
        requiredFieldKeys.value.has(f.key) &&
        (!fieldVisible(f) || fieldDisabled(f) || !requiredValueMissing(form[f.key]))
      ) {
        requiredFieldKeys.value.delete(f.key)
      }
    }
  }
}
/** 后端字段级错误：key → 文案（把机器 key 映射回字段 label 展示） */
const backendFieldError = computed<Record<string, string>>(() => {
  const map: Record<string, string> = {}
  for (const e of props.fieldErrors ?? []) {
    if (!e.field) continue
    map[e.field] = e.message
    const root = e.field.split('.')[0]
    if (root && root !== e.field) {
      map[root] = map[root] ? `${map[root]}；${e.message}` : e.message
    }
  }
  return map
})
/** json 字段的编辑态语法错误（空串 = 合法的无值） */
function jsonFieldError(f: DetailField): string {
  if (f.widget !== 'json') return ''
  const r = parseJsonText(form[f.key])
  return r.ok ? '' : `JSON 格式错误：${r.error ?? ''}`
}

/** 字段是否处于错误态（本地缺填 / JSON 语法 / 后端校验失败） */
function fieldHasError(f: DetailField): boolean {
  return (
    requiredFieldKeys.value.has(f.key) ||
    Boolean(jsonFieldError(f)) ||
    Boolean(backendFieldError.value[f.key])
  )
}
/** 字段就地错误文案：优先后端，其次本地「必填」/ JSON 语法 */
function fieldErrorText(f: DetailField): string {
  return (
    backendFieldError.value[f.key] ||
    (requiredFieldKeys.value.has(f.key) ? '此项为必填' : '') ||
    jsonFieldError(f)
  )
}

/**
 * 保存前的必填预检：只查**当前可见且可编辑**的必填字段。
 *
 * 后端 `validate_manifest` 仍是最终权威（格式、跨字段约束等都在那里）；
 * 这里只把「空着没填」这一种最常见的错误提前一步，并聚焦到第一个出错控件。
 */
function missingRequiredFields(): DetailField[] {
  const missing: DetailField[] = []
  for (const sec of props.definition.sections) {
    if (!sectionVisible(sec)) continue
    for (const f of sec.fields) {
      if (!f.required || !fieldVisible(f) || fieldDisabled(f)) continue
      if (specOf(f).tag === 'static') continue
      if (requiredValueMissing(form[f.key])) missing.push(f)
    }
  }
  return missing
}

// ==================== 标题 / 徽标 / 动作 ====================
function firstNonEmpty(keys: string[] | undefined): string {
  for (const k of keys ?? []) {
    const v = valueOf(k)
    if (typeof v === 'string' && v.trim()) return v.trim()
    if (typeof v === 'number') return String(v)
  }
  return ''
}

const displayTitle = computed(
  () =>
    firstNonEmpty(props.definition.title_from) ||
    props.definition.title_fallback ||
    props.node?.title ||
    props.node?.name ||
    '详情'
)

const subtitleParts = computed(() =>
  (props.definition.subtitle_from ?? [])
    .map((k) => {
      const v = firstNonEmpty([k])
      if (!v) return ''
      // select 字段的原始值映射为选项标签（provider → OpenAI 等）
      const opt = selectFieldOptions.value[k]?.find((o) => o.value === v)
      return opt ? opt.label : v
    })
    .filter((s) => s.length > 0)
)

/** select 字段的静态/动态选项查找表（副标题标签映射用） */
const selectFieldOptions = computed<Record<string, Array<{ value: string; label: string }>>>(
  (): Record<string, Array<{ value: string; label: string }>> => {
    const map: Record<string, Array<{ value: string; label: string }>> = {}
    for (const sec of props.definition.sections) {
      for (const f of sec.fields) {
        if (specOf(f).tag === 'select' && !f.options_from_preset) map[f.key] = fieldOptions(f)
      }
    }
    return map
  }
)

const visibleBadges = computed<DetailBadge[]>(() =>
  (props.definition.badges ?? []).filter((b) => evalCond(b.when))
)

// 唯一实现来自 `schemas/adrForm`（自定义渲染器用同一个函数、换一份作用域）
const visibleActions = computed<DetailAction[]>(() =>
  projectDetailActions(props.definition.actions, valueOf).actions
)

/**
 * 定义动作的忙态。
 *
 * 同一时刻只可能有一个动作在执行：`save` 的忙态来自 `saving`（写回），其余动作
 * （测试 / 删除 / provider 动作）共用页面的动作忙态（`testing`）。
 */
function actionBusy(a: DetailAction): boolean {
  if (a.id === 'save') {
    return props.saving || props.busyActionId === 'save' || (!props.busyActionId && props.testing)
  }
  if (props.busyActionId) return props.busyActionId === a.id
  return props.testing
}

function actionDisabled(a: DetailAction): boolean {
  if (actionBusy(a)) return true
  if (a.id === 'save' && props.readonly) return true
  // `disabled_when` = **条件成立才禁用**（缺省 ⇒ 不禁用）。
  // `evalCond` 对空条件返回 true（那是为 `when` 显隐服务的：无 when ⇒ 显示），
  // 所以这里必须显式判空，不能写成 `!evalCond(...)`——那样既会把「无条件」
  // 解释成「不禁用」，又把「条件成立」解释成「不禁用」，与字段语义正好相反。
  return a.disabled_when ? evalCond(a.disabled_when) : false
}

/** 定义动作的进行中 / 禁用标记（按索引对齐）。
 *  机制动作的忙态由 `DetailShell` 按 id 判定，不在此列。 */
const busyFlags = computed(() => visibleActions.value.map((a) => actionBusy(a)))
const disabledFlags = computed(() => visibleActions.value.map((a) => actionDisabled(a)))

function runAction(a: DetailAction) {
  switch (a.id) {
    case 'save': {
      // info / 资源只读：没有 save 语义
      if (isInfo.value || props.readonly) return
      const missing = missingRequiredFields()
      if (missing.length) {
        // 一次列全所有缺失项，别让用户逐个点保存才发现下一个
        missing.forEach((f) => requiredFieldKeys.value.add(f.key))
        void nextTick(() => {
          const el = document.getElementById(fieldControlId(missing[0]))
          el?.scrollIntoView({ block: 'center' })
          el?.focus()
        })
        return
      }
      requiredFieldKeys.value.clear()
      // json 字段语法预检：解析失败时聚焦到该字段，避免把非法文本提交给后端
      for (const sec of props.definition.sections) {
        if (!sectionVisible(sec)) continue
        for (const f of sec.fields) {
          const err = jsonFieldError(f)
          if (!err || !fieldVisible(f)) continue
          void nextTick(() => {
            const el = document.getElementById(fieldControlId(f))
            el?.scrollIntoView({ block: 'center' })
            el?.focus()
          })
          return
        }
      }
      const extra =
        a.payload && typeof a.payload === 'object' && !Array.isArray(a.payload)
          ? (a.payload as Record<string, unknown>)
          : undefined
      // 字段值是表单模型（只在前端），故本渲染器只负责**序列化**；写回由页面层
      // 统一完成（`fields` 之外若还有定义载荷，如 `skip_validation`，一并带上）。
      emit('action', 'save', { ...(extra ?? {}), fields: buildSave(saveCtx()) })
      return
    }
    case 'cancel':
      emit('cancel')
      return
    case VDFS_ACTION_TEST:
      // 连接测试的 wire 动作就是契约键（`vdfs.test`）：上抛当前草稿，
      // 由页面层按动作标识转发；不能只传静态声明载荷（草稿会丢失）。
      emit('action', VDFS_ACTION_TEST, buildSave(saveCtx()))
      return
    case 'set-default':
    case 'open-container':
      emit('action', a.id, a.payload as Record<string, unknown> | undefined)
      return
    default:
      // 其余动作用户自定义：声明了 `pack` 的先取本地文件——载荷形状归机制层，
      // 本渲染器只交 File。
      if (a.pack) openPack(a)
      else emit('action', a.id, a.payload as Record<string, unknown> | undefined)
  }
}

// ==================== 保存（upload 绑定）：载荷派生住在 `detailForm/save` ====================
// 序列化 / id 派生 / name 回落链是纯函数（见 `./detailForm/save`）；本组件只把当前
// props/form 装成它的 `SaveContext`。`valueOf`（含 `is_existing` / `cap.*` 机制键）
// 留在组件里，因为它依赖表单模型。
function saveCtx(): SaveContext {
  return {
    definition: props.definition,
    form,
    isVisible: fieldVisible,
    isSectionVisible: sectionVisible,
    isUpload: isUpload.value,
    node: props.node,
    existingIds: props.existingIds,
    idFrom: firstNonEmpty(props.definition.id_from),
    nameFrom: firstNonEmpty(props.definition.name_from),
  }
}

// ==================== 生命周期 ====================
onMounted(() => {
  for (let i = 0; i < props.definition.sections.length; i++) {
    collapsed[i] = Boolean(props.definition.sections[i]?.collapsed)
  }
})

function toggleSection(i: number) {
  collapsed[i] = !collapsed[i]
}

// ==================== 预设联动 ====================
// 规则本身在 `schemas/adrForm`（纯函数，可直接单测）——此处只做状态编排：
// 「读表单值 → 算补丁 → 写回」。
const presetSpec = computed(() => props.definition.presets ?? null)
const currentPreset = computed(() => {
  const spec = presetSpec.value
  return spec ? detailPresetOf(spec, form[spec.field]) : null
})

/** 字段候选：静态 options，或 `options_from_preset` 时当前预设注入的候选 */
function fieldOptions(f: DetailField) {
  return detailPresetFieldOptions(f, currentPreset.value)
}

/** datalist 建议：静态 + 预设动态候选 */
function fieldSuggestions(f: DetailField): string[] {
  return detailPresetFieldSuggestions(f, currentPreset.value)
}

/** 应用预设联动算出的字段补丁（fill 策略见 schemas/adrForm.detailPresetPatch） */
function applyPreset(applySet: boolean) {
  const patch = detailPresetPatch(presetSpec.value, currentPreset.value, (k) => form[k], applySet)
  Object.assign(form, patch)
}

function onPresetFieldChange(f: DetailField) {
  if (presetSpec.value && f.key === presetSpec.value.field) {
    applyPreset(true)
  }
}

// ==================== 未保存改动追踪 ====================
// 编辑现场是 form，基线是上次预填（或保存成功）时的快照。切换节点前页面据此拦截。
let baseline = ''
let lastDirty = false
function snapshotBaseline() {
  baseline = JSON.stringify(form)
  if (lastDirty) {
    lastDirty = false
    emit('dirty-change', false)
  }
}
watch(
  form,
  () => {
    clearResolvedRequiredErrors()
    const dirty = JSON.stringify(form) !== baseline
    if (dirty !== lastDirty) {
      lastDirty = dirty
      emit('dirty-change', dirty)
    }
  },
  { deep: true }
)

/** 由页面在保存成功后调用：把当前值树立为新基线，dirty 归零 */
function markSaved() {
  snapshotBaseline()
}
defineExpose({ markSaved })

// ==================== 预填（watch values：编辑态 / 新建态重置） ====================
function initForm() {
  requiredFieldKeys.value.clear()
  for (const sec of props.definition.sections) {
    for (const f of sec.fields) {
      form[f.key] = widgetInitialOf(f)
    }
  }
}

// 表单重置的身份门闩：记录上次绑定节点的 `${kind}:${name}` 与「表单模型对象
// 是否到位」。事件驱动的后台清单刷新会以新对象替换 node——身份未变时跳过重置，
// 保住编辑现场；仅身份变化（切换节点 / 新建↔编辑）或数据首次到位才走完整重置+预填。
// 「到位位」（`0`/`1`）必须纳入身份键：`values` 通常是**异步**到位的（VDFS 的
// `vdfs.read` 在挂载后才返回），挂载瞬间为 null。若身份键恒为常量，则
// 「挂载（null）→ 数据到达（对象）」的翻转会被门闩判成同一身份而 early-return，
// 导致预填永不执行（表现为：标题回落 fallback、字段全空）。
let lastItemKey: string | null | undefined
watch(
  () => props.values,
  () => {
    const n = props.node
    const ready = props.values ? 1 : 0
    const itemKey = n ? `${n.kind}:${n.name}:${ready}` : `new:${ready}`
    if (itemKey === lastItemKey) return // 同一节点的后台刷新 → 保留输入现场
    lastItemKey = itemKey
    initForm()
    // 预填来源：`values`（vdfs.read 的解析结果 / 选项节点 data）；
    // info 绑定的 static 字段在 values 缺省时取节点顶层的扩展字段
    const cfg =
      props.values ??
      (isInfo.value ? ((n as unknown as Record<string, unknown> | null) ?? null) : null)
    if (cfg && typeof cfg === 'object') {
      for (const sec of props.definition.sections) {
        for (const f of sec.fields) {
          if (cfg[f.key] !== undefined && cfg[f.key] !== null) form[f.key] = widgetToEdit(f.widget, cfg[f.key])
        }
      }
    }
    // 编辑态：仅刷新动态候选（不覆盖已填值）；新建态：按 fill 策略填充
    applyPreset(!isExisting.value)
    for (const k of Object.keys(reveal)) reveal[k] = false
    // 预填完成后拍一份基线：dirty 只认「偏离这次预填」，同一节点后台刷新不误报
    snapshotBaseline()
  },
  { immediate: true }
)
</script>

<style scoped>
/* 标题栏只占一行；完整副标题通过 title 属性提供。 */
.title-line {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  min-width: 0;
  overflow: hidden;
}

.title-text {
  font-size: var(--font-size-md);
  font-weight: var(--font-weight-semibold);
  color: var(--text-primary);
  margin: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.badge {
  font-size: 0.65rem;
  padding: 0.1rem 0.45rem;
  border-radius: var(--radius-full);
  font-weight: var(--font-weight-medium);
  white-space: nowrap;
}
.badge.default { background: var(--success-bg); color: var(--success-fg); }
.badge.disabled { background: var(--surface-sunken); color: var(--text-muted); }
.badge.accent { background: var(--accent-subtle-bg); color: var(--accent); }

/* ============ 表单主体 ============ */
.form-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 1rem 1.5rem;
  display: flex;
  flex-direction: column;
  gap: 0.25rem;
}

.setting-group {
  display: flex;
  flex-direction: column;
  gap: 0.25rem;
}

.setting-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 1.5rem;
  padding: 0.65rem 0;
  border-bottom: 1px solid var(--border-subtle);
}

.setting-item:last-child { border-bottom: none; }

.setting-item.column {
  flex-direction: column;
  align-items: stretch;
  gap: 0.5rem;
}

.setting-info { flex: 1; min-width: 0; }

.setting-info label {
  display: block;
  font-size: var(--font-size-base);
  font-weight: var(--font-weight-medium);
  color: var(--text-primary);
  margin: 0;
}

.setting-desc {
  font-size: 0.72rem;
  color: var(--text-muted);
  margin: 0.15rem 0 0;
}

.required { color: var(--danger-fg); }

.form-required-error {
  margin: 0 0 var(--space-2);
  padding: var(--space-1) var(--space-2);
  border-radius: var(--radius-md);
  background: var(--danger-bg);
  color: var(--danger-fg);
  font-size: var(--font-size-sm);
}
.field-error {
  margin: 0.15rem 0 0;
  font-size: 0.72rem;
  color: var(--danger-fg);
}
.setting-item.field-invalid input,
.setting-item.field-invalid select,
.setting-item.field-invalid textarea,
.table-grid input.input-invalid,
.table-grid select.input-invalid {
  border-color: var(--danger-fg);
}

/* static 只读展示（info 绑定概览字段） */
.static-value {
  font-size: var(--font-size-base);
  color: var(--text-primary);
  font-family: var(--font-mono);
  word-break: break-all;
  text-align: right;
  max-width: 60%;
  user-select: text;
}
.setting-item.column .static-value {
  text-align: left;
  max-width: 100%;
}

/* 分区折叠开关 */
.advanced-toggle {
  display: inline-flex;
  align-items: center;
  min-height: 2rem;
  gap: 0.4rem;
  margin: 0.6rem 0 0.15rem;
  align-self: flex-start;
  border: none;
  background: none;
  color: var(--text-secondary);
  cursor: pointer;
  font-size: var(--font-size-base);
  padding: 0.25rem 0.5rem;
  border-radius: var(--radius-md);
}
.advanced-toggle:hover {
  color: var(--accent);
  background: var(--surface-hover);
}
.chevron {
  display: inline-block;
  transition: transform var(--motion-fast) var(--motion-ease);
  font-size: 0.75rem;
}
.chevron.open { transform: rotate(90deg); }
.advanced-group { padding-left: 0.15rem; }

/* 表单控件 */
.setting-item input,
.setting-item select,
.setting-item textarea,
.input-row input,
.input-wrap input {
  min-height: 2rem;
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  padding: 0.4rem 0.55rem;
  font-size: var(--font-size-base);
  background: var(--surface-sunken);
  color: var(--text-primary);
  font-family: inherit;
  width: 17.5rem;
  max-width: 100%;
  box-sizing: border-box;
  transition: border-color var(--motion-fast) var(--motion-ease),
    box-shadow var(--motion-fast) var(--motion-ease);
}

.setting-item.column input,
.setting-item.column select,
.setting-item.column textarea {
  width: 100%;
}

.setting-item input:focus,
.setting-item select:focus,
.setting-item textarea:focus,
.input-row input:focus,
.input-wrap input:focus {
  outline: none;
  border-color: var(--accent);
  box-shadow: 0 0 0 2px var(--accent-subtle-bg);
}

.setting-item input:disabled,
.setting-item select:disabled,
.setting-item textarea:disabled {
  background: var(--surface-sunken);
  color: var(--text-muted);
  cursor: not-allowed;
}

.setting-item textarea {
  resize: vertical;
  min-height: 3.75rem;
}

.input-wrap { display: flex; }
.input-row {
  display: flex;
  gap: 0.35rem;
  align-items: center;
}
.input-row input { flex: 1; min-width: 0; }

/* 表格 widget（对象数组）：按列渲染、可编排行 */
.table-widget {
  width: 100%;
  display: flex;
  flex-direction: column;
  gap: 0.4rem;
}
.table-scroll {
  max-width: 100%;
  overflow-x: auto;
  border-radius: var(--radius-md);
}
.table-grid {
  width: 100%;
  min-width: max-content;
  border-collapse: collapse;
  font-size: var(--font-size-sm);
}
.table-grid th,
.table-grid td {
  border: 1px solid var(--border-subtle);
  padding: 0.3rem 0.45rem;
  text-align: left;
  vertical-align: middle;
}
.table-grid th {
  color: var(--text-secondary);
  font-weight: var(--font-weight-medium);
  background: var(--surface-sunken);
  white-space: nowrap;
}
.table-grid input,
.table-grid select {
  width: 100%;
  min-width: 5rem;
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  padding: 0.3rem 0.4rem;
  font-size: var(--font-size-sm);
  background: var(--surface-panel);
  color: var(--text-primary);
  box-sizing: border-box;
}
.table-ops-head,
.table-ops {
  width: 8.25rem;
  text-align: center;
}
.table-row-actions {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 0.15rem;
}
.table-empty {
  margin: 0;
  font-size: var(--font-size-xs);
  color: var(--text-muted);
}
.table-add {
  align-self: flex-start;
  border: 1px dashed var(--border-strong);
  background: transparent;
  color: var(--text-secondary);
  border-radius: var(--radius-md);
  padding: 0.3rem 0.7rem;
  font-size: var(--font-size-sm);
  cursor: pointer;
}
.table-add:hover {
  color: var(--accent);
  border-color: var(--accent);
}

/* 结构化子对象（widget = form）：一行摘要 + 打开入口 */
.sub-summary {
  flex: 1;
  min-width: 0;
  font-size: var(--font-size-base);
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  text-align: right;
}

/* 子表单弹窗外框：底色 / 圆角 / 阴影 / 层级由 BaseModal 提供，这里只写尺寸 */
:global(.modal-panel.sub-form-dialog) {
  width: 100%;
  max-width: 32rem;
  height: min(34rem, 84vh);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

/* 不可见的原生文件选择器（动作载荷要文件时由 openPack 唤起）。
   不用 `display: none`：部分浏览器对它调 `click()` 不生效。 */
.pack-input {
  position: fixed;
  left: -9999px;
  width: 1px;
  height: 1px;
  opacity: 0;
  pointer-events: none;
}

/* .icon-btn 不再持副本：共享定义见 src/styles/controls.css（flex-shrink 已并入那一份） */

/* Toggle */
.toggle {
  position: relative;
  display: inline-block;
  width: 2.25rem;
  height: 1.25rem;
  cursor: pointer;
  flex-shrink: 0;
}
.toggle input { opacity: 0; width: 0; height: 0; }
.toggle-slider {
  position: absolute;
  inset: 0;
  background: var(--border-strong);
  border-radius: var(--radius-full);
  transition: background var(--motion-base) var(--motion-ease);
}
.toggle-slider::before {
  content: '';
  position: absolute;
  width: 1rem;
  height: 1rem;
  left: var(--space-05);
  top: var(--space-05);
  background: var(--surface-panel);
  border-radius: 50%;
  transition: transform var(--motion-base) var(--motion-ease);
}
.toggle input:checked + .toggle-slider { background: var(--accent); }
.toggle input:checked + .toggle-slider::before { transform: translateX(1rem); }
/* 原生 checkbox 被隐藏（opacity: 0），焦点环必须画在可见的滑轨上——
   否则键盘 Tab 到这里完全看不出焦点在哪。 */
.toggle input:focus-visible + .toggle-slider {
  outline: 2px solid var(--accent);
  outline-offset: 2px;
}

@media (max-width: 45rem) {
  .setting-item { flex-direction: column; align-items: stretch; gap: 0.4rem; }
  .setting-item input,
  .setting-item select,
  .setting-item textarea,
  .input-row input,
  .input-wrap input { width: 100%; }
}
</style>
