// @vitest-environment happy-dom
/**
 * Agent —— 选中会话时的**地址重落**（子会话必须能被打开）
 *
 * 会话在前端的身份是「空间 + id」。子会话
 * （`<挂载目录>/<父会话>/subagent/<子>`）的 `ext` 也是 `agent`，但地址比普通
 * 会话多嵌两段：原样交给 store，`parseVdfsAgentAddr` 会把 `<父会话>/subagent`
 * 当成空间，后续清单 / 转写 / 收件箱 / 工作目录全部按这个假空间拼，得到一串
 * 「会话内部不存在该路径」「该路径不可写入」——用户看到的就是**子会话窗口打不开、
 * 没有内容**。
 *
 * 而它在后端是独立会话（凭自身 id 直取），与父会话同处一个空间。因此这里只做
 * 一件事：把地址重新落到 `<挂载目录>/<子>`，并把节点自述一起交给 store（面板要
 * 的 workdir / 标题 / 运行态都在清单项上，而它不在清单里）。
 */
import { describe, expect, it, vi, beforeEach } from 'vitest'
import { flushPromises, shallowMount } from '@vue/test-utils'

const mocks = vi.hoisted(() => ({
  selectAgent: vi.fn(async () => {}),
  agentSpaceOf: vi.fn(),
}))

vi.mock('@/stores/agents', () => ({
  useAgentsStore: () => ({ selectAgent: mocks.selectAgent }),
}))
vi.mock('@/services/vdfsScheme', () => ({ agentSpaceOf: mocks.agentSpaceOf }))

import Agent from '../Agent.vue'
import type { VdfsItem } from '@/schemas/vdfs'

const MOUNT = '@vfs/agent'

function agentItem(path: string, over: Partial<VdfsItem> = {}): VdfsItem {
  return {
    path,
    name: path.split('/').pop() ?? path,
    title: '一段会话',
    kind: 'agent',
    status: 'active',
    access: 'rw',
    ext: 'agent',
    ...over,
  }
}

function mountWith(node: VdfsItem) {
  return shallowMount(Agent, { props: { node } })
}

describe('Agent：选中会话时的地址重落', () => {
  beforeEach(() => {
    mocks.selectAgent.mockClear()
    mocks.agentSpaceOf.mockReset()
  })

  it('普通会话：父目录就是空间，地址逐字节不变', async () => {
    mocks.agentSpaceOf.mockResolvedValue(MOUNT)

    const node = agentItem(`${MOUNT}/s1`)
    mountWith(node)
    await flushPromises()

    expect(mocks.selectAgent).toHaveBeenCalledWith(`${MOUNT}/s1`, node)
  })

  it('子会话：重新落到 `<挂载目录>/<子>`（不把 `subagent` 当成空间）', async () => {
    mocks.agentSpaceOf.mockResolvedValue(MOUNT)

    const node = agentItem(`${MOUNT}/p1/subagent/s2`)
    mountWith(node)
    await flushPromises()

    // 决定性的一条：id 仍是 s2，空间仍是 `@vfs/agent`
    expect(mocks.selectAgent).toHaveBeenCalledWith(`${MOUNT}/s2`, node)
  })

  it('子智能体空间里的子会话：落在那个空间，而不是根空间', async () => {
    const agentMount = '@vfs/subagent/a1/agent'
    mocks.agentSpaceOf.mockResolvedValue(agentMount)

    const node = agentItem(`${agentMount}/p1/subagent/s2`)
    mountWith(node)
    await flushPromises()

    expect(mocks.selectAgent).toHaveBeenCalledWith(`${agentMount}/s2`, node)
  })

  it('空间认不出来（自述读不到）⇒ 原样交给 store，不否决', async () => {
    mocks.agentSpaceOf.mockResolvedValue(null)

    const node = agentItem(`${MOUNT}/s1`)
    mountWith(node)
    await flushPromises()

    expect(mocks.selectAgent).toHaveBeenCalledWith(`${MOUNT}/s1`, node)
  })

  it('连点两项：先发起的回执不得覆盖后选中的那一项', async () => {
    let release!: (v: string) => void
    mocks.agentSpaceOf
      .mockImplementationOnce(() => new Promise<string>((r) => (release = r)))
      .mockResolvedValueOnce(MOUNT)

    const first = agentItem(`${MOUNT}/s1`)
    const wrapper = mountWith(first)
    // 换选中（第二次解析立刻回来）
    await wrapper.setProps({ node: agentItem(`${MOUNT}/s2`) })
    await flushPromises()
    release(MOUNT)
    await flushPromises()

    // 只有后选中那一项被交给 store
    expect(mocks.selectAgent).toHaveBeenCalledTimes(1)
    expect(mocks.selectAgent).toHaveBeenCalledWith(`${MOUNT}/s2`, expect.objectContaining({ path: `${MOUNT}/s2` }))
  })
})

/**
 * 动作契约：`ChatMainPanel` 的 `action` 载荷是**动作对象**（`VdfsActions` 的
 * `run`），页面层要的是**动作 id + 声明载荷**。这一跳曾是静默丢动作的地方——
 * 动作对象被直接送到后端，后端读不到动作标识，用户看到「动作标识不能为空」。
 */
describe('Agent：动作契约（对象 → id + 载荷）', () => {
  beforeEach(() => {
    mocks.selectAgent.mockClear()
    mocks.agentSpaceOf.mockReset()
    mocks.agentSpaceOf.mockResolvedValue(MOUNT)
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
