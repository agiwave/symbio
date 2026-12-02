// @vitest-environment happy-dom
/**
 * AgentChatPanel —— 智能体对话工作区（`ext = agent` 渲染器的呈现主体）
 *
 * 这里钉住的是「与群聊 / 会话同构」的那几条行为约定：一次读全、变更即重读、
 * 发送失败保留草稿、只读不给输入面、动作只上抛 `(id, payload)`、节点流交给
 * `MessageNode` 渲染（面板不做 if 链）。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'

const hoisted = vi.hoisted(() => ({
  readVdfs: vi.fn(),
  runVdfsAction: vi.fn(),
  subscribeVdfsChanged: vi.fn(),
  unsubscribe: vi.fn(),
  showToast: vi.fn(),
  changeHandler: null as null | (() => void),
  resyncHandler: null as null | (() => void),
}))

vi.mock('@/services/vdfs', () => ({
  readVdfs: hoisted.readVdfs,
  runVdfsAction: hoisted.runVdfsAction,
}))
vi.mock('@/services/eventBus', () => ({ subscribeVdfsChanged: hoisted.subscribeVdfsChanged }))
vi.mock('@/composables/useToast', () => ({
  useToast: () => ({ showToast: hoisted.showToast }),
}))
// 节点流由 `MessageNode` 渲染（wire 五值分派在它内部）；这里只钉「面板把节点
// 原样交给它」，不测 MessageNode 自己的分派（那里有自己的 spec）。
vi.mock('@/components/MessageNode.vue', () => ({
  default: { props: ['node'], template: '<div class="mn-stub" :data-id="node.id">{{ node.id }}</div>' },
}))

import AgentChatPanel from '../AgentChatPanel.vue'
import ChatInputArea from '../ChatInputArea.vue'
import type { VdfsItem } from '@/schemas/vdfs'

const me = { kind: 'person', id: 'user', title: '我' }
const agent = { kind: 'agent', id: 'agents/assistant', title: '助手' }

const workspace = {
  agent: { id: 'assistant', name: '助手', description: '默认协同智能体', enabled: true, auto_reply: true },
  self_id: 'user',
  messages: [
    {
      id: 'user-1',
      type: 'body',
      principal: me,
      content: { text: '你好' },
      status: 'completed',
    },
    {
      id: 'answer-1',
      type: 'body',
      principal: agent,
      content: { text: '这是我的回答' },
      status: 'completed',
    },
  ],
  status: 'active',
  activity: '已回复',
  updated_at: 1764553200000,
}

const agentItem = {
  path: '@vfs/agent/assistant',
  name: 'assistant',
  title: '助手',
  kind: 'file',
  status: 'active',
  access: 'rw',
  ext: 'agent',
} as unknown as VdfsItem

let wrapper: VueWrapper | null = null

async function bench(props: Record<string, unknown> = {}) {
  wrapper = mount(AgentChatPanel, { props: { node: agentItem, ...props } })
  await flushPromises()
  return wrapper
}

beforeEach(() => {
  hoisted.changeHandler = null
  hoisted.resyncHandler = null
  hoisted.unsubscribe.mockReset()
  hoisted.subscribeVdfsChanged.mockReset()
  hoisted.subscribeVdfsChanged.mockImplementation((_scope, change, resync) => {
    hoisted.changeHandler = change
    hoisted.resyncHandler = resync
    return hoisted.unsubscribe
  })
  hoisted.readVdfs.mockReset()
  hoisted.readVdfs.mockImplementation(async (_reason: string, path: string) =>
    path === '@vfs/agent/assistant'
      ? { text: JSON.stringify(workspace), binary: false, size: 1 }
      : null,
  )
  hoisted.runVdfsAction.mockReset()
  hoisted.runVdfsAction.mockResolvedValue({ ok: true, action: 'send', message: '' })
  hoisted.showToast.mockReset()
})

afterEach(() => {
  wrapper?.unmount()
  wrapper = null
})

describe('AgentChatPanel 读取与呈现', () => {
  it('按条目地址读一次（一份载荷铺满面板），节点流原样交给 MessageNode', async () => {
    const w = await bench()
    expect(hoisted.readVdfs).toHaveBeenCalledWith(expect.anything(), '@vfs/agent/assistant')
    expect(w.get('.agent-name').text()).toBe('助手')
    expect(w.findAll('.mn-stub').map((n) => n.attributes('data-id'))).toEqual([
      'user-1',
      'answer-1',
    ])
  })

  it('自己（用户）的发言靠右（判据是后端给的 self_id，与群聊同一格）', async () => {
    const w = await bench()
    const entries = w.findAll('.agent-node')
    expect(entries).toHaveLength(2)
    expect(entries[0].classes()).toContain('is-self')
    expect(entries[1].classes()).not.toContain('is-self')
  })

  it('运行中给一条提示（状态是后端给的，前端不猜「它是不是在跑」）', async () => {
    hoisted.readVdfs.mockResolvedValue({
      text: JSON.stringify({ ...workspace, status: 'working', activity: '正在思考' }),
      binary: false,
      size: 1,
    })
    const w = await bench()
    expect(w.get('.working-hint').text()).toContain('正在处理')
    expect(w.get('.agent-status').text()).toContain('处理中')
  })

  it('停用的智能体读作「已停用」，输入面让位给说明文案', async () => {
    hoisted.readVdfs.mockResolvedValue({
      text: JSON.stringify({
        ...workspace,
        // 停用态来自定义本身（enabled = false）：status 是它的投影，两处一致
        status: 'disabled',
        agent: { ...workspace.agent, enabled: false },
      }),
      binary: false,
      size: 1,
    })
    const w = await bench()
    expect(w.get('.agent-status').text()).toContain('已停用')
    expect(w.find('textarea').exists()).toBe(false)
    expect(w.get('.composer-readonly').text()).toContain('已停用')
  })

  it('订阅条目地址的变更：智能体的流式正文不必刷新页面', async () => {
    const w = await bench()
    expect(hoisted.subscribeVdfsChanged).toHaveBeenCalledWith(
      { prefix: '@vfs/agent/assistant' },
      expect.any(Function),
      expect.any(Function),
    )
    const next = {
      ...workspace,
      messages: [
        ...workspace.messages,
        { id: 'answer-2', type: 'body', principal: agent, content: { text: '第二条' }, status: 'completed' },
      ],
    }
    hoisted.readVdfs.mockResolvedValue({ text: JSON.stringify(next), binary: false, size: 1 })
    hoisted.changeHandler?.()
    await new Promise((resolve) => setTimeout(resolve, 160))
    await flushPromises()
    expect(w.findAll('.mn-stub').map((n) => n.attributes('data-id'))).toEqual([
      'user-1',
      'answer-1',
      'answer-2',
    ])
  })

  it('读取失败给出原因与重试，而不是空面板', async () => {
    hoisted.readVdfs.mockResolvedValue(null)
    const w = await bench()
    expect(w.get('.load-error-title').text()).toBe('加载对话失败')
    hoisted.readVdfs.mockImplementation(async () => ({
      text: JSON.stringify(workspace),
      binary: false,
      size: 1,
    }))
    await w.get('.load-error-btn').trigger('click')
    await flushPromises()
    expect(w.find('.load-error').exists()).toBe(false)
    expect(w.findAll('.mn-stub')).toHaveLength(2)
  })
})

describe('AgentChatPanel 发送', () => {
  it('发送走条目地址的 send 动作，成功后清空草稿并重读', async () => {
    const w = await bench()
    await w.get('textarea').setValue('帮我看看这段日志')
    await w.get('textarea').trigger('keydown', { key: 'Enter' })
    await flushPromises()

    expect(hoisted.runVdfsAction).toHaveBeenCalledWith('@vfs/agent/assistant', 'send', {
      text: '帮我看看这段日志',
      images: [],
    })
    expect((w.get('textarea').element as HTMLTextAreaElement).value).toBe('')
    expect(hoisted.readVdfs).toHaveBeenCalledTimes(2)
  })

  it('处理中再点发送键是「停止」，走 abort 而不是再发一条', async () => {
    hoisted.readVdfs.mockResolvedValue({
      text: JSON.stringify({ ...workspace, status: 'working', activity: '正在思考' }),
      binary: false,
      size: 1,
    })
    const w = await bench()
    await w.get('textarea').setValue('这条不应该被发出')
    // 运行中 Enter 是换行（输入区自己的口径），停止键才是中止入口
    await w.get('button[aria-label="停止"]').trigger('click')
    await flushPromises()

    expect(hoisted.runVdfsAction).toHaveBeenCalledWith('@vfs/agent/assistant', 'abort')
    expect(hoisted.runVdfsAction).not.toHaveBeenCalledWith(
      '@vfs/agent/assistant',
      'send',
      expect.anything(),
    )
  })

  it('发送图片：与群聊同一个输入区，图片随 send 一起走', async () => {
    const w = await bench()
    w.findComponent(ChatInputArea).vm.$emit('update:attachedImages', [
      { base64: 'QUJD', mimeType: 'image/png', fileName: '猫.png' },
    ])
    await w.get('textarea').setValue('看这张')
    await w.get('textarea').trigger('keydown', { key: 'Enter' })
    await flushPromises()

    expect(hoisted.runVdfsAction).toHaveBeenCalledWith('@vfs/agent/assistant', 'send', {
      text: '看这张',
      images: [{ mime: 'image/png', b64: 'QUJD', name: '猫.png' }],
    })
  })

  it('发送失败保留草稿：不能让用户重打一遍', async () => {
    hoisted.runVdfsAction.mockResolvedValue({
      ok: false,
      action: 'send',
      message: '智能体已停用，启用后才能对话',
    })
    const w = await bench()
    await w.get('textarea').setValue('这条发不出去')
    await w.get('textarea').trigger('keydown', { key: 'Enter' })
    await flushPromises()

    expect(hoisted.showToast).toHaveBeenCalledWith('error', '智能体已停用，启用后才能对话')
    expect((w.get('textarea').element as HTMLTextAreaElement).value).toBe('这条发不出去')
  })

  it('用户消息里的图按引用读一次，缓存成 data URL', async () => {
    const withImage = {
      ...workspace,
      messages: [
        {
          ...workspace.messages[0],
          content: { text: '' },
          meta: {
            images: [
              {
                path: 'attachments/00000001-0.png',
                mime: 'image/png',
                name: '猫.png',
                size: 3,
              },
            ],
          },
        },
      ],
    }
    hoisted.readVdfs.mockImplementation(async (_reason: string, path: string) => {
      if (path === '@vfs/agent/assistant') {
        return { text: JSON.stringify(withImage), binary: false, size: 1 }
      }
      if (path === '@vfs/agent/assistant/attachments/00000001-0.png') {
        return { b64: 'QUJD', binary: true, size: 3, mime: 'image/png' }
      }
      return null
    })
    const w = await bench()
    await flushPromises()

    const image = w.get('.node-image')
    expect(image.attributes('src')).toBe('data:image/png;base64,QUJD')
    expect(image.attributes('alt')).toBe('猫.png')
    expect(
      hoisted.readVdfs.mock.calls.filter((call) => String(call[1]).includes('/attachments/')),
    ).toHaveLength(1)
  })
})

describe('AgentChatPanel 动作与只读', () => {
  it('动作区只上抛 (id, payload)：执行与后续动作不归渲染器管', async () => {
    const actions = [
      { id: 'configure', label: '配置', style: 'icon', icon: 'settings' },
    ]
    const w = await bench({ actions })
    const button = w.findAll('.header-actions button')[0]
    await button.trigger('click')
    expect(w.emitted('action')?.[0]).toEqual(['configure', undefined])
  })

  it('只读条目：不给输入面，动作区交给投影层收窄', async () => {
    const w = await bench({ readOnly: true })
    expect(w.find('textarea').exists()).toBe(false)
    expect(w.get('.composer-readonly').text()).toContain('只读')
  })
})
