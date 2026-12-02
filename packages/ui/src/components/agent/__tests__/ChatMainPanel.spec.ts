// @vitest-environment happy-dom
/**
 * ChatMainPanel —— 没有工作目录不再拦住会话
 *
 * 工作目录只决定文件工具的作用范围，不是会话能否打开的前置条件。无论会话在不在
 * 本空间清单里（子会话住在父会话内部的 `subagent` 下），只要详情已加载，就照常
 * 给转写与输入区；否则没有工具区的智能体点开只有「请选择目录」，对话看不到。
 */
import { describe, expect, it, vi, beforeEach } from 'vitest'
import { flushPromises, shallowMount } from '@vue/test-utils'

const mocks = vi.hoisted(() => ({
  store: {
    activeId: 's2',
    activeAddr: '@vfs/agent/s2',
    activeTitle: '子智能体 · 检索资料',
    activeWorkdir: undefined as string | undefined,
    activeAgentListed: false,
    isActiveWorking: false,
    loadMessages: vi.fn(async () => []),
    refreshInbox: vi.fn(async () => {}),
    rename: vi.fn(async () => {}),
  },
}))

vi.mock('@/stores/agents', () => ({ useAgentsStore: () => mocks.store }))
vi.mock('@/services/agentStats', () => ({ readAgentStats: vi.fn(async () => null) }))
vi.mock('@/services/agentChanges', () => ({ readAgentChanges: vi.fn(async () => null) }))

import ChatMainPanel from '../ChatMainPanel.vue'

/** 以最小成本判断「哪一块面板被渲染了」：shallowMount 的桩带组件名 */
function mountPanel() {
  return shallowMount(ChatMainPanel, { props: {} })
}

describe('ChatMainPanel：没有工作目录时的分支', () => {
  beforeEach(() => {
    mocks.store.activeWorkdir = undefined
    mocks.store.activeAgentListed = false
    mocks.store.loadMessages.mockClear()
    mocks.store.loadMessages.mockImplementation(async () => [])
  })

  it('不在清单里的会话（子会话）：直接给转写面板', async () => {
    const w = mountPanel()
    await flushPromises()

    expect(w.html()).toContain('model-chat-panel-stub')
    expect(w.html()).not.toContain('empty-workdir-state-stub')
  })

  it('清单里的会话没有工作目录：也照常打开对话，不再弹选目录引导', async () => {
    mocks.store.activeAgentListed = true
    const w = mountPanel()
    await flushPromises()

    expect(w.html()).toContain('model-chat-panel-stub')
    expect(w.html(), '没有工具区也是正常会话').not.toContain('empty-workdir-state-stub')
  })

  it('有工作目录的会话：与「在不在清单里」无关，照常给转写面板', async () => {
    mocks.store.activeAgentListed = true
    mocks.store.activeWorkdir = 'D:/work/a'
    const w = mountPanel()
    await flushPromises()

    expect(w.html()).toContain('model-chat-panel-stub')
    expect(w.html()).not.toContain('empty-workdir-state-stub')
  })
})
