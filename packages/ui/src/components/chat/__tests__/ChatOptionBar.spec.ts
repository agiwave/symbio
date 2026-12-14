// @vitest-environment happy-dom
/**
 * ChatOptionBar —— 智能体选项栏（紧凑渲染形态）单测
 *
 * 本组件是 `DetailDefinition` 的**第二种渲染形态**（纵向表单是第一种）。这里钉住
 * 的是「定义 → 交互 → 落库」这条链，按 `DetailField.widget` 分派：
 *
 * - `select`：展开候选菜单（候选 = `field.options`，说明 = `DetailOption.description`），
 *   选中后把 `{ <field.key>: <候选 value> }` 写进智能体 metadata；
 * - `path`  ：经原生取值原语取值后直接写入；`disabled_when` 成立时不可点；
 * - `form`  ：弹出子表单，保存整份子对象；
 * - 草稿态（无 `agentAdr`）：不落库，缓冲在 `getDraftMetadata()` 里。
 *
 * 三条**不变量**值得单独说，它们错了都不会报错、只会静默走样：
 *
 * 1. **前端零业务字段名**——写入的键来自定义（`field.key`），不是组件里写死的
 *    字符串。测试因此用一组**虚构字段名**（`alpha` / `beta`）验证这一点：真实
 *    智能体字段名在组件里出现一次都算违约；
 * 2. **按钮文本与候选选中态必须同源**（都按「生效值」= 值 ?? `default` 算），
 *    否则会出现「按钮写着中风险、菜单里却一个都没勾」；
 * 3. **未设置时的按钮文本来自 `options` 的值→标签表**（`path` / `form` 没有候选
 *    菜单，`options` 退化为查表），这是「外观不变」的关键一格。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'

const hoisted = vi.hoisted(() => ({
  updateAgent: vi.fn(async (_id: string, _patch: Record<string, unknown>) => {}),
  pickPath: vi.fn(async (
    _kind?: string,
    _options?: { initialPath?: string; onBrowserPick?: (request: { kind: string; initialPath?: string }) => void },
  ) => null as string | null),
  applyAgentMetadataPatch: vi.fn(),
}))

vi.mock('@/services/agent', () => ({ updateAgent: hoisted.updateAgent }))
vi.mock('@/services/nativePick', () => ({ pickPath: hoisted.pickPath }))
vi.mock('@/services/home', () => ({
  getWorkspacePath: vi.fn(async () => ({ workdir: '', expanded_path: '', recent_workspaces: [] })),
}))
vi.mock('@/services/hostDirectories', () => ({
  getHostRuntime: vi.fn(async () => ({
    homedir: '/srv/home/me', bootstrap_path: '/srv/bootstrap', deployment: 'server',
    capabilities: { directory_browser: true },
  })),
  listHostDirectories: vi.fn(async () => ({ path: '/srv/home/me', parent: '/srv', roots: [], entries: [] })),
}))
// store 只出「智能体 metadata 的唯一写入实现」一个动作（`patchAgentMetadata`
// = 后端写 + 本地镜射）。这里按它的真实两步复刻，使既有断言仍能分别看见
// 「写了什么」与「镜射了什么」——组件本身只该知道「保存一次」。
vi.mock('@/stores/agents', () => ({
  useAgentsStore: () => ({
    patchAgentMetadata: async (id: string, patch: Record<string, unknown>) => {
      await hoisted.updateAgent(id, patch)
      hoisted.applyAgentMetadataPatch(id, patch)
    },
  }),
}))

import ChatOptionBar from '../ChatOptionBar.vue'
import OptionFormDialog from '../OptionFormDialog.vue'
import DirectoryPicker from '@/components/common/DirectoryPicker.vue'
import DetailForm from '@/components/adr/DetailForm.vue'
import type { DetailDefinition } from '@/schemas/adr'

/** 一组虚构字段：组件不该认识任何真实业务字段名 */
function definition(): DetailDefinition {
  return {
    binding: 'option',
    title_fallback: '智能体选项',
    sections: [
      {
        collapsed: false,
        fields: [
          {
            key: 'alpha',
            label: '甲',
            description: '甲说明',
            widget: 'path',
            icon: 'folder',
            pick: 'directory',
            options: [{ value: '', label: '未选择' }],
            // 与后端 `workdir_field` 同形：`truthy` 而不是 `not_equals: 0`，
            // 使草稿节点（没有 `message_count` 键）不被判成「有历史」
            disabled_when: {
              all: [
                { key: 'message_count', truthy: true },
                { key: 'alpha', truthy: true },
              ],
            },
          },
          {
            key: 'beta',
            label: '乙',
            widget: 'select',
            icon: 'risk',
            default: 'b',
            options: [
              { value: 'a', label: '甲选', description: '甲选说明' },
              { value: 'b', label: '乙选' },
              { value: 'c', label: '丙选' },
            ],
          },
          {
            key: 'gamma',
            label: '丙',
            widget: 'form',
            icon: 'heartbeat',
            options: [
              { value: 'true', label: '已开启' },
              { value: 'false', label: '未开启' },
            ],
            // 子对象缺省值：未配置过时按钮显示「未开启」，子表单据此预填
            default: { enabled: false, interval_seconds: 300 },
            form: {
              binding: 'option',
              title_from: ['enabled'],
              title_fallback: '丙',
              sections: [{ collapsed: false, fields: [{ key: 'enabled', label: '开关', widget: 'toggle' }] }],
              actions: [{ id: 'save', label: '保存', style: 'primary' }],
            },
          },
        ],
      },
    ],
  }
}

function mountBar(props: Record<string, unknown> = {}) {
  return mount(ChatOptionBar, { props: { definition: definition(), ...props } })
}

/** 第 i 个字段按钮（顺序 = 定义顺序） */
function btn(w: ReturnType<typeof mount>, i: number) {
  return w.findAll('button.option-btn')[i]
}

beforeEach(() => {
  hoisted.updateAgent.mockClear()
  hoisted.pickPath.mockClear()
  hoisted.applyAgentMetadataPatch.mockClear()
  hoisted.pickPath.mockResolvedValue(null)
})

enableAutoUnmount(afterEach)
afterEach(() => {
  document.body.replaceChildren()
  vi.restoreAllMocks()
})

describe('ChatOptionBar：按钮文本（紧凑形态的取值规则）', () => {
  it('select 未设置时显示定义缺省值的标签（default 查表）', () => {
    const w = mountBar()
    expect(btn(w, 1).text()).toContain('乙选')
  })

  it('select 已设置时显示当前值的标签（值→标签查表，前端不硬编码取值）', () => {
    const w = mountBar({ values: { beta: 'c' } })
    expect(btn(w, 1).text()).toContain('丙选')
  })

  it('path 显示路径末段；未设置时显示 options 里 value="" 的标签', () => {
    const w = mountBar({ values: { alpha: 'D:\\work\\proj' } })
    expect(btn(w, 0).text()).toContain('proj')

    const empty = mountBar()
    expect(btn(empty, 0).text()).toContain('未选择')
  })

  it('form 先按子定义 title_from 取代表值再查表（开 / 关）', () => {
    const off = mountBar({ values: { gamma: { enabled: false } } })
    expect(btn(off, 2).text()).toContain('未开启')

    const on = mountBar({ values: { gamma: { enabled: true } } })
    expect(btn(on, 2).text()).toContain('已开启')
  })

  it('form 未配置过时按字段 default 里的代表值显示（不是字段名）', () => {
    const w = mountBar()
    expect(btn(w, 2).text()).toContain('未开启')
    expect(btn(w, 2).text()).not.toContain('丙')
  })

  it('visible_when 不成立的字段整条不渲染', () => {
    const def = definition()
    def.sections[0].fields[1].visible_when = { key: 'beta', equals: 'never' }
    const w = mount(ChatOptionBar, { props: { definition: def } })
    expect(w.findAll('button.option-btn')).toHaveLength(2)
  })
})

describe('ChatOptionBar：select 分派（菜单 → 落库）', () => {
  it('点击展开候选菜单，候选说明照常显示', async () => {
    const w = mountBar({ agentAdr: 's1' })
    await btn(w, 1).trigger('click')

    const items = w.findAll('.menu-item')
    expect(items).toHaveLength(3)
    expect(items[0].text()).toContain('甲选说明')
  })

  it('当前值对应的候选标记为选中（选中态与按钮文本同源）', async () => {
    const w = mountBar({ agentAdr: 's1', values: { beta: 'c' } })
    await btn(w, 1).trigger('click')

    const items = w.findAll('.menu-item')
    expect(items[2].classes()).toContain('active')
    expect(items[0].classes()).not.toContain('active')
  })

  it('选中候选 ⇒ 以 field.key 为键写入智能体 metadata，并本地镜射', async () => {
    const w = mountBar({ agentAdr: 's1' })
    await btn(w, 1).trigger('click')
    await w.findAll('.menu-item')[0].trigger('click')
    await flushPromises()

    expect(hoisted.updateAgent).toHaveBeenCalledWith('s1', { beta: 'a' })
    expect(hoisted.applyAgentMetadataPatch).toHaveBeenCalledWith('s1', { beta: 'a' })
    // 落库后菜单收起
    expect(w.find('.opt-menu').exists()).toBe(false)
  })

  it('再次点击同一按钮收起菜单（不落库）', async () => {
    const w = mountBar({ agentAdr: 's1' })
    await btn(w, 1).trigger('click')
    await btn(w, 1).trigger('click')

    expect(w.find('.opt-menu').exists()).toBe(false)
    expect(hoisted.updateAgent).not.toHaveBeenCalled()
  })

  it('select 禁用时原生 disabled，点击与方向键均不能展开', async () => {
    const def = definition()
    def.sections[0].fields[1].disabled_when = { key: 'beta', equals: 'b' }
    const w = mount(ChatOptionBar, { props: { definition: def, values: { beta: 'b' } } })
    const trigger = btn(w, 1)
    expect(trigger.attributes('disabled')).toBeDefined()

    await trigger.trigger('click')
    trigger.element.dispatchEvent(new KeyboardEvent('keydown', {
      key: 'ArrowDown', bubbles: true, cancelable: true,
    }))
    await flushPromises()

    expect(w.find('.opt-menu').exists()).toBe(false)
    expect(hoisted.updateAgent).not.toHaveBeenCalled()
  })
})

describe('ChatOptionBar：path 分派（原生取值 → 落库）', () => {
  it('点击唤起原生取值原语，取值即写入（无候选菜单）', async () => {
    hoisted.pickPath.mockResolvedValue('/tmp/picked')
    const w = mountBar({ agentAdr: 's1' })

    await btn(w, 0).trigger('click')
    await flushPromises()

    expect(hoisted.pickPath).toHaveBeenCalledWith('directory', expect.objectContaining({
      onBrowserPick: expect.any(Function),
    }))
    expect(hoisted.updateAgent).toHaveBeenCalledWith('s1', { alpha: '/tmp/picked' })
  })

  it('browser 取值请求打开 Server 目录组件，选择后写回字段', async () => {
    hoisted.pickPath.mockImplementationOnce(async (kind, options) => {
      options?.onBrowserPick?.({ kind: kind ?? 'directory' })
      return null
    })
    const w = mountBar({ agentAdr: 's1', values: { alpha: '/srv/projects' } })

    await btn(w, 0).trigger('click')
    await flushPromises()
    const picker = w.findComponent(DirectoryPicker)
    expect(picker.exists()).toBe(true)
    expect(picker.props('initialPath')).toBe('/srv/projects')

    picker.vm.$emit('select', '/srv/projects/app')
    await flushPromises()
    expect(hoisted.updateAgent).toHaveBeenCalledWith('s1', { alpha: '/srv/projects/app' })
    expect(w.findComponent(DirectoryPicker).exists()).toBe(false)
  })

  it('用户取消取值 ⇒ 不落库', async () => {
    hoisted.pickPath.mockResolvedValue(null)
    const w = mountBar({ agentAdr: 's1' })

    await btn(w, 0).trigger('click')
    await flushPromises()

    expect(hoisted.updateAgent).not.toHaveBeenCalled()
  })

  it('disabled_when 成立 ⇒ 原生 disabled 且点击无效（作用域含节点属性）', async () => {
    const w = mountBar({ agentAdr: 's1', values: { alpha: '/a' }, scope: { message_count: 2 } })
    expect(btn(w, 0).classes()).toContain('is-disabled')
    expect(btn(w, 0).attributes('disabled')).toBeDefined()
    expect((btn(w, 0).element as HTMLButtonElement).disabled).toBe(true)

    await btn(w, 0).trigger('click')
    await flushPromises()
    expect(hoisted.pickPath).not.toHaveBeenCalled()

    // 同样的值，但智能体还没有历史 ⇒ 不锁
    const free = mountBar({ agentAdr: 's1', values: { alpha: '/a' }, scope: { message_count: 0 } })
    expect(btn(free, 0).classes()).not.toContain('is-disabled')
    expect(btn(free, 0).attributes('disabled')).toBeUndefined()
  })

  it('草稿态（作用域里没有 message_count）⇒ 不锁：缺席的键按「没有历史」处理', () => {
    // 草稿节点没有任何属性；锁定条件若写成 `not_equals: 0`，缺席键会被判成
    // 「有历史」，新建智能体一上来工作目录就锁死。这条防的就是那个回归。
    const w = mountBar()
    expect(btn(w, 0).classes()).not.toContain('is-disabled')
  })
})

describe('ChatOptionBar：form 分派（子表单 → 落库）', () => {
  it('点击弹出子表单，子对象当前值原样预填', async () => {
    const w = mountBar({ agentAdr: 's1', values: { gamma: { enabled: true } } })
    await btn(w, 2).trigger('click')

    const dialog = w.findComponent(OptionFormDialog)
    expect(dialog.exists()).toBe(true)
    expect(dialog.findComponent(DetailForm).props('values')).toEqual({ enabled: true })
  })

  it('子对象未配置过 ⇒ 子表单按字段 default 预填（缺省配置而非空表）', async () => {
    const w = mountBar({ agentAdr: 's1' })
    await btn(w, 2).trigger('click')

    expect(w.findComponent(OptionFormDialog).findComponent(DetailForm).props('values')).toEqual({
      enabled: false,
      interval_seconds: 300,
    })
  })

  it('子表单保存 ⇒ 整份子对象写入该字段（键来自定义）', async () => {
    const w = mountBar({ agentAdr: 's1' })
    await btn(w, 2).trigger('click')

    const payload = { enabled: true, interval_seconds: 60 }
    w.findComponent(OptionFormDialog).findComponent(DetailForm).vm.$emit('action', 'save', {
      fields: payload,
    })
    await flushPromises()

    expect(hoisted.updateAgent).toHaveBeenCalledWith('s1', { gamma: payload })
    expect(w.findComponent(OptionFormDialog).exists()).toBe(false)
  })

  it('落库失败 ⇒ 上抛提示且不静默（子表单仍关闭）', async () => {
    hoisted.updateAgent.mockRejectedValueOnce(new Error('boom'))
    const w = mountBar({ agentAdr: 's1' })
    await btn(w, 2).trigger('click')

    w.findComponent(OptionFormDialog).findComponent(DetailForm).vm.$emit('action', 'save', {
      fields: { enabled: true },
    })
    await flushPromises()

    // 失败不得被吞掉：按钮文本不因失败而变，且不留下半开的弹窗
    expect(w.findComponent(OptionFormDialog).exists()).toBe(false)
    expect(btn(w, 2).text()).toContain('未开启')
  })
})

describe('ChatOptionBar：草稿态（新建智能体前）', () => {
  it('无 agentAdr ⇒ 不落库，缓冲进 getDraftMetadata()', async () => {
    const w = mountBar()
    await btn(w, 1).trigger('click')
    await w.findAll('.menu-item')[2].trigger('click')
    await flushPromises()

    expect(hoisted.updateAgent).not.toHaveBeenCalled()
    expect((w.vm as unknown as { getDraftMetadata: () => unknown }).getDraftMetadata()).toEqual({
      beta: 'c',
    })
  })

  it('草稿缓冲立即回显（按钮文本与选中态都按缓冲值算）', async () => {
    const w = mountBar()
    await btn(w, 1).trigger('click')
    await w.findAll('.menu-item')[2].trigger('click')
    await flushPromises()

    expect(btn(w, 1).text()).toContain('丙选')

    await btn(w, 1).trigger('click')
    expect(w.findAll('.menu-item')[2].classes()).toContain('active')
  })
})

describe('ChatOptionBar：定义缺席', () => {
  it('没有定义 ⇒ 不渲染任何按钮（智能体页其余部分照常）', () => {
    const w = mount(ChatOptionBar, { props: { definition: null } })
    expect(w.findAll('button.option-btn')).toHaveLength(0)
    expect(w.find('.chat-option-bar').exists()).toBe(true)
  })
})

describe('ChatOptionBar：空候选的去向', () => {
  /** 一份 `select` 候选为空、且**当前没有选中值**的定义（未设置无缺省 ⇒ 文本走 fallback） */
  function noOptionsDefinition(): DetailDefinition {
    return {
      binding: 'option',
      sections: [
        {
          collapsed: false,
          fields: [{ key: 'model', label: '模型', widget: 'select', options: [] }],
        },
      ],
    }
  }

  it('空候选 ⇒ 给出可执行去向，而不是只报「暂无可选项」', async () => {
    const w = mount(ChatOptionBar, { props: { definition: noOptionsDefinition() } })
    await w.find('button.option-btn').trigger('click')

    expect(w.find('.menu-hint').exists()).toBe(true)
    expect(w.find('.hint-action').exists()).toBe(true)
    // 只说「暂无可选项」用户不知道下一步做什么，故必须带一个动作按钮
    expect(w.find('.hint-action').text()).toBeTruthy()
  })

  it('无 router 环境下点击去向按钮不抛错（降级为不跳转）', async () => {
    const w = mount(ChatOptionBar, { props: { definition: noOptionsDefinition() } })
    await w.find('button.option-btn').trigger('click')

    // 选项栏是通用机制件，会被无 router 的场景直接挂载；取不到 router 必须静默降级
    await expect(w.find('.hint-action').trigger('click')).resolves.toBeUndefined()
  })

  it('有 router 时点击去向按钮真的跳转（注入键必须是 vue-router 的 routerKey）', async () => {
    // 用真实 router 装配：字符串键 `'$router'`（Vue 2 写法）在这里会取到 null，
    // 表现为「点了没反应」且类型检查发现不了——本用例专门钉住这一点。
    const { createRouter, createMemoryHistory } = await import('vue-router')
    const router = createRouter({
      history: createMemoryHistory(),
      routes: [{ path: '/', component: { template: '<div/>' } }],
    })
    await router.push('/')
    await router.isReady()

    const w = mount(ChatOptionBar, {
      props: { definition: noOptionsDefinition() },
      global: { plugins: [router] },
    })
    await w.find('button.option-btn').trigger('click')
    await w.find('.hint-action').trigger('click')
    await flushPromises()

    expect(router.currentRoute.value.path).toBe('/')
  })
})

describe('ChatOptionBar：保存进行中的忙态', () => {
  it('写入在途时该字段显示转圈且按钮不可再点', async () => {
    let resolve!: () => void
    hoisted.updateAgent.mockImplementationOnce(
      () => new Promise<void>((r) => { resolve = () => r() }),
    )
    const w = mountBar({ agentAdr: 's1' })
    await btn(w, 1).trigger('click')
    await w.findAll('.menu-item')[0].trigger('click')
    await flushPromises()

    expect(btn(w, 1).classes()).toContain('is-busy')
    expect(btn(w, 1).attributes('aria-busy')).toBe('true')
    expect(btn(w, 1).find('.opt-spinner').exists()).toBe(true)
    expect((btn(w, 1).element as HTMLButtonElement).disabled).toBe(true)
    expect((btn(w, 0).element as HTMLButtonElement).disabled).toBe(true)

    // 忙态里再点不会发出第二次写
    await btn(w, 1).trigger('click')
    expect(hoisted.updateAgent).toHaveBeenCalledTimes(1)

    resolve()
    await flushPromises()
    expect(btn(w, 1).classes()).not.toContain('is-busy')
    expect((btn(w, 1).element as HTMLButtonElement).disabled).toBe(false)
  })
})

describe('ChatOptionBar：候选菜单的键盘导航', () => {
  it('展开即把焦点送到候选项，方向键在候选项间移动', async () => {
    // 焦点只对**已挂载到文档**的元素生效（VTU 默认挂到游离节点上，focus() 无效）
    const w = mount(ChatOptionBar, { props: { definition: definition() }, attachTo: document.body })
    await btn(w, 1).trigger('click')
    await flushPromises()

    const items = w.findAll('.menu-item')
    expect(document.activeElement).toBe(items[1].element) // 当前值 b 对应的候选

    await w.find('.opt-menu').trigger('keydown', { key: 'ArrowDown' })
    expect(document.activeElement).toBe(items[2].element)

    await w.find('.opt-menu').trigger('keydown', { key: 'ArrowDown' })
    expect(document.activeElement).toBe(items[0].element) // 循环

    await w.find('.opt-menu').trigger('keydown', { key: 'ArrowUp' })
    expect(document.activeElement).toBe(items[2].element)

    await w.find('.opt-menu').trigger('keydown', { key: 'Home' })
    expect(document.activeElement).toBe(items[0].element)

    await w.find('.opt-menu').trigger('keydown', { key: 'End' })
    expect(document.activeElement).toBe(items[2].element)
  })
})

describe('ChatOptionBar：菜单焦点恢复与触发键', () => {
  it('提交成功后关闭菜单并把焦点还给触发器', async () => {
    const w = mount(ChatOptionBar, { props: { definition: definition(), agentAdr: 's1' }, attachTo: document.body })
    const trigger = btn(w, 1).element as HTMLButtonElement
    trigger.focus()
    await btn(w, 1).trigger('click')
    await flushPromises()
    expect(document.activeElement).toBe(w.findAll('.menu-item')[1].element)

    await w.findAll('.menu-item')[0].trigger('click')
    await flushPromises()

    expect(w.find('.opt-menu').exists()).toBe(false)
    expect(document.activeElement).toBe(trigger)
  })

  it('Esc 取消后关闭菜单并把焦点还给触发器', async () => {
    const w = mount(ChatOptionBar, { props: { definition: definition() }, attachTo: document.body })
    const trigger = btn(w, 1).element as HTMLButtonElement
    await btn(w, 1).trigger('click')
    await flushPromises()

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    await flushPromises()

    expect(w.find('.opt-menu').exists()).toBe(false)
    expect(document.activeElement).toBe(trigger)
    expect(hoisted.updateAgent).not.toHaveBeenCalled()
  })

  it('保存期间取消 ⇒ 保存结束仍恢复触发器焦点', async () => {
    let resolve!: () => void
    hoisted.updateAgent.mockImplementationOnce(
      () => new Promise<void>((r) => { resolve = () => r() }),
    )
    const w = mount(ChatOptionBar, { props: { definition: definition(), agentAdr: 's1' }, attachTo: document.body })
    const trigger = btn(w, 1).element as HTMLButtonElement
    await btn(w, 1).trigger('click')
    await flushPromises()
    await w.findAll('.menu-item')[0].trigger('click')
    await flushPromises()
    expect(trigger.disabled).toBe(true)

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    await flushPromises()
    expect(w.find('.opt-menu').exists()).toBe(false)

    resolve()
    await flushPromises()
    expect(trigger.disabled).toBe(false)
    expect(document.activeElement).toBe(trigger)
  })

  it('再次点击触发器取消后也恢复焦点', async () => {
    const w = mount(ChatOptionBar, { props: { definition: definition() }, attachTo: document.body })
    const trigger = btn(w, 1).element as HTMLButtonElement
    await btn(w, 1).trigger('click')
    await flushPromises()
    await btn(w, 1).trigger('click')
    await flushPromises()

    expect(w.find('.opt-menu').exists()).toBe(false)
    expect(document.activeElement).toBe(trigger)
  })

  it('触发器 ArrowDown / ArrowUp 分别打开菜单并聚焦首项 / 末项', async () => {
    const w = mount(ChatOptionBar, { props: { definition: definition() }, attachTo: document.body })
    const trigger = btn(w, 1).element as HTMLButtonElement
    const down = new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true })
    trigger.dispatchEvent(down)
    await flushPromises()

    expect(down.defaultPrevented).toBe(true)
    expect(document.activeElement).toBe(w.findAll('.menu-item')[0].element)

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    await flushPromises()
    const up = new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true, cancelable: true })
    trigger.dispatchEvent(up)
    await flushPromises()

    expect(up.defaultPrevented).toBe(true)
    expect(document.activeElement).toBe(w.findAll('.menu-item')[2].element)
  })
})

describe('ChatOptionBar：失效值（所选条目已不在候选中）', () => {
  // 后端对失效偏好是**回落**（用生效者应答），界面必须标出「已失效」——
  // 静默换模型会让用户以为还在用 A，实际应答的是 B（实测踩过）。
  it('select 当前值不在候选里 ⇒ 按钮带 is-stale 与「已失效」标记', () => {
    const w = mountBar({ values: { beta: 'deleted-model' } })
    expect(btn(w, 1).classes()).toContain('is-stale')
    expect(btn(w, 1).find('.opt-stale').exists()).toBe(true)
  })

  it('值在候选里（或缺省生效）⇒ 不算失效', () => {
    const hit = mountBar({ values: { beta: 'c' } })
    expect(btn(hit, 1).classes()).not.toContain('is-stale')
    expect(btn(hit, 1).find('.opt-stale').exists()).toBe(false)

    const fallback = mountBar()
    expect(btn(fallback, 1).classes()).not.toContain('is-stale')
  })

  it('候选为空 ⇒ 不判失效（那是「暂无可选项」引导的事，不是失效）', () => {
    const w = mountBar({
      values: { beta: 'anything' },
      definition: (() => {
        const def = definition()
        def.sections[0].fields[1].options = []
        return def
      })(),
    })
    expect(btn(w, 1).classes()).not.toContain('is-stale')
  })
})

describe('ChatOptionBar：菜单视口夹取', () => {
  it('靠近视口边缘时限制宽度与高度，并在 resize 后上下翻转', async () => {
    let triggerTop = 20
    const w = mount(ChatOptionBar, { props: { definition: definition() }, attachTo: document.body })
    const trigger = btn(w, 1).element as HTMLElement
    vi.spyOn(window, 'innerWidth', 'get').mockReturnValue(320)
    vi.spyOn(window, 'innerHeight', 'get').mockReturnValue(240)
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      if (this === trigger) return new DOMRect(280, triggerTop, 32, 32)
      if (this.classList.contains('opt-menu')) return new DOMRect(0, 0, 300, 400)
      return new DOMRect(0, 0, 320, 240)
    })
    vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockReturnValue(400)

    await btn(w, 1).trigger('click')
    await flushPromises()
    const menu = w.find('.opt-menu').element as HTMLElement
    expect(menu.style.left).toBe('12px')
    expect(menu.style.top).toBe('60px')
    expect(menu.style.maxHeight).toBe('172px')

    triggerTop = 200
    window.dispatchEvent(new Event('resize'))
    await flushPromises()
    expect(menu.style.left).toBe('12px')
    expect(menu.style.top).toBe('8px')
    expect(menu.style.maxHeight).toBe('184px')
  })
})
