// @vitest-environment happy-dom
/**
 * 工作区不再承载读数与内联重命名。
 *
 * 这两件事都迁到了智能体自己的 VDFS 详情页：
 * - 名称 → `<aid>/definition`（通用表单，`ext = form`）；
 * - 上下文水位 / 用量 → `<aid>/status`（通用读数面板，`ext = reading`）。
 *
 * 本测试只钉工作区的「没有」：只要有人把哪一块挂回来，这里就红。
 */
import { describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'

vi.mock('@/stores/agents', async () => {
  const { reactive } = await import('vue')
  return {
    useAgentsStore: () =>
      reactive({
        activeAdr: '@vfs/agent/s1',
        activeTitle: '一个智能体',
        activeWorkdir: 'D:/work',
        isActiveWorking: false,
        loadMessages: vi.fn(async () => {}),
        refreshInbox: vi.fn(async () => {}),
        rename: vi.fn(async () => {}),
      }),
  }
})
vi.mock('../ModelChatPanel.vue', () => ({
  default: { name: 'ModelChatPanel', template: '<div class="fake-chat" />' },
}))
vi.mock('@/components/adr/AdrActions.vue', () => ({
  default: { name: 'AdrActions', template: '<div class="fake-actions" />' },
}))

import ChatMainPanel from '../agent/ChatMainPanel.vue'

describe('ChatMainPanel：读数与改名都不在工作区', () => {
  it('标题栏没有用量格、没有内联重命名输入框', async () => {
    const w = mount(ChatMainPanel)
    await flushPromises()
    expect(w.find('.chat-header .reading-meter').exists()).toBe(false)
    expect(w.find('.rename-input').exists()).toBe(false)
    expect(w.find('button[aria-label="重命名"]').exists()).toBe(false)
    w.unmount()
  })
})
