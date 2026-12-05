/**
 * 群聊工作区附近的协议类型与纯解析函数；不进入 schemas/registry 业务登记面。
 *
 * 载荷形状与后端 `crates/symbio-plugin-chat/src/model.rs` 的 `RoomWorkspace` 对齐：
 * **一次读全**（房间 + 成员 + 消息 + 可邀请候选），面板因此只有一个加载态、
 * 一个失败态，不必为三个来源各写一遍。
 */

export type ChatTimestamp = number | string

export interface ChatPrincipal {
  principal_adr: string
  title?: string | null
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
  /** 这条消息带的图片（空 = 纯文本） */
  images: ChatMessageImage[]
  /** 被引用的消息 id（`undefined` = 普通发言） */
  quote?: string
  /** 被 @ 的成员完整 principal_adr（空 = 没有点名） */
  mentions: string[]
}

/**
 * 消息里的一张图片**引用**。
 *
 * 字节不在载荷里：群聊与单人会话一样能发图，但房间是目录——图片存在房间的
 * `attachments/` 下，消息只带相对地址与 MIME。面板按地址读一次二进制、用 `mime`
 * 拼 data URL，于是「读一份工作区」的体积不随图片数量增长。
 */
export interface ChatMessageImage {
  /** 相对房间地址的路径（与 `node.path` 拼成完整地址去读） */
  path: string
  mime: string
  name?: string
  size: number
}

export interface ChatRoom {
  /** chat owner 生产的完整 VDFS 地址；消息 id 不在此列。 */
  room_adr: string
  title: string
  created_at: ChatTimestamp
  created_by_principal_adr: string
}

/** 房间地址（`read`）交回的整份工作区载荷 */
export interface ChatRoomWorkspace {
  room: ChatRoom
  /**
   * **本机这一侧的完整主体地址**（后端给，必填）——「我的消息靠右」的判据。
   *
   * 前端不自己推「我是谁」：手上只有成员清单，猜（第一个成员 / 按名字比对）猜错
   * 的表现是整段对话全跑到同一侧，而且不报错。缺失或为空即协议错误，由面板
   * 显示加载失败，不退化成空串猜测。
   */
  self_principal_adr: string
  members: ChatMember[]
  /** 已按 `seq` 升序：顺序是后端的口径（`store.list_messages`），前端不重排 */
  messages: ChatMessage[]
  /** 可邀请候选；某个参与方来源故障时后端降级为空数组 */
  participants: ChatParticipant[]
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

function requiredAdr(value: unknown, field: string): string {
  const adr = text(value, field).trim()
  if (!adr) throw new Error(`${field} 不能为空`)
  return adr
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

function numberValue(value: unknown, field: string): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    throw new Error(`${field} 必须是数字`)
  }
  return value
}

function principal(value: unknown): ChatPrincipal {
  const raw = record(value, 'principal')
  const principalAdr = text(raw.principal_adr, 'principal.principal_adr')
  return {
    principal_adr: principalAdr,
    // 标题在协议里可缺省：缺了就用完整地址顶上（界面上不能出现没有名字的气泡）
    title: optionalText(raw.title, 'principal.title') ?? principalAdr,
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

function messageImage(value: unknown): ChatMessageImage {
  const raw = record(value, 'message.images[]')
  return {
    path: text(raw.path, 'message.images[].path'),
    mime: text(raw.mime, 'message.images[].mime'),
    name: optionalText(raw.name, 'message.images[].name'),
    size: numberValue(raw.size, 'message.images[].size'),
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
    // 老房间 / 纯文本消息没有这一段：缺省即「没有图片」，不是载荷坏了
    images: raw.images == null ? [] : array(raw.images, 'message.images').map(messageImage),
    // 老消息没有被引用消息；缺省即普通发言
    quote: optionalText(raw.quote, 'message.quote'),
    mentions: raw.mentions == null
      ? []
      : array(raw.mentions, 'message.mentions').map((item, i) => text(item, `message.mentions[${i}]`)),
  }
}

function room(value: unknown): ChatRoom {
  const raw = record(value, 'room')
  return {
    room_adr: text(raw.room_adr, 'room.room_adr'),
    title: text(raw.title, 'room.title'),
    created_at: timestamp(raw.created_at, 'room.created_at'),
    created_by_principal_adr: text(
      raw.created_by_principal_adr,
      'room.created_by_principal_adr',
    ),
  }
}

function inputOf(input: unknown): unknown {
  return typeof input === 'string' ? JSON.parse(input) : input
}

export function parseRoomWorkspace(input: unknown): ChatRoomWorkspace {
  const raw = record(inputOf(input), 'room workspace')
  return {
    room: room(raw.room),
    self_principal_adr: requiredAdr(raw.self_principal_adr, 'self_principal_adr'),
    members: array(raw.members, 'members').map(member),
    messages: array(raw.messages, 'messages').map(message),
    // 候选缺省按空处理：老后端 / 降级时没有这一段，房间仍要打得开
    participants: raw.participants == null
      ? []
      : array(raw.participants, 'participants').map(participant),
  }
}

/** 展示名：`title` 缺省时退回完整地址（成员标题一般不缺，但协议里它是可缺的）。 */
export function principalName(who: { principal: ChatPrincipal }): string {
  return who.principal.title || who.principal.principal_adr
}
