// @vitest-environment happy-dom
/**
 * 智能体头的「变更」抽屉（`agent/changes` → `AgentChangesList`）。
 *
 * 钉的是**装配**，不是排版（排版由 `AgentChangesList.spec.ts` 单独钉）：
 *
 * 1. **读的时刻**：面板关着不读；打开读一次；切智能体作废重读；一轮跑完重读。
 *    变更清单是一次投影（要扫 `artifact.added`），按时间轮询等于把成本乘上秒数。
 * 2. **点行不导航**：渲染器把「相对地址」拼成完整地址后上抛 `open-node`，怎么打开
 *    由页面层决定（三栏父目录 + 选中项）。渲染器里出现 router 就是把导航权搬进了
 *    详情层，正是本判据要防的事。
 * 3. **工作区只留一个抽屉**：读数已移到智能体状态页，聊天工作区只有变更抽屉。
 */
import { describe, expect, it, vi, beforeEach, afterEach } from 'vitest'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'

interface FakeStore {
  activeAdr: string
  activeTitle: string
  activeWorkdir: string
  isActiveWorking: boolean
  loadMessages: ReturnType<typeof vi.fn>
  refreshInbox: ReturnType<typeof vi.fn>
  rename: ReturnType<typeof vi.fn>
}

const hoisted = vi.hoisted(() => ({
  readAgentChanges: vi.fn(),
}))

// 假 store 必须**响应式**：`isActiveWorking` 的轮末重读靠 watch 追。
vi.mock('@/stores/agents', async () => {
  const { reactive } = await import('vue')
  const store = reactive({
    activeAdr: '@vfs/agent/s1',
    activeTitle: '一个智能体',
    activeWorkdir: 'D:/work',
    isActiveWorking: false,
    loadMessages: vi.fn(async () => {}),
    refreshInbox: vi.fn(async () => {}),
    rename: vi.fn(async () => {}),
  })
  return { useAgentsStore: () => store }
})

vi.mock('@/services/agentChanges', () => ({ readAgentChanges: hoisted.readAgentChanges }))
vi.mock('../ModelChatPanel.vue', () => ({
  default: { name: 'ModelChatPanel', template: '<div class="fake-chat" />' },
}))
vi.mock('@/components/adr/AdrActions.vue', () => ({
  default: { name: 'AdrActions', template: '<div class="fake-actions" />' },
}))

import { useAgentsStore } from '@/stores/agents'
import ChatMainPanel from '../agent/ChatMainPanel.vue'
import type { ChangeRow } from '@/services/agentChanges'

const store = useAgentsStore() as unknown as FakeStore

function row(over: Partial<ChangeRow> = {}): ChangeRow {
  return {
    path: 'docs/a.md',
    address: 'workdir/docs/a.md',
    op: 'write',
    label: '写入',
    changes: 1,
    ...over,
  }
}

function ledger(rows: ChangeRow[] = [row()], agentAdr = '@vfs/agent/s1') {
  return { agent_adr: agentAdr, has_wal: true, readable: true, rows }
}

const mounted: VueWrapper[] = []

function mountPanel(): VueWrapper {
  // 变更弹层 Teleport 到 body；测试里就地把 Teleport 还原成普通子节点，
  // 好让断言仍从面板自身出发（不跨到 document.body）。
  const w = mount(ChatMainPanel, { global: { stubs: { Teleport: true } } })
  mounted.push(w)
  return w
}

/** 打开变更抽屉（面板挂载 + 首次读数也要跑完，否则读到的是残留状态） */
async function openChanges(w: VueWrapper) {
  await w.find('button[title="变更"]').trigger('click')
  await flushPromises()
}

beforeEach(() => {
  hoisted.readAgentChanges.mockReset()
  hoisted.readAgentChanges.mockResolvedValue(ledger())
  store.activeAdr = '@vfs/agent/s1'
  store.isActiveWorking = false
  store.loadMessages.mockClear()
  store.refreshInbox.mockClear()
})

afterEach(() => {
  while (mounted.length) mounted.pop()!.unmount()
})

describe('ChatMainPanel：变更抽屉', () => {
  it('关着不读（没有消费方）；打开读一次，行由后端字段直接排版', async () => {
    const w = mountPanel()
    await flushPromises()
    expect(hoisted.readAgentChanges, '面板关着就不该花一次投影').not.toHaveBeenCalled()

    await openChanges(w)

    expect(hoisted.readAgentChanges).toHaveBeenCalledWith('@vfs/agent/s1')
    expect(w.find('.changes-popup .changes-title').text()).toBe('变更')
    expect(w.find('.change-row').text()).toContain('docs/a.md')
    expect(w.find('.change-row').text()).toContain('写入')
  })

  it('★ 点行只上抛后续动作 `reveal`：智能体地址 + 后端给的相对地址，渲染器不导航', async () => {
    const w = mountPanel()
    await flushPromises()
    await openChanges(w)

    await w.find('.change-row').trigger('click')

    expect(w.emitted('effect')?.[0]).toEqual([
      { kind: 'reveal', address: '@vfs/agent/s1/workdir/docs/a.md' },
    ])
  })

  it('切智能体且弹层开着 ⇒ 旧行作废，为新智能体重读', async () => {
    const w = mountPanel()
    await flushPromises()
    await openChanges(w)
    expect(w.find('.change-row').text()).toContain('docs/a.md')

    hoisted.readAgentChanges.mockResolvedValue(ledger([row({ path: 'src/b.rs', address: 'workdir/src/b.rs' })], 's2'))
    store.activeAdr = '@vfs/agent/s2'
    await flushPromises()

    expect(hoisted.readAgentChanges).toHaveBeenLastCalledWith('@vfs/agent/s2')
    const text = w.find('.changes-list').text()
    expect(text).toContain('src/b.rs')
    expect(text, '旧智能体的行不能留在新智能体的弹层里').not.toContain('docs/a.md')
  })

  it('变更是一种弹出页；读数已移到智能体状态页，不再叠第二层', async () => {
    const w = mountPanel()
    await flushPromises()
    await openChanges(w)
    expect(w.findAll('.changes-popup')).toHaveLength(1)
    expect(w.find('.changes-title').text()).toBe('变更')
    expect(w.find('button[title="读数"]').exists()).toBe(false)
  })

  it('一轮跑完（working → 不 working）重读；开始跑的时候不读', async () => {
    const w = mountPanel()
    await flushPromises()
    await openChanges(w)
    expect(hoisted.readAgentChanges).toHaveBeenCalledTimes(1)

    store.isActiveWorking = true
    await flushPromises()
    expect(hoisted.readAgentChanges).toHaveBeenCalledTimes(1)

    store.isActiveWorking = false
    await flushPromises()
    expect(hoisted.readAgentChanges).toHaveBeenCalledTimes(2)
  })
})
