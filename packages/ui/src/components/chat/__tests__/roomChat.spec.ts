import { describe, expect, it } from 'vitest'
import {
  chatMemberDetailRef,
  parseChatIndex,
  parseChatProfile,
  parseChatRoom,
  sortChatMessages,
} from '../roomChat'

const principal = { id: 'p1', title: '参与者一', avatar_ref: '@vfs/profile/p1/avatar.png' }
const membership = { auto_join: false, required: false, removable: true }
const participant = {
  principal,
  source_plugin: 'generic',
  description: '描述',
  detail_ref: '@vfs/profile/p1/detail',
  membership,
}

const indexWire = {
  rooms: [{
    id: 'r1',
    title: '房间一',
    created_at: 1700000000,
    created_by: 'p1',
    message_count: 2,
    last_message: '第二条',
    last_seq: 2,
  }],
  participants: [participant],
}

const roomWire = {
  room: { id: 'r1', title: '房间一', created_at: 1700000000, created_by: 'p1' },
  members: [{
    ...participant,
    auto_join: false,
    required: false,
    removable: true,
    progress: {
      status: 'working',
      text: '处理中',
      updated_at: 1700000001,
      detail_ref: '@vfs/progress/p1',
    },
  }],
  messages: [
    { id: 'm2', seq: 2, principal, text: '第二条', created_at: 1700000002 },
    { id: 'm1', seq: 1, principal, text: '第一条', created_at: 1700000001 },
  ],
}

describe('群聊协议解析', () => {
  it('从 VDFS 文本解析根快照并保留成员协议字段', () => {
    const parsed = parseChatIndex(JSON.stringify(indexWire))
    expect(parsed.rooms[0]).toMatchObject({ id: 'r1', message_count: 2, last_seq: 2 })
    expect(parsed.participants[0]).toEqual(participant)
  })

  it('解析房间快照，消息按 seq 排序且同号保持稳定', () => {
    const parsed = parseChatRoom(roomWire)
    expect(parsed.members[0].progress).toMatchObject({ status: 'working', text: '处理中' })
    expect(sortChatMessages(parsed.messages).map((item) => item.id)).toEqual(['m1', 'm2'])
    expect(sortChatMessages([parsed.messages[0], parsed.messages[1]]).map((item) => item.seq)).toEqual([1, 2])

    const sameSeq = sortChatMessages([
      { ...parsed.messages[0], id: 'b', seq: 1 },
      { ...parsed.messages[0], id: 'a', seq: 1 },
    ])
    expect(sameSeq.map((item) => item.id)).toEqual(['b', 'a'])
  })

  it('个人资料只解析 name/bio', () => {
    expect(parseChatProfile('{"name":"我","bio":"签名"}')).toEqual({ name: '我', bio: '签名' })
  })

  it('协议形状错误时抛错，不把坏快照渲染成空房间', () => {
    expect(() => parseChatIndex({ rooms: [], participants: [{}] })).toThrow('principal')
    expect(() => parseChatRoom({ ...roomWire, messages: [{ id: 'bad' }] })).toThrow('message.seq')
    expect(() => parseChatProfile('{bad json')).toThrow()
  })
})

describe('成员详情地址', () => {
  it('progress.detail_ref 优先，缺省时回退 member.detail_ref', () => {
    const member = parseChatRoom(roomWire).members[0]
    expect(chatMemberDetailRef(member)).toBe('@vfs/progress/p1')
    expect(chatMemberDetailRef({ ...member, progress: { ...member.progress!, detail_ref: null } })).toBe('@vfs/profile/p1/detail')
    expect(chatMemberDetailRef({ ...member, progress: null, detail_ref: null })).toBeUndefined()
  })

  it('根清单参与者使用自身 detail_ref', () => {
    expect(chatMemberDetailRef(participant)).toBe('@vfs/profile/p1/detail')
  })
})
