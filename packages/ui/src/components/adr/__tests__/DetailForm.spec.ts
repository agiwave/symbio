/**
 * DetailForm — 定义驱动通用详情渲染器单测（happy-dom）
 *
 * 覆盖机制升级新增的渲染语义：
 * - list / map 结构化控件的编辑态↔保存态序列化约定
 * - visible_when 字段条件显隐（隐藏字段不参与保存）
 * - 分区级 visible_when 条件显隐（隐藏分区的必填预检与保存载荷同样跳过）
 * - info 绑定只读概览（static 取值来自节点顶层的扩展字段、options 值→标签）
 * - open-container 机制导航动作
 * - 表单取值 = 显式 `values` 入参（VDFS 的 read 内容），节点自身不携带正文
 * - 动作条件回退到正文模型投影键（插件管理的装配动作显隐）
 */
// @vitest-environment happy-dom
import { describe, expect, it, vi } from 'vitest'
import { mount } from '@vue/test-utils'

const P = vi.hoisted(() => ({
  pickPath: vi.fn(async (
    _kind?: string,
    _options?: { initialPath?: string; onBrowserPick?: (request: { kind: string; initialPath?: string }) => void },
  ) => null as string | null),
}))
vi.mock('@/services/nativePick', () => ({ pickPath: P.pickPath }))
vi.mock('@/services/hostDirectories', () => ({
  getHostRuntime: vi.fn(async () => ({
    homedir: '/srv/home/me', bootstrap_path: '/srv/bootstrap', deployment: 'server',
    capabilities: { directory_browser: true },
  })),
  listHostDirectories: vi.fn(async () => ({ path: '/srv/home/me', parent: '/srv', roots: [], entries: [] })),
}))

import DetailForm from '../DetailForm.vue'
import DirectoryPicker from '@/components/common/DirectoryPicker.vue'
import type { DetailDefinition, AdrNode } from '@/schemas/adr'

function def(partial: Partial<DetailDefinition>): DetailDefinition {
  return {
    binding: 'upload',
    sections: [],
    ...partial,
  }
}

/** 动作区统一走 `action(id, payload)`：取最近一次 save 的完整载荷 */
function savePayload(w: ReturnType<typeof mount>): Record<string, unknown> {
  const evs = (w.emitted('action') ?? []).filter(([id]) => id === 'save')
  const ev = evs[evs.length - 1]
  return (ev?.[1] ?? {}) as Record<string, unknown>
}

/** 表单字段值（载荷里的 `fields`） */
function savedFields(w: ReturnType<typeof mount>): Record<string, unknown> {
  return (savePayload(w).fields ?? {}) as Record<string, unknown>
}

/** 某个动作是否被上抛 */
function emittedAction(w: ReturnType<typeof mount>, id: string): Array<unknown[]> {
  return (w.emitted('action') ?? []).filter(([action]) => action === id)
}

/** 一个可编辑的资源节点（`name` 即父目录内的路径段 = 保存时的 id） */
function node(partial: Partial<AdrNode> & { name: string }): AdrNode {
  return {
    path: `@vfs/${partial.name}`,
    title: partial.name,
    kind: 'mcp',
    status: 'active',
    access: 'rw',
    ...partial,
  }
}

describe('DetailForm upload 绑定：list / map 序列化', () => {
  it('预填把数组/对象转为编辑文本，保存时序列化回结构', async () => {
    const definition = def({
      sections: [
        {
          fields: [
            { key: 'args', label: '参数', widget: 'list' },
            { key: 'env', label: '环境变量', widget: 'map' },
          ],
        },
      ],
      actions: [{ id: 'save', label: '保存', style: 'primary' }],
    })

    const w = mount(DetailForm, {
      props: {
        definition,
        node: node({ name: 'srv' }),
        // 取值来自 vdfs.read 的 JSON 解析结果（显式入参，不在节点上）
        values: { args: ['a', 'b'], env: { A: '1' } },
        capabilities: { mutable: true },
      },
    })

    const textareas = w.findAll('textarea')
    expect(textareas).toHaveLength(2)
    expect((textareas[0].element as HTMLTextAreaElement).value).toBe('a\nb')
    expect((textareas[1].element as HTMLTextAreaElement).value).toBe('A=1')

    await textareas[0].setValue('x\n y \n\nz')
    await textareas[1].setValue('K=V\nE=')
    await w.find('button[title="保存"]').trigger('click')

    const payload = savedFields(w)
    // upload 绑定额外带上 id（= 节点名），其余就是序列化后的字段值
    expect(payload.id).toBe('srv')
    expect(payload.args).toEqual(['x', 'y', 'z'])
    expect(payload.env).toEqual({ K: 'V', E: '' })
  })
})

describe('DetailForm 保存：空数字不提交空串', () => {
  it('number 字段留空 ⇒ 键缺席（后端 serde(default) 才能表达「不限制 / 取默认」）', async () => {
    const definition = def({
      sections: [
        {
          fields: [
            { key: 'max_tokens', label: 'Max Tokens', widget: 'number' },
            { key: 'name', label: '名称', widget: 'text' },
          ],
        },
      ],
      actions: [{ id: 'save', label: '保存', style: 'primary' }],
    })

    const w = mount(DetailForm, {
      props: {
        definition,
        node: node({ name: 'openai' }),
        values: {},
        capabilities: { mutable: true },
      },
    })

    await w.find('button[title="保存"]').trigger('click')
    const payload = savedFields(w)
    expect(payload).not.toHaveProperty('max_tokens')
    // 文本空串仍然提交：清空文本字段是用户意图，不能与「没填」混为一谈
    expect(payload.name).toBe('')
  })
})

describe('DetailForm visible_when：字段条件显隐', () => {
  const transportDef = () =>
    def({
      sections: [
        {
          fields: [
            {
              key: 'type',
              label: '传输类型',
              widget: 'select',
              options: [
                { value: 'stdio', label: 'stdio' },
                { value: 'http', label: 'HTTP' },
              ],
            },
            { key: 'command', label: '命令', widget: 'text', visible_when: { key: 'type', equals: 'stdio' } },
            { key: 'url', label: 'URL', widget: 'text', visible_when: { key: 'type', not_equals: 'stdio' } },
          ],
        },
      ],
      actions: [{ id: 'save', label: '保存', style: 'primary' }],
    })

  it('条件不满足的字段整行不渲染；切换后按需出现', async () => {
    const w = mount(DetailForm, {
      props: { definition: transportDef(), node: null, capabilities: { mutable: true } },
    })
    expect(w.text()).not.toContain('命令')
    expect(w.text()).toContain('URL')

    await w.find('select').setValue('stdio')
    expect(w.text()).toContain('命令')
    expect(w.text()).not.toContain('URL')
  })

  it('隐藏字段不参与保存（stdio/http 互斥字段不互相污染）', async () => {
    const w = mount(DetailForm, {
      props: { definition: transportDef(), node: null, capabilities: { mutable: true } },
    })
    await w.find('select').setValue('stdio')
    await w.findAll('input[type="text"]')[0].setValue('npx')
    await w.find('select').setValue('http')
    await w.find('input[type="text"]').setValue('https://example.com')
    await w.find('button[title="保存"]').trigger('click')

    const payload = savedFields(w)
    expect(payload.type).toBe('http')
    expect(payload.url).toBe('https://example.com')
    expect(payload.command).toBeUndefined()
  })
})

describe('DetailForm 分区级 visible_when：条件分区显隐', () => {
  const kindDef = () =>
    def({
      sections: [
        {
          fields: [
            {
              key: 'kind',
              label: '来源',
              widget: 'select',
              options: [
                { value: 'http', label: '远程' },
                { value: 'stdio', label: 'CLI' },
              ],
            },
            { key: 'model', label: '模型', widget: 'text', required: true, visible_when: { key: 'kind', not_equals: 'stdio' } },
          ],
        },
        {
          title: 'CLI 服务',
          visible_when: { key: 'kind', equals: 'stdio' },
          fields: [{ key: 'executable', label: '可执行文件', widget: 'text' }],
        },
        {
          title: '本地模型',
          visible_when: { key: 'kind', equals: 'local' },
          fields: [{ key: 'model_path', label: '模型路径', widget: 'text' }],
        },
      ],
      actions: [{ id: 'save', label: '保存', style: 'primary' }],
    })

  it('隐藏分区的标题与字段整组不渲染；切换后按需出现', async () => {
    const w = mount(DetailForm, {
      props: { definition: kindDef(), node: null, capabilities: { mutable: true } },
    })
    expect(w.text()).not.toContain('CLI 服务')
    expect(w.text()).not.toContain('本地模型')

    await w.find('select').setValue('stdio')
    expect(w.text()).toContain('CLI 服务')
    expect(w.text()).toContain('可执行文件')
    expect(w.text()).not.toContain('本地模型')
  })

  it('隐藏分区里的必填字段不拦保存，也不进载荷（隐藏 ≠ 不保存已填值指编辑态回填）', async () => {
    const w = mount(DetailForm, {
      props: { definition: kindDef(), node: null, capabilities: { mutable: true } },
    })
    // stdio 形态：模型必填被字段条件豁免，CLI 分区整组出现
    await w.find('select').setValue('stdio')
    await w.find('input[type="text"]').setValue('qoder')
    await w.find('button[title="保存"]').trigger('click')

    const payload = savedFields(w)
    expect(payload.kind).toBe('stdio')
    expect(payload.executable).toBe('qoder')
    expect(payload.model).toBeUndefined()
    expect(payload.model_path).toBeUndefined()
  })

  it('可见分区的必填字段照常预检（隐藏分区豁免不扩散到可见分区）', async () => {
    const w = mount(DetailForm, {
      props: { definition: kindDef(), node: null, capabilities: { mutable: true } },
    })
    await w.find('button[title="保存"]').trigger('click')
    // http 形态（缺省）：model 必填且可见 ⇒ 拦下并高亮，不发出 save
    expect(savedFields(w)).toEqual({})
    expect(w.text()).toContain('请填写必填项')
  })
})

describe('DetailForm 徽标条件：节点扩展字段回退', () => {
  /**
   * 运行时状态（engine `running` / external_agent `bound`）只存在于节点自述的
   * 扩展字段（后端 flatten 到顶层），表单模型里不会有这些键——徽标条件必须
   * 能取到它们，否则运行时徽标永远不亮。
   */
  const badgeDef = () =>
    def({
      binding: 'option',
      sections: [{ fields: [{ key: 'enabled', label: '启用', widget: 'toggle', default: true }] }],
      badges: [
        { when: { key: 'bound', equals: true }, label: '服务中', style: 'accent' },
        { when: { key: 'enabled', equals: false }, label: '已停用', style: 'disabled' },
      ],
    })

  it('徽标条件从节点顶层扩展字段取值；字段模型里的同名键仍以字段为准', () => {
    const w = mount(DetailForm, {
      props: {
        definition: badgeDef(),
        node: node({ name: 'ea-1', bound: true, enabled: true }),
        values: { enabled: true },
        capabilities: { mutable: true },
      },
    })
    expect(w.text()).toContain('服务中')
    expect(w.text()).not.toContain('已停用')
  })

  it('扩展字段缺席 ⇒ 徽标不亮（不得把 undefined 当成立）', () => {
    const w = mount(DetailForm, {
      props: {
        definition: badgeDef(),
        node: node({ name: 'ea-2' }),
        values: { enabled: false },
        capabilities: { mutable: true },
      },
    })
    expect(w.text()).not.toContain('服务中')
    expect(w.text()).toContain('已停用')
  })
})

describe('DetailForm 动作条件：正文模型投影键回退', () => {
  /**
   * 插件管理的装配动作（启用 / 停用 / 卸载）**恒在定义里**，显隐全靠 read 正文
   * 注入的投影键（`plugin_enabled` / `plugin_required` / `plugin_can_disable`）。
   * 这些键既没声明成字段、也不在节点上——条件求值必须回退到 `values`，
   * 否则整组按钮静默消失（真实回归：插件管理页找不到任何启停入口）。
   */
  const pluginDef = () =>
    def({
      binding: 'option',
      sections: [{ fields: [{ key: 'max_messages', label: '最大消息数', widget: 'number' }] }],
      actions: [
        { id: 'plugin.enable', label: '启用', style: 'primary', when: { key: 'plugin_enabled', equals: false } },
        {
          id: 'plugin.disable',
          label: '停用',
          style: 'secondary',
          when: {
            all: [
              { key: 'plugin_enabled', equals: true },
              { key: 'plugin_can_disable', equals: true },
            ],
          },
        },
        { id: 'vdfs.delete', label: '卸载', style: 'danger', when: { key: 'plugin_required', equals: false } },
      ],
    })

  function mountWithValues(values: Record<string, unknown>) {
    return mount(DetailForm, {
      props: {
        definition: pluginDef(),
        node: node({ name: 'agent' }),
        values,
        capabilities: { mutable: true },
      },
    })
  }

  it('已启用可停用且非必需 ⇒ 停用 + 卸载出现，启用不出现', () => {
    const w = mountWithValues({ plugin_enabled: true, plugin_required: false, plugin_can_disable: true })
    expect(w.find('button[title="停用"]').exists()).toBe(true)
    expect(w.find('button[title="卸载"]').exists()).toBe(true)
    expect(w.find('button[title="启用"]').exists()).toBe(false)
  })

  it('已停用 ⇒ 启用出现，停用 / 卸载照旧按各自条件', () => {
    const w = mountWithValues({ plugin_enabled: false, plugin_required: false, plugin_can_disable: true })
    expect(w.find('button[title="启用"]').exists()).toBe(true)
    expect(w.find('button[title="停用"]').exists()).toBe(false)
    expect(w.find('button[title="卸载"]').exists()).toBe(true)
  })

  it('必需插件 ⇒ 卸载不出现（可以停用，但不可删除）', () => {
    const w = mountWithValues({ plugin_enabled: true, plugin_required: true, plugin_can_disable: true })
    expect(w.find('button[title="停用"]').exists()).toBe(true)
    expect(w.find('button[title="卸载"]').exists()).toBe(false)
  })

  it('投影键缺席 ⇒ 带条件的动作不出现（不得把 undefined 当成立）', () => {
    const w = mountWithValues({})
    expect(w.find('button[title="启用"]').exists()).toBe(false)
    expect(w.find('button[title="停用"]').exists()).toBe(false)
    expect(w.find('button[title="卸载"]').exists()).toBe(false)
  })
})

describe('DetailForm info 绑定：只读概览 + open-container', () => {
  const infoDef = () =>
    def({
      binding: 'info',
      sections: [
        {
          fields: [
            {
              key: 'scope',
              label: '来源层级',
              widget: 'static',
              options: [
                { value: 'workspace', label: '工作区级' },
                { value: 'global', label: '全局级' },
              ],
            },
            { key: 'count_prompt', label: '提示词', widget: 'static' },
          ],
        },
      ],
      actions: [
        { id: 'open-container', label: '浏览内部', style: 'primary', payload: { kind: 'subagent' } },
        { id: 'delete', label: '删除', style: 'icon danger' },
      ],
    })

  /** 概览字段是节点顶层的扩展字段（后端 flatten 下发），不是另一份摘要形状 */
  const agentDirNode = node({
    name: 'b1',
    title: 'B1',
    kind: 'subagent',
    path: '@vfs/subagent/b1',
    scope: 'workspace',
    count_prompt: 2,
  })

  it('static 字段从节点顶层取值，options 做值→标签映射', () => {
    const w = mount(DetailForm, {
      props: { definition: infoDef(), node: agentDirNode, capabilities: { mutable: true } },
    })
    expect(w.text()).toContain('工作区级')
    expect(w.text()).toContain('2')
    // info 绑定无保存语义
    expect(emittedAction(w, 'save')).toHaveLength(0)
  })

  it('static 字段无节点值时展示声明的固定文案', () => {
    const definition = def({
      binding: 'option',
      sections: [{ fields: [{ key: 'boundary', label: '能力边界', widget: 'static', default: '不提供容器隔离' }] }],
    })
    const w = mount(DetailForm, {
      props: { definition, node: node({ name: 'sandbox' }), values: {}, capabilities: { mutable: true } },
    })
    expect(w.find('.static-value').text()).toBe('不提供容器隔离')
  })

  it('open-container / delete 都经统一 action 通道上抛（不做业务特判）', async () => {
    const w = mount(DetailForm, {
      props: { definition: infoDef(), node: agentDirNode, capabilities: { mutable: true } },
    })
    const buttons = w.findAll('.ea-btn')
    await buttons[0].trigger('click')
    await buttons[1].trigger('click')
    expect(w.emitted('action')).toEqual([
      ['open-container', { kind: 'subagent' }],
      ['delete', undefined],
    ])
  })

  it('动作区完全由定义声明决定：渲染顺序与 busy_label 由定义驱动', () => {
    const definition = def({
      sections: [],
      actions: [
        { id: 'save', label: '保存', style: 'primary' },
        { id: 'delete', label: '删除', style: 'danger', busy_label: '删除中…' },
      ],
    })
    const w = mount(DetailForm, {
      props: {
        definition,
        node: node({ name: 'b1', title: 'B', kind: 'subagent' }),
        capabilities: { mutable: true },
        testing: true,
      },
    })
    // 图标优先渲染：tooltip（title）= 动作名 / 进行中 busy_label
    const titles = w.findAll('.ea-btn').map((b) => b.attributes('title'))
    expect(titles).toEqual(['保存', '删除中…'])
  })

  it('定义声明什么就渲染什么——没有第二组「机制动作」注入', () => {
    const w = mount(DetailForm, {
      props: {
        definition: def({
          sections: [],
          actions: [
            {
              id: 'open-container',
              label: '浏览内部（子智能体）',
              style: 'primary',
              payload: { kind: 'agent' },
            },
          ],
        }),
        node: node({ name: 's1', title: 'S', kind: 'agent' }),
        capabilities: { mutable: true },
      },
    })
    const titles = w.findAll('.ea-btn').map((b) => b.attributes('title'))
    expect(titles).toEqual(['浏览内部（子智能体）'])
    expect(w.find('.ea-divider').exists()).toBe(false)
  })
})

describe('DetailForm table：行编排与单元格错误', () => {
  const definition = def({
    sections: [
      {
        fields: [
          {
            key: 'items',
            label: '项目',
            widget: 'table',
            columns: [
              { key: 'kind', label: '类型', widget: 'select', options: [{ value: 'a', label: 'A' }] },
              { key: 'value', label: '值' },
            ],
          },
        ],
      },
    ],
    actions: [{ id: 'save', label: '保存', style: 'primary' }],
  })

  it('窄栏下表格放在可键盘聚焦的横向滚动区内', () => {
    const w = mount(DetailForm, {
      props: {
        definition,
        node: node({ name: 'srv' }),
        values: { items: [{ kind: 'a', value: 'first' }] },
        capabilities: { mutable: true },
      },
    })
    const scroll = w.find('.table-scroll')
    expect(scroll.attributes('role')).toBe('region')
    expect(scroll.attributes('tabindex')).toBe('0')
    expect(scroll.attributes('aria-label')).toBe('项目表格')
    expect(scroll.find('.table-grid').exists()).toBe(true)
  })

  it('上移与复制写回同一表单模型，保存保留新顺序', async () => {
    const w = mount(DetailForm, {
      props: {
        definition,
        node: node({ name: 'srv' }),
        values: { items: [{ kind: 'a', value: 'first' }, { kind: 'a', value: 'second' }] },
        capabilities: { mutable: true },
      },
    })
    await w.find('button[aria-label="下移第 1 行"]').trigger('click')
    await w.find('button[aria-label="复制第 1 行"]').trigger('click')
    await w.find('button[title="保存"]').trigger('click')
    expect((savedFields(w)).items).toEqual([
      { kind: 'a', value: 'second' },
      { kind: 'a', value: 'second' },
      { kind: 'a', value: 'first' },
    ])
  })

  it('表格预填与保存都丢弃非法行', async () => {
    const tableDef = def({
      binding: 'option',
      sections: [{
        fields: [{
          key: 'rules', label: '规则', widget: 'table',
          columns: [{ key: 'value', label: '值' }],
        }],
      }],
      actions: [{ id: 'save', label: '保存', style: 'primary' }],
    })
    const w = mount(DetailForm, {
      props: {
        definition: tableDef,
        node: node({ name: 'sandbox' }),
        values: { rules: [{ value: 'keep' }, null, 'bad', [{ value: 'nested' }]] },
        capabilities: { mutable: true },
      },
    })
    expect(w.findAll('.table-grid tbody tr')).toHaveLength(1)
    await w.find('button[title="保存"]').trigger('click')
    expect((savedFields(w)).rules).toEqual([{ value: 'keep' }])
  })

  it('表格 select 保留空选择，datalist 允许输入自定义事实种类', async () => {
    const tableDef = def({
      sections: [{
        fields: [{
          key: 'rules', label: '规则', widget: 'table',
          columns: [
            { key: 'kind', label: '对象', widget: 'datalist', options: [{ value: 'url', label: 'URL' }] },
            { key: 'action', label: '动作', widget: 'select', options: [{ value: 'allow', label: '允许' }] },
          ],
        }],
      }],
      actions: [{ id: 'save', label: '保存', style: 'primary' }],
    })
    const w = mount(DetailForm, {
      props: {
        definition: tableDef,
        node: node({ name: 'srv' }),
        values: { rules: [{ kind: '', action: '' }] },
        capabilities: { mutable: true },
      },
    })
    expect(w.find<HTMLSelectElement>('.table-grid select').element.value).toBe('')
    expect(w.find('.table-grid select option').text()).toBe('请选择')
    const kind = w.find<HTMLInputElement>('.table-grid input[list]')
    expect(kind.attributes('list')).toBeTruthy()
    expect(w.find('datalist option').attributes('value')).toBe('url')
    await kind.setValue('custom_fact')
    await w.find('button[title="保存"]').trigger('click')
    expect((savedFields(w)).rules).toEqual([
      { kind: 'custom_fact', action: '' },
    ])
  })

  it('行.列错误就地标记单元格，并汇总到所属字段', () => {
    const w = mount(DetailForm, {
      props: {
        definition,
        node: node({ name: 'srv' }),
        values: { items: [{ kind: 'a', value: 'first' }, { kind: '', value: '' }] },
        fieldErrors: [{ field: 'items.1.kind', message: '请选择类型' }],
        capabilities: { mutable: true },
      },
    })
    expect(w.findAll('.table-grid .input-invalid')).toHaveLength(1)
    expect(w.find('.table-grid .input-invalid').attributes('aria-invalid')).toBe('true')
    expect(w.text()).toContain('请选择类型')
    expect(w.find('.setting-info .field-error').text()).toBe('请选择类型')
  })
})

describe('DetailForm disabled_when：条件成立才禁用', () => {
  const deleteOnly = {
    id: 'delete',
    label: '删除',
    style: 'danger',
    disabled_when: { key: 'is_existing', equals: false },
  }

  function mountWith(target: AdrNode | null) {
    return mount(DetailForm, {
      props: {
        definition: def({ sections: [], actions: [deleteOnly] }),
        node: target,
        capabilities: { mutable: true },
      },
    })
  }

  it('已存在节点：条件不成立 ⇒ 按钮可点', () => {
    const w = mountWith(node({ name: 'srv' }))
    expect(w.find<HTMLButtonElement>('.ea-btn').element.disabled).toBe(false)
  })

  it('新建态（无节点）：条件成立 ⇒ 按钮禁用', () => {
    const w = mountWith(null)
    expect(w.find<HTMLButtonElement>('.ea-btn').element.disabled).toBe(true)
  })

  it('无 disabled_when ⇒ 一律不禁用（缺省语义不能翻成禁用）', () => {
    const w = mount(DetailForm, {
      props: {
        definition: def({ sections: [], actions: [{ id: 'delete', label: '删除', style: 'danger' }] }),
        node: node({ name: 'srv' }),
        capabilities: { mutable: true },
      },
    })
    expect(w.find<HTMLButtonElement>('.ea-btn').element.disabled).toBe(false)
  })
})

describe('DetailForm 资源只读与字段可访问性', () => {
  it('readonly 统一禁用输入、toggle、表格、路径与子表单入口', async () => {
    const definition = def({
      sections: [{
        fields: [
          { key: 'name', label: '名称', widget: 'text' },
          { key: 'secret', label: '密钥', widget: 'password' },
          { key: 'count', label: '数量', widget: 'number' },
          { key: 'model', label: '模型', widget: 'datalist' },
          { key: 'notes', label: '备注', widget: 'textarea' },
          { key: 'kind', label: '类型', widget: 'select', options: [{ value: 'a', label: 'A' }] },
          { key: 'enabled', label: '启用', widget: 'toggle' },
          { key: 'location', label: '位置', widget: 'path', pick: 'directory' },
          { key: 'nested', label: '子配置', widget: 'form', form: { binding: 'option', sections: [] } },
          { key: 'items', label: '项目', widget: 'table', columns: [{ key: 'value', label: '值' }] },
        ],
      }],
      actions: [{ id: 'save', label: '保存', style: 'primary' }],
    })
    const w = mount(DetailForm, {
      props: {
        definition,
        node: node({ name: 'srv' }),
        values: { items: [{ value: 'a' }] },
        capabilities: { mutable: false },
        readonly: true,
      },
    })

    const controls = w.findAll(
      '.setting-item input, .setting-item select, .setting-item textarea, .setting-item button'
    )
    expect(controls.length).toBeGreaterThan(10)
    for (const control of controls) expect(control.attributes('disabled')).toBeDefined()
    expect(w.find<HTMLButtonElement>('.ea-btn').element.disabled).toBe(true)
    await w.find('.ea-btn').trigger('click')
    expect(emittedAction(w, 'save')).toHaveLength(0)
  })

  it('说明关联到控件，必填控件补齐 aria-required，错误与说明可同时读取', async () => {
    const definition = def({
      binding: 'option',
      sections: [{
        fields: [
          { key: 'name', label: '名称', widget: 'text', required: true, description: '填写显示名称' },
          { key: 'notes', label: '备注', widget: 'textarea', description: '支持多行' },
          { key: 'enabled', label: '启用', widget: 'toggle', required: true, description: '是否启用' },
          {
            key: 'kind', label: '类型', widget: 'select', required: true, description: '选择类型',
            options: [{ value: 'a', label: 'A' }],
          },
        ],
      }],
    })
    const w = mount(DetailForm, {
      props: {
        definition,
        node: node({ name: 'srv' }),
        values: { name: 'demo', enabled: true, kind: 'a' },
        capabilities: { mutable: true },
      },
    })

    for (const label of ['名称', '启用', '类型']) {
      expect(w.find(`[aria-label="${label}"]`).attributes('aria-required')).toBe('true')
    }
    expect(w.find('textarea').attributes('aria-required')).toBeUndefined()

    for (const label of ['名称', '备注', '启用', '类型']) {
      const control = w.find(`[aria-label="${label}"]`)
      const ids = control.attributes('aria-describedby')?.split(' ') ?? []
      expect(ids).toHaveLength(1)
      expect(w.find(`#${ids[0]}`).classes()).toContain('setting-desc')
    }

    await w.setProps({ fieldErrors: [{ field: 'name', message: '名称不可用' }] })
    const ids = w.find('input[aria-label="名称"]').attributes('aria-describedby')?.split(' ') ?? []
    expect(ids).toHaveLength(2)
    expect(w.find(`#${ids[0]}`).text()).toBe('填写显示名称')
    expect(w.find(`#${ids[1]}`).text()).toBe('名称不可用')
  })

  it('纯空白必填值拦截保存，补填后就地错误与汇总同步清除', async () => {
    const definition = def({
      binding: 'option',
      sections: [{
        fields: [
          { key: 'name', label: '名称', widget: 'text', required: true, description: '填写显示名称' },
          { key: 'endpoint', label: '端点', widget: 'text', required: true },
        ],
      }],
      actions: [{ id: 'save', label: '保存', style: 'primary' }],
    })
    const w = mount(DetailForm, {
      props: {
        definition,
        node: node({ name: 'srv' }),
        values: { name: '   ', endpoint: '\t  ' },
        capabilities: { mutable: true },
      },
    })

    await w.find('button[title="保存"]').trigger('click')
    expect(emittedAction(w, 'save')).toHaveLength(0)
    expect(w.find('.form-required-error').text()).toBe('请填写必填项：名称、端点')
    expect(w.findAll('.field-error')).toHaveLength(2)

    const name = w.find('input[aria-label="名称"]')
    await name.setValue('  名称  ')
    expect(name.attributes('aria-describedby')?.split(' ')).toHaveLength(1)
    expect(w.findAll('.field-error')).toHaveLength(1)
    expect(w.find('.form-required-error').text()).toBe('请填写必填项：端点')

    await w.find('input[aria-label="端点"]').setValue(' https://example.com ')
    expect(w.find('.form-required-error').exists()).toBe(false)
    expect(w.findAll('.field-error')).toHaveLength(0)
    await w.find('button[title="保存"]').trigger('click')
    expect(savedFields(w)).toEqual({
      name: '  名称  ',
      endpoint: ' https://example.com ',
    })
  })
})

describe('DetailForm option 绑定（VDFS）：异步 values 到达触发预填', () => {
  // VDFS 走 option 绑定，`values` 来自 `vdfs.read`、在挂载后才异步返回。
  // 若 watch 的身份键不纳入「数据是否到位」，则「挂载（null）→ 数据到达（对象）」
  // 会被门闩判成同一身份而 early-return，预填永不执行
  // ⇒ 表现为：标题回落 title_fallback、字段全空。
  const optionDef = () =>
    def({
      binding: 'option',
      title_from: ['name'],
      title_fallback: '新建 Provider',
      subtitle_from: ['provider'],
      sections: [
        {
          fields: [
            { key: 'name', label: '名称', widget: 'text' },
            {
              key: 'provider',
              label: '提供商',
              widget: 'select',
              options: [
                { value: 'openai', label: 'OpenAI' },
                { value: 'anthropic', label: 'Anthropic' },
              ],
            },
            { key: 'model', label: '模型', widget: 'datalist' },
          ],
        },
      ],
      actions: [{ id: 'save', label: '保存', style: 'primary' }],
    })

  const adrNode = node({ name: 'gpt4', title: 'gpt4', kind: 'model' })

  it('挂载时 values 为 null → 标题回落 fallback、字段空；read 返回后预填生效', async () => {
    const w = mount(DetailForm, {
      props: {
        definition: optionDef(),
        node: adrNode,
        values: null,
        capabilities: { mutable: true },
      },
    })

    // 挂载瞬间：数据未到位，预填被跳过
    expect(w.find('.title-text').text()).toBe('新建 Provider')
    expect((w.findAll('input[type="text"]')[0].element as HTMLInputElement).value).toBe('')
    expect(w.find('select').element.value).toBe('')

    // 模拟 vdfs.read 异步返回
    await w.setProps({ values: { name: 'My GPT', provider: 'openai', model: 'gpt-4o' } })

    // 数据到位后：身份键翻转（…:0 → …:1），触发表单预填
    expect(w.find('.title-text').text()).toBe('My GPT')
    expect(w.find('.title-line').attributes('title')).toBe('My GPT · OpenAI')
    expect(w.find('.detail-head .subtitle').exists()).toBe(false)
    const values = w
      .findAll('input[type="text"]')
      .map((i) => (i.element as HTMLInputElement).value)
    expect(values).toContain('My GPT')
    expect(values).toContain('gpt-4o')
    expect(w.find('select').element.value).toBe('openai')
  })

  it('同节点后台刷新（values 换新对象但身份键不变）→ 保留编辑现场，不重填', async () => {
    const w = mount(DetailForm, {
      props: {
        definition: optionDef(),
        node: adrNode,
        values: { name: 'A', provider: 'openai', model: 'a-m' },
        capabilities: { mutable: true },
      },
    })
    expect(w.find('.title-text').text()).toBe('A')

    // 同节点（仍 gpt4）values 换成新对象：键仍是 model:gpt4:1 → 不重新预填，
    // 编辑现场被保留（此处无用户编辑，故维持首次预填值 A，而非 A-REFRESH）
    await w.setProps({ values: { name: 'A-REFRESH', provider: 'anthropic', model: 'a-m2' } })
    expect(w.find('.title-text').text()).toBe('A')
  })

  it('option 绑定隐藏字段既不校验也不保存', async () => {
    const w = mount(DetailForm, {
      props: {
        definition: def({
          binding: 'option',
          sections: [{
            fields: [
              { key: 'mode', label: '模式', widget: 'select', options: [{ value: 'off', label: '关闭' }] },
              { key: 'payload', label: '隐藏载荷', widget: 'json', visible_when: { key: 'mode', equals: 'on' } },
            ],
          }],
          actions: [{ id: 'save', label: '保存', style: 'primary' }],
        }),
        node: node({ name: 'settings' }),
        values: { mode: 'off', payload: '{ broken' },
        capabilities: { mutable: true },
      },
    })
    expect(w.text()).not.toContain('隐藏载荷')
    await w.find('button[title="保存"]').trigger('click')
    expect(savedFields(w)).toEqual({ mode: 'off' })
  })

  it('option 绑定保存只交回纯字段值（不带 id，也不被动作载荷污染）', async () => {
    const w = mount(DetailForm, {
      props: {
        definition: def({
          binding: 'option',
          sections: [{ fields: [{ key: 'interval', label: '间隔', widget: 'number', default: 30 }] }],
          actions: [{ id: 'save', label: '保存', style: 'primary', payload: { skip_validation: true } }],
        }),
        node: adrNode,
        values: { interval: 7 },
        capabilities: { mutable: true },
      },
    })
    await w.find('button[title="保存"]').trigger('click')
    const payload = savedFields(w)
    expect(payload).toEqual({ interval: 7 })
    expect(savePayload(w).skip_validation).toBe(true)
  })

  it('测试连接上交当前草稿，不写回已保存值', async () => {
    const w = mount(DetailForm, {
      props: {
        definition: def({
          binding: 'option',
          sections: [{ fields: [{ key: 'model', label: '模型', widget: 'text' }] }],
          actions: [{ id: 'vdfs.test', label: '测试连接', style: 'secondary' }],
        }),
        node: adrNode,
        values: { model: 'saved-model' },
        capabilities: { mutable: true },
      },
    })
    await w.find('input').setValue('draft-model')
    await w.find('button[title="测试连接"]').trigger('click')
    const testEvs = emittedAction(w, 'vdfs.test')
    expect(testEvs[testEvs.length - 1]?.[1]).toEqual({ model: 'draft-model' })
    expect(emittedAction(w, 'save')).toHaveLength(0)
  })
})

describe('DetailForm path 取值', () => {
  it('browser 打开 Server 目录选择器，选择结果写入表单模型', async () => {
    P.pickPath.mockImplementationOnce(async (kind, options) => {
      options?.onBrowserPick?.({ kind: kind ?? 'directory' })
      return null
    })
    const definition = def({
      sections: [{
        fields: [{ key: 'location', label: '位置', widget: 'path', pick: 'directory' }],
      }],
      actions: [{ id: 'save', label: '保存', style: 'primary' }],
    })
    const w = mount(DetailForm, {
      props: { definition, node: null, values: { location: '/srv/old' }, capabilities: { mutable: true } },
    })

    await w.find('button[title="选择目录"]').trigger('click')
    const picker = w.findComponent(DirectoryPicker)
    expect(picker.exists()).toBe(true)
    expect(picker.props('initialPath')).toBe('/srv/old')
    picker.vm.$emit('select', '/srv/new')
    await w.find('button[title="保存"]').trigger('click')

    expect(savedFields(w)).toEqual(expect.objectContaining({ location: '/srv/new' }))
  })
})

describe('DetailForm json widget：格式化编辑 + 语法拦截', () => {
  const jsonDef = () =>
    def({
      binding: 'option',
      sections: [{ fields: [{ key: 'facts', label: '事实白名单', widget: 'json' }] }],
      actions: [{ id: 'save', label: '保存', style: 'primary' }],
    })

  it('预填结构化对象为格式化文本，保存解析回结构', async () => {
    const w = mount(DetailForm, {
      props: {
        definition: jsonDef(),
        node: node({ name: 'sandbox' }),
        values: { facts: { shell_command: ['git status'] } },
        capabilities: { mutable: true },
      },
    })
    const ta = w.find('textarea')
    expect((ta.element as HTMLTextAreaElement).value).toContain('\n')
    await w.find('button[title="保存"]').trigger('click')
    const payload = savedFields(w)
    expect(payload.facts).toEqual({ shell_command: ['git status'] })
  })

  it('非法 JSON 就地提示且阻止保存', async () => {
    const w = mount(DetailForm, {
      props: {
        definition: jsonDef(),
        node: node({ name: 'sandbox' }),
        values: {},
        capabilities: { mutable: true },
      },
    })
    await w.find('textarea').setValue('{ broken')
    expect(w.find('.field-error').text()).toContain('JSON 格式错误')
    await w.find('button[title="保存"]').trigger('click')
    expect(emittedAction(w, 'save')).toHaveLength(0)
  })

  it('留空 json 字段省略该键（不提交空串）——留空 = 不限制', async () => {
    const w = mount(DetailForm, {
      props: {
        definition: jsonDef(),
        node: node({ name: 'sandbox' }),
        values: {},
        capabilities: { mutable: true },
      },
    })
    await w.find('button[title="保存"]').trigger('click')
    const payload = savedFields(w)
    expect(payload).not.toHaveProperty('facts')
  })
})
