/**
 * 表单 widget 表 —— 「widget 名 → 呈现形态 + 编解码行为」的**唯一来源**
 *
 * ## 分层（与 `registry/messageTypes.ts` 同一套）
 *
 * - `schemas/vdfs-form.ts`  数据契约：字段定义 + 结构化取值的编解码纯函数
 * - 本文件                  **纯 UI 映射**：widget 名 → 呈现组 / 初始值 / 编解码 /
 *                           整行与否 / 是否只读，零组件导入
 * - `components/vdfs/DetailForm.vue`  消费方：只做「查表 → 按 `tag` 渲染五个呈现组」
 *
 * ## 为什么是「表 + 呈现组」而不是每个 widget 一个组件
 *
 * 10 个 widget 里，真正不同的只是**行为**（怎么把存储值变成编辑值、怎么序列化
 * 回去、占不占整行），而**呈现**只有五种形态（只读展示 / 开关 / 下拉 / 多行框 /
 * 单行输入框）——`textarea`/`list`/`map` 共用多行框，`text`/`password`/`number`/
 * `datalist` 共用单行输入框。因此本表同时给出这两样东西：
 *
 * - `tag`     → 模板按它分派五个呈现组（不再是按 widget 名的 14 分支 v-if 链）；
 * - 其余字段 → 该 widget 独有的行为。
 *
 * 于是「新增一种 widget」= 在此加一行；**无需改动渲染器**。未登记的 widget 名
 * 回落到 `text`（与消息域 / VDFS 域「未登记 → 兜底」同一条约定：页面永不空白）。
 *
 * ## 此前这份知识散在 DetailForm 的 8 处
 *
 * 初始值（`initForm`）、整行判定（`isFullWidth`）、占位提示
 * （`structuredPlaceholder`）、预填转换（`toEditValue`）、保存序列化
 * （`buildValues`）、只读过滤（`f.widget === 'static'`）各写一遍，且模板里还有
 * 一条按 widget 名的 v-if 链。收敛到本表后，那条链只剩五个呈现组。
 */

import type { DetailField } from '@/schemas/vdfs'
import { editJsonText, editTextOf, parseJsonText, parseListValue, parseMapValue, tableRows } from '@/schemas/vdfs-form'

/** widget 名（由后端 `DetailDefinition` 下发；前端不发明新取值） */
export type FormWidget =
  | 'text'
  | 'password'
  | 'number'
  | 'datalist'
  | 'textarea'
  | 'list'
  | 'map'
  | 'select'
  | 'multi_select'
  | 'toggle'
  | 'static'
  | 'path'
  | 'form'
  | 'json'
  | 'table'

/**
 * 呈现组 —— 模板真正分派的东西。
 *
 * - `static`   只读展示（值→标签映射），不入表单模型
 * - `toggle`   复选框
 * - `select`   下拉
 * - `textarea` 多行文本（textarea / list / map 共用）
 * - `input`    单行输入（text / password / number / datalist / path 共用）
 * - `form`     结构化子对象：值是一个对象，形状由字段 `form` 子定义描述
 *              （渲染为「摘要 + 打开子表单」，见 `DetailForm`）
 * - `table`    对象数组：值由字段 `columns` 描述列，渲染为可增删行的表格
 */
export type FormWidgetTag = 'static' | 'toggle' | 'select' | 'multi_select' | 'textarea' | 'input' | 'form' | 'table'

export interface FormWidgetSpec {
  tag: FormWidgetTag
  /** 编辑态初始值（字段未声明 `default` 时用） */
  initial: unknown
  /** 存储态 → 编辑态 */
  toEdit(v: unknown): unknown
  /** 编辑态 → 存储态（保存序列化） */
  fromEdit(v: unknown): unknown
  /** 天然占整行（显式 `full_width` 之外的原因） */
  fullWidth: boolean
  /** 只读展示：不参与保存 */
  readonly: boolean
  /** 未显式给 `placeholder` 时的格式提示 */
  placeholder?: string
  /** `input` 组的 `type`（明文切换时由渲染器改写成 `text`） */
  inputType?: string
  /** 密码：带显隐切换按钮 */
  revealable?: boolean
  /** 附带 `<datalist>` 建议 */
  datalist?: boolean
  /**
   * 编辑态空值 = 「没填」，保存时**省略该键**。
   *
   * 只给 `number` 用：空串不是合法的数字，提交上去会让后端的 `Option<u32>` /
   * `f64` 反序列化失败（用户看到的是一句「missing field / invalid type」）。
   * 省略键后，后端自己的 `#[serde(default)]` 才能表达「不限制 / 取默认」。
   * `json`：空串 = 没有值（省略键，让后端 `serde(default)` 决定「不限制」），
   * 与 number 同理——`JSON.parse('')` 不是合法值。
   * 其余文本类不标它：空串是用户明确清空该字段，与「没填」是两件事。
   */
  omitWhenEmpty?: boolean
}

/** 透传：编辑态与存储态同形（多数 widget 如此） */
const identity = (v: unknown): unknown => v ?? ''

/** widget 名 → 行为（**唯一的硬编码表**，纯 UI 约定） */
const WIDGET_SPECS: Record<FormWidget, FormWidgetSpec> = {
  text: { tag: 'input', initial: '', toEdit: identity, fromEdit: identity, fullWidth: false, readonly: false, inputType: 'text' },
  password: {
    tag: 'input', initial: '', toEdit: identity, fromEdit: identity,
    fullWidth: false, readonly: false, inputType: 'password', revealable: true,
  },
  number: { tag: 'input', initial: '', toEdit: identity, fromEdit: identity, fullWidth: false, readonly: false, inputType: 'number', omitWhenEmpty: true },
  datalist: {
    tag: 'input', initial: '', toEdit: identity, fromEdit: identity,
    fullWidth: false, readonly: false, inputType: 'text', datalist: true,
  },
  textarea: { tag: 'textarea', initial: '', toEdit: identity, fromEdit: identity, fullWidth: true, readonly: false },
  // 结构化 widget：编辑态是多行文本，存储态是数组 / 对象（两侧约定见 schemas/vdfs-form）
  list: {
    tag: 'textarea', initial: '',
    toEdit: (v) => editTextOf('list', v), fromEdit: parseListValue,
    fullWidth: true, readonly: false, placeholder: '每行一项',
  },
  map: {
    tag: 'textarea', initial: '',
    toEdit: (v) => editTextOf('map', v), fromEdit: parseMapValue,
    fullWidth: true, readonly: false, placeholder: '每行一项：KEY=VALUE',
  },
  select: { tag: 'select', initial: '', toEdit: identity, fromEdit: identity, fullWidth: false, readonly: false },
  // 多选下拉：编辑态与存储态都是字符串数组，候选项来自后端 options。
  multi_select: { tag: 'multi_select', initial: [], toEdit: identity, fromEdit: identity, fullWidth: true, readonly: false },
  toggle: { tag: 'toggle', initial: false, toEdit: identity, fromEdit: identity, fullWidth: false, readonly: false },
  static: { tag: 'static', initial: '', toEdit: identity, fromEdit: identity, fullWidth: false, readonly: true },
  // 路径：单行文本 + 原生选择入口（入口由字段 `pick` 声明，见 schemas/vdfs-form）
  path: { tag: 'input', initial: '', toEdit: identity, fromEdit: identity, fullWidth: false, readonly: false, inputType: 'text' },
  // 结构化子对象：编辑态与存储态都是对象，由字段 `form` 子定义描述形状
  form: { tag: 'form', initial: {}, toEdit: identity, fromEdit: identity, fullWidth: true, readonly: false },
  // 任意 JSON 结构：编辑态格式化文本、存储态 JSON 值。非法文本保存时由渲染器就地拦截。
  json: {
    tag: 'textarea', initial: '',
    toEdit: editJsonText,
    fromEdit: (v) => parseJsonText(v).value,
    fullWidth: true, readonly: false, omitWhenEmpty: true,
    placeholder: 'JSON 对象或数组；留空 = 不限制',
  },
  // 表格：对象数组。编辑态与存储态都是行对象数组，列由字段 columns 声明，
  // 渲染器据此画可增删行表格。初始值空表，天然占整行。
  table: {
    tag: 'table', initial: [], toEdit: tableRows, fromEdit: tableRows,
    fullWidth: true, readonly: false,
  },
}

/** 未登记 widget 名的回落（与消息域 / VDFS 域同一条兜底约定） */
const FALLBACK: FormWidgetSpec = WIDGET_SPECS.text!

/**
 * 查表；未登记回落 `text`（页面永不空白）。
 *
 * 表类型是 `Record<FormWidget, …>`（**不是** `Record<string, …>`）：那样
 * 「新增一种 widget」必须在此加一行，否则类型检查直接报缺键——词表从
 * 「一句注释里的联合类型」变成**被编译器守着**的东西。这与消息域 / VDFS 域
 * 「未登记 → 兜底」同一条约定并不冲突：入参仍是后端下发的**字符串**，
 * 收窄只是为了让索引合法，未登记的键运行期取不到值 ⇒ 落到 `FALLBACK`。
 */
export function widgetSpecOf(widget: string | undefined): FormWidgetSpec {
  return (widget && WIDGET_SPECS[widget as FormWidget]) || FALLBACK
}

/** 编辑态初始值（字段 `default` 优先，否则取 widget 的） */
export function widgetInitialOf(f: DetailField): unknown {
  return f.default ?? widgetSpecOf(f.widget).initial
}

/** 存储态 → 编辑态（预填入口） */
export function widgetToEdit(widget: string | undefined, v: unknown): unknown {
  return widgetSpecOf(widget).toEdit(v)
}

/** 编辑态 → 存储态（保存序列化入口） */
export function widgetFromEdit(widget: string | undefined, v: unknown): unknown {
  return widgetSpecOf(widget).fromEdit(v)
}

/** 该 widget 是否只读展示（只读字段不参与保存） */
export function widgetIsReadonly(widget: string | undefined): boolean {
  return widgetSpecOf(widget).readonly
}

/** static（只读展示）/ form（嵌套）/ toggle（自带 label）/ table（自描述列头）这几种呈现组不挂 `<label for>`。 */
const NON_LABELABLE_TAGS: ReadonlySet<FormWidgetTag> = new Set(['static', 'form', 'toggle', 'table'])

/**
 * 该 widget 的呈现组是否有单一可控控件可被 `<label for>` 关联。
 * 形态判据归本 registry，调用方只问本谓词、不自己认 tag。
 */
export function widgetIsLabelable(widget: string | undefined): boolean {
  return !NON_LABELABLE_TAGS.has(widgetSpecOf(widget).tag)
}

/** 编辑态空值是否应省略该键（见 `omitWhenEmpty`） */
export function widgetOmitsWhenEmpty(widget: string | undefined): boolean {
  return Boolean(widgetSpecOf(widget).omitWhenEmpty)
}

/** 整行布局：字段显式声明，或该 widget 天然占整行 */
export function widgetIsFullWidth(f: DetailField): boolean {
  return Boolean(f.full_width) || widgetSpecOf(f.widget).fullWidth
}

/** 占位提示：字段显式声明优先，否则取 widget 的格式提示 */
export function widgetPlaceholderOf(f: DetailField): string {
  return f.placeholder ?? widgetSpecOf(f.widget).placeholder ?? ''
}
