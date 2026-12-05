import { describe, expect, it } from 'vitest'
import { conversationImagesOf, nodeTextOf, parseAgentWorkspace } from '../agentChat'

const wire = {
  agent: {
    id: 'assistant',
    name: '助手',
    description: '默认协同智能体',
    enabled: true,
    auto_reply: true,
  },
  self_principal_adr: '@vfs/person/local',
  messages: [
    {
      id: 'user-1',
      type: 'body',
      principal: { kind: 'person', principal_adr: '@vfs/person/local', title: '我' },
      content: { text: '你好' },
      status: 'completed',
      meta: {
        images: [
          { path: 'attachments/00000001-0.png', mime: 'image/png', name: '截图.png', size: 128 },
        ],
      },
    },
    {
      id: 'request-c1',
      type: 'skeleton',
      principal: { kind: 'agent', principal_adr: '@vfs/agent/assistant', title: '助手' },
      content: { text: '@read_file {}' },
      tool_call_id: 'c1',
      status: 'completed',
      meta: { style_tag: 'tool', tool_name: 'read_file' },
    },
    {
      id: 'result-c1',
      parent_id: 'request-c1',
      type: 'body',
      principal: { kind: 'tool', principal_adr: '@vfs/legacy/read_file', title: 'read_file' },
      content: { text: '文件内容' },
      tool_call_id: 'c1',
      status: 'completed',
    },
    {
      id: 'answer-1',
      type: 'body',
      principal: { kind: 'agent', principal_adr: '@vfs/agent/assistant', title: '助手' },
      content: { text: '这是我的回答' },
      status: 'completed',
    },
  ],
  status: 'active',
  activity: '已回复',
  updated_at: 1764553200000,
}

describe('智能体对话工作区载荷解析', () => {
  it('一次读全：智能体 / 节点流 / 运行态都在同一份载荷里', () => {
    const parsed = parseAgentWorkspace(JSON.stringify(wire))
    expect(parsed.agent).toMatchObject({ id: 'assistant', name: '助手' })
    expect(parsed.self_principal_adr).toBe('@vfs/person/local')
    expect(parsed.messages.map((node) => node.id)).toEqual([
      'user-1',
      'request-c1',
      'result-c1',
      'answer-1',
    ])
    expect(parsed.status).toBe('active')
    expect(parsed.activity).toBe('已回复')
    expect(parsed.updated_at).toBe(1764553200000)
  })

  it('节点流顺序即后端给的顺序（序号升序是后端的口径，前端不重排）', () => {
    const shuffled = { ...wire, messages: [wire.messages[2], wire.messages[0]] }
    expect(parseAgentWorkspace(shuffled).messages.map((node) => node.id)).toEqual([
      'result-c1',
      'user-1',
    ])
  })

  it('消息与动态可缺省，但 self_principal_adr 必填且必须是完整地址', () => {
    const parsed = parseAgentWorkspace({
      agent: { id: 'a', name: 'A', enabled: true, auto_reply: false },
      self_principal_adr: '@vfs/person/local',
      status: 'active',
    })
    expect(parsed.messages).toEqual([])
    expect(parsed.activity).toBe('')
    expect(parsed.updated_at).toBeUndefined()
    expect(() => parseAgentWorkspace({ ...wire, self_principal_adr: '' }))
      .toThrow('self_principal_adr 不能为空')
    const { self_principal_adr: _drop, ...withoutSelf } = wire
    expect(() => parseAgentWorkspace(withoutSelf)).toThrow('self_principal_adr')
  })

  it('图片取值口唯一：只认 `meta.images`，没有就给空数组', () => {
    const parsed = parseAgentWorkspace(JSON.stringify(wire))
    expect(conversationImagesOf(parsed.messages[0])).toEqual([
      { path: 'attachments/00000001-0.png', mime: 'image/png', name: '截图.png', size: 128 },
    ])
    expect(conversationImagesOf(parsed.messages[1])).toEqual([])
    expect(conversationImagesOf(parsed.messages[3])).toEqual([])
  })

  it('正文文本从 MessageContent 取值（纯文本与分段两种形状都能读出文字）', () => {
    const parsed = parseAgentWorkspace(JSON.stringify(wire))
    expect(nodeTextOf(parsed.messages[0])).toBe('你好')
    const partsNode = parseAgentWorkspace({
      ...wire,
      messages: [{ ...wire.messages[3], content: { parts: [{ type: 'text', text: '分段' }] } }],
    }).messages[0]
    expect(nodeTextOf(partsNode)).toBe('分段')
  })
})
