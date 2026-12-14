// @vitest-environment happy-dom
/**
 * Agent —— 选中智能体时把**完整地址**原样交给 store
 *
 * 智能体在前端的身份就是完整地址。子智能体
 * （`<挂载目录>/<父智能体>/subagent/<子>`）的 `ext` 也是 `agent`，地址比普通
 * 智能体多嵌两段——它仍然是后端的一个独立智能体，地址原样使用即可。前端不截取
 * 末段、不重新拼「空间 + id」，也不解析地址内部结构。
 *
 * 节点自述一并交给 store：面板要的 workdir / 标题 / 运行态都在清单项上，而
 * 子智能体不在清单里。
 */
import { describe, expect, it, vi, beforeEach } from 'vitest'
import { flushPromises, shallowMount } from '@vue/test-utils'

const mocks = vi.hoisted(() => ({
  selectAgent: vi.fn(async () => {}),
}))

vi.mock('@/stores/agents', () => ({
  useAgentsStore: () => ({ selectAgent: mocks.selectAgent }),
}))

import Agent from '../Agent.vue'
import type { AdrItem } from '@/schemas/adr'

const MOUNT = '@vfs/agent'

function agentItem(path: string, over: Partial<AdrItem> = {}): AdrItem {
  return {
    path,
    name: path.split('/').pop() ?? path,
    title: '一段智能体',
    kind: 'agent',
    status: 'active',
    access: 'rw',
    ext: 'agent',
    ...over,
  }
}

function mountWith(node: AdrItem) {
  return shallowMount(Agent, { props: { node } })
}

describe('Agent：选中智能体时原样传递完整地址', () => {
  beforeEach(() => {
    mocks.selectAgent.mockClear()
  })

  it('普通智能体：完整地址原样交给 store', async () => {
    const node = agentItem(`${MOUNT}/s1`)
    mountWith(node)
    await flushPromises()

    expect(mocks.selectAgent).toHaveBeenCalledWith(`${MOUNT}/s1`, node)
  })

  it('子智能体：多嵌两段的完整地址也原样交给 store（不截段重拼）', async () => {
    const node = agentItem(`${MOUNT}/p1/subagent/s2`)
    mountWith(node)
    await flushPromises()

    expect(mocks.selectAgent).toHaveBeenCalledWith(`${MOUNT}/p1/subagent/s2`, node)
  })

  it('子智能体空间里的子智能体：完整地址原样交给 store', async () => {
    const agentMount = '@vfs/subagent/a1/agent'
    const node = agentItem(`${agentMount}/p1/subagent/s2`)
    mountWith(node)
    await flushPromises()

    expect(mocks.selectAgent).toHaveBeenCalledWith(`${agentMount}/p1/subagent/s2`, node)
  })

  it('连点两项：每次选中都按当时的完整地址交给 store', async () => {
    const first = agentItem(`${MOUNT}/s1`)
    const wrapper = mountWith(first)
    await flushPromises()
    await wrapper.setProps({ node: agentItem(`${MOUNT}/s2`) })
    await flushPromises()

    expect(mocks.selectAgent).toHaveBeenCalledTimes(2)
    expect(mocks.selectAgent).toHaveBeenLastCalledWith(
      `${MOUNT}/s2`,
      expect.objectContaining({ path: `${MOUNT}/s2` }),
    )
  })
})

/**
 * 动作契约：`ChatMainPanel` 的 `action` 载荷是**动作对象**（`AdrActions` 的
 * `run`），页面层要的是**动作 id + 声明载荷**。这一跳曾是静默丢动作的地方——
 * 动作对象被直接送到后端，后端读不到动作标识，用户看到「动作标识不能为空」。
 */
describe('Agent：动作契约（对象 → id + 载荷）', () => {
  beforeEach(() => {
    mocks.selectAgent.mockClear()
  })

  function panelOf(wrapper: ReturnType<typeof mountWith>) {
    return wrapper.findComponent({ name: 'ChatMainPanel' })
  }

  it('delete 也按统一动作契约上抛（执行与确认归页面机制）', async () => {
    const w = mountWith(agentItem(`${MOUNT}/s1`))
    await flushPromises()
    panelOf(w).vm.$emit('action', { id: 'delete', label: '删除' })
    expect(w.emitted('action')?.[0]).toEqual(['delete', undefined])
  })

  it('open-container 带声明载荷上抛（是否纯前端由定义里的 execute 决定）', async () => {
    const w = mountWith(agentItem(`${MOUNT}/s1`))
    await flushPromises()
    panelOf(w).vm.$emit('action', { id: 'open-container', payload: { kind: 'agent' } })
    expect(w.emitted('action')?.[0]).toEqual(['open-container', { kind: 'agent' }])
  })
})
