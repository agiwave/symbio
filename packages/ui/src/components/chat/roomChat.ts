/** 群聊页附近的协议类型与纯解析函数；不进入 schemas/registry 业务登记面。 */

export type ChatTimestamp = number | string

export interface ChatPrincipal {
  id: string
  title: string
  avatar_ref?: string | null
}

export interface ChatMembership {
  auto_join: boolean
  required: boolean
  removable: boolean
}

export interface ChatParticipant {
  principal: ChatPrincipal
  source_plugin: string
  description?: string
  detail_ref?: string | null
  membership: ChatMembership
}

export interface ChatRoomSummary {
  id: string
  title: string
  created_at: ChatTimestamp
  created_by: string
  message_count: number
  last_message?: string | null
  last_seq?: number | null
}

export interface ChatIndex {
  rooms: ChatRoomSummary[]
  participants: ChatParticipant[]
}

export interface ChatMemberProgress {
  status: string
  text?: string
  updated_at: ChatTimestamp
  detail_ref?: string | null
}

export interface ChatMember {
  principal: ChatPrincipal
  source_plugin: string
  description?: string
  detail_ref?: string | null
  auto_join: boolean
  required: boolean
  removable: boolean
  progress?: ChatMemberProgress | null
}

export interface ChatMessage {
  id: string
  seq: number
  principal: ChatPrincipal
  text: string
  created_at: ChatTimestamp
}

export interface ChatRoom {
  id: string
  title: string
  created_at: ChatTimestamp
  created_by: string
}

export interface ChatRoomSnapshot {
  room: ChatRoom
  members: ChatMember[]
  messages: ChatMessage[]
}

export interface ChatProfile {
  name: string
  bio?: string
}

function record(value: unknown, field: string): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new Error(`${field} 必须是对象`)
  }
  return value as Record<string, unknown>
}

function text(value: unknown, field: string): string {
  if (typeof value !== 'string') throw new Error(`${field} 必须是字符串`)
  return value
}

function optionalText(value: unknown, field: string): string | undefined {
  if (value == null) return undefined
  return text(value, field)
}

function bool(value: unknown, field: string): boolean {
  if (typeof value !== 'boolean') throw new Error(`${field} 必须是布尔值`)
  return value
}

function timestamp(value: unknown, field: string): ChatTimestamp {
  if (typeof value === 'string') return value
  if (typeof value === 'number' && Number.isFinite(value)) return value
  throw new Error(`${field} 必须是时间戳`)
}

function array(value: unknown, field: string): unknown[] {
  if (!Array.isArray(value)) throw new Error(`${field} 必须是数组`)
  return value
}

function principal(value: unknown): ChatPrincipal {
  const raw = record(value, 'principal')
  return {
    id: text(raw.id, 'principal.id'),
    title: text(raw.title, 'principal.title'),
    avatar_ref: optionalText(raw.avatar_ref, 'principal.avatar_ref'),
  }
}

function membership(value: unknown): ChatMembership {
  const raw = record(value, 'membership')
  return {
    auto_join: bool(raw.auto_join, 'membership.auto_join'),
    required: bool(raw.required, 'membership.required'),
    removable: bool(raw.removable, 'membership.removable'),
  }
}

function participant(value: unknown): ChatParticipant {
  const raw = record(value, 'participant')
  return {
    principal: principal(raw.principal),
    source_plugin: text(raw.source_plugin, 'participant.source_plugin'),
    description: optionalText(raw.description, 'participant.description'),
    detail_ref: optionalText(raw.detail_ref, 'participant.detail_ref'),
    membership: membership(raw.membership),
  }
}

function roomSummary(value: unknown): ChatRoomSummary {
  const raw = record(value, 'room')
  return {
    id: text(raw.id, 'room.id'),
    title: text(raw.title, 'room.title'),
    created_at: timestamp(raw.created_at, 'room.created_at'),
    created_by: text(raw.created_by, 'room.created_by'),
    message_count: numberValue(raw.message_count, 'room.message_count'),
    last_message: optionalText(raw.last_message, 'room.last_message'),
    last_seq: raw.last_seq == null ? null : numberValue(raw.last_seq, 'room.last_seq'),
  }
}

function numberValue(value: unknown, field: string): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    throw new Error(`${field} 必须是数字`)
  }
  return value
}

function progress(value: unknown): ChatMemberProgress | null | undefined {
  if (value == null) return value as null | undefined
  const raw = record(value, 'member.progress')
  return {
    status: text(raw.status, 'member.progress.status'),
    text: optionalText(raw.text, 'member.progress.text'),
    updated_at: timestamp(raw.updated_at, 'member.progress.updated_at'),
    detail_ref: optionalText(raw.detail_ref, 'member.progress.detail_ref'),
  }
}

function member(value: unknown): ChatMember {
  const raw = record(value, 'member')
  return {
    principal: principal(raw.principal),
    source_plugin: text(raw.source_plugin, 'member.source_plugin'),
    description: optionalText(raw.description, 'member.description'),
    detail_ref: optionalText(raw.detail_ref, 'member.detail_ref'),
    auto_join: bool(raw.auto_join, 'member.auto_join'),
    required: bool(raw.required, 'member.required'),
    removable: bool(raw.removable, 'member.removable'),
    progress: progress(raw.progress),
  }
}

function message(value: unknown): ChatMessage {
  const raw = record(value, 'message')
  return {
    id: text(raw.id, 'message.id'),
    seq: numberValue(raw.seq, 'message.seq'),
    principal: principal(raw.principal),
    text: text(raw.text, 'message.text'),
    created_at: timestamp(raw.created_at, 'message.created_at'),
  }
}

function inputOf(input: unknown): unknown {
  return typeof input === 'string' ? JSON.parse(input) : input
}

export function parseChatIndex(input: unknown): ChatIndex {
  const raw = record(inputOf(input), 'chat index')
  return {
    rooms: array(raw.rooms, 'rooms').map(roomSummary),
    participants: array(raw.participants, 'participants').map(participant),
  }
}

export function parseChatRoom(input: unknown): ChatRoomSnapshot {
  const raw = record(inputOf(input), 'chat room')
  const room = record(raw.room, 'room')
  return {
    room: {
      id: text(room.id, 'room.id'),
      title: text(room.title, 'room.title'),
      created_at: timestamp(room.created_at, 'room.created_at'),
      created_by: text(room.created_by, 'room.created_by'),
    },
    members: array(raw.members, 'members').map(member),
    messages: array(raw.messages, 'messages').map(message),
  }
}

export function parseChatProfile(input: unknown): ChatProfile {
  const raw = record(inputOf(input), 'profile')
  return {
    name: text(raw.name, 'profile.name'),
    bio: optionalText(raw.bio, 'profile.bio'),
  }
}

/** 排序只认协议序号；同号时保留服务端给出的相对顺序。 */
export function sortChatMessages(messages: readonly ChatMessage[]): ChatMessage[] {
  return messages
    .map((item, index) => ({ item, index }))
    .sort((a, b) => a.item.seq - b.item.seq || a.index - b.index)
    .map(({ item }) => item)
}

/** 成员详情以后台给出的地址为唯一真相，前端不推导 session/agent 路径。 */
export function chatMemberDetailRef(
  item: Pick<ChatMember, 'progress' | 'detail_ref'> | ChatParticipant,
): string | undefined {
  if ('progress' in item) return item.progress?.detail_ref || item.detail_ref || undefined
  return item.detail_ref || undefined
}
