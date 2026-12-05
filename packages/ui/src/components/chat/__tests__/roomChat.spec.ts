import { describe, expect, it } from 'vitest'
import { parseRoomWorkspace, principalName } from '../roomChat'

const PERSON_LOCAL = '@vfs/person/local'
const AGENT_GUEST = '@vfs/agent/guest'
const AGENT_UNKNOWN = '@vfs/agent/unknown'
const membership = { auto_join: false, required: false, removable: true }
const participant = {
  principal: {
    principal_adr: PERSON_LOCAL,
    title: '参与者一',
    avatar_ref: '@vfs/profile/local/avatar.png',
  },
  source_plugin: 'generic',
  description: '描述',
  detail_ref: '@vfs/profile/local/detail',
  membership,
}

const wire = {
  room: {
    room_adr: '@vfs/chat/r1',
    title: '房间一',
    created_at: 1700000000000,
    created_by_principal_adr: PERSON_LOCAL,
  },
  self_principal_adr: PERSON_LOCAL,
  members: [{
    ...participant,
    auto_join: false,
    required: false,
    removable: true,
    progress: {
      status: 'working',
      text: '处理中',
      updated_at: 1700000001,
      detail_ref: '@vfs/progress/local',
    },
  }],
  messages: [
    { id: 'm2', seq: 2, principal: participant.principal, text: '第二条', created_at: 1700000002000 },
    { id: 'm1', seq: 1, principal: participant.principal, text: '第一条', created_at: 1700000001000 },
  ],
  participants: [
    participant,
    {
      ...participant,
      principal: { principal_adr: AGENT_GUEST, title: '参与者二' },
    },
  ],
}

describe('群聊工作区载荷解析', () => {
  it('一次读全：房间 / 成员 / 消息 / 候选都在同一份载荷里', () => {
    const parsed = parseRoomWorkspace(JSON.stringify(wire))
    expect(parsed.room).toMatchObject({ room_adr: '@vfs/chat/r1', title: '房间一' })
    expect(parsed.members[0].progress).toMatchObject({ status: 'working', text: '处理中' })
    expect(parsed.participants.map((p) => p.principal.principal_adr)).toEqual([
      PERSON_LOCAL,
      AGENT_GUEST,
    ])
  })

  it('消息顺序即后端给的顺序（`seq` 升序是后端的口径，前端不重排）', () => {
    const parsed = parseRoomWorkspace(wire)
    // 载荷里 seq 2 排在 seq 1 前面时，前端**原样保留**：排序是后端的事，
    // 重排一次就等于把那条决定搬到前端，两边不一致时界面还会替后端掩盖错误。
    expect(parsed.messages.map((item) => item.id)).toEqual(['m2', 'm1'])
  })

  it('候选缺省按空处理：参与方来源故障时房间仍打得开', () => {
    const withoutCandidates = { ...wire, participants: undefined }
    expect(parseRoomWorkspace(withoutCandidates).participants).toEqual([])
  })

  it('展示名缺省时退回完整主体地址，不出现没有名字的气泡', () => {
    const parsed = parseRoomWorkspace({
      ...wire,
      messages: [{
        id: 'm',
        seq: 1,
        principal: { principal_adr: AGENT_UNKNOWN },
        text: '你好',
        created_at: 1,
      }],
    })
    expect(parsed.messages[0].principal.title).toBe(AGENT_UNKNOWN)
    expect(principalName(parsed.messages[0])).toBe(AGENT_UNKNOWN)
  })

  it('图片只解析引用（地址 + MIME + 大小），字节不随载荷走', () => {
    const parsed = parseRoomWorkspace({
      ...wire,
      messages: [{
        id: 'm1',
        seq: 1,
        principal: participant.principal,
        text: '',
        created_at: 1700000001000,
        images: [{ path: 'attachments/00000000000000000001-0.png', mime: 'image/png', name: '猫.png', size: 42 }],
      }],
    })
    expect(parsed.messages[0].images).toEqual([
      { path: 'attachments/00000000000000000001-0.png', mime: 'image/png', name: '猫.png', size: 42 },
    ])
    // 纯文本消息没有这一段：缺省即「没有图片」，不是载荷坏了
    expect(parseRoomWorkspace(wire).messages[0].images).toEqual([])
  })

  it('self_principal_adr 按完整主体地址读取；缺失或为空直接报协议错误', () => {
    expect(parseRoomWorkspace(wire).self_principal_adr).toBe(PERSON_LOCAL)
    const { self_principal_adr: _drop, ...withoutSelf } = wire
    expect(() => parseRoomWorkspace(withoutSelf)).toThrow('self_principal_adr')
    expect(() => parseRoomWorkspace({ ...wire, self_principal_adr: '' }))
      .toThrow('self_principal_adr 不能为空')
  })

  it('协议形状错误时抛错，不把坏载荷渲染成空房间', () => {
    expect(() => parseRoomWorkspace({ ...wire, messages: [{ id: 'bad' }] })).toThrow('message.seq')
    expect(() => parseRoomWorkspace({ ...wire, members: [{}] })).toThrow('principal')
    expect(() => parseRoomWorkspace('{bad json')).toThrow()
  })
})
