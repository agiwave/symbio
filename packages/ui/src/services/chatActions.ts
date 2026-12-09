/**
 * 群聊资源动作 —— 前端与 chat 插件的**具体动作**调用面。
 *
 * 动作标识与后端契约模块（`symbio-platform/src/contract/chat_*.rs`）逐字对齐：
 * 地址只决定作用对象（群聊根 / 某一间房），动作在 `metadata.action`，载荷就是
 * 对应契约的请求体。这里不提供通用 `vdfs.action` 信封——每个动作独立。
 */

import { callPlugin } from './plugin'
import { adrRouteOf } from '../schemas/adr'

/** 房间地址上的 `message.post`（房间容器） */
export const CHAT_ACT_SEND = 'message.post'
/** 房间地址上的 `chat.update` */
export const CHAT_ACT_UPDATE = 'chat.update'
/** 房间地址上的 `chat.join` */
export const CHAT_ACT_JOIN = 'chat.join'
/** 房间地址上的 `chat.leave` */
export const CHAT_ACT_LEAVE = 'chat.leave'


export interface ChatSendResponse {
  seq: number
  id: string
}

export interface ChatUpdateResponse {
  title: string
}

async function callChat<T>(
  path: string,
  action: string,
  payload: unknown
): Promise<T> {
  return callPlugin<T>(adrRouteOf(path), payload, undefined, {
    metadata: { action },
  })
}

export function sendMessage(path: string, payload: unknown): Promise<ChatSendResponse> {
  return callChat(path, CHAT_ACT_SEND, payload)
}

export function updateRoom(path: string, title: string): Promise<ChatUpdateResponse> {
  return callChat(path, CHAT_ACT_UPDATE, { title })
}

export function joinRoom(path: string, principalAdr: string): Promise<void> {
  return callChat(path, CHAT_ACT_JOIN, { principal_adr: principalAdr })
}

export function leaveRoom(path: string, principalAdr: string): Promise<void> {
  return callChat(path, CHAT_ACT_LEAVE, { principal_adr: principalAdr })
}
