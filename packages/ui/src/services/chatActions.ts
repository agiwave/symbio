/**
 * 群聊资源动作 —— 前端与 chat 插件的**具体动作**调用面。
 *
 * 动作标识与后端契约模块（`symbio-platform/src/contract/chat_*.rs`）逐字对齐：
 * 地址只决定作用对象（群聊根 / 某一间房），动作在 `metadata.action`，载荷就是
 * 对应契约的请求体。这里不提供通用 `vdfs.action` 信封——每个动作独立。
 *
 * 投递（`message.post`）不在这里定义：它是跨容器动作，常量与信封住
 * `schemas/message_post`，与智能体侧共用同一份。改名走标准 `vdfs.write`，
 * 不再为房间单开 `chat.update`。
 */

import { callPlugin } from './plugin'
import { writeAdr } from './adr'
import { adrRouteOf } from '../schemas/adr'
import {
  MESSAGE_POST,
  type MessagePostResponse,
  type RoomPostRequest,
} from '../schemas/message_post'

/** 房间地址上的 `chat.join` */
export const CHAT_ACT_JOIN = 'chat.join'
/** 房间地址上的 `chat.leave` */
export const CHAT_ACT_LEAVE = 'chat.leave'


async function callChat<T>(
  path: string,
  action: string,
  payload: unknown
): Promise<T> {
  return callPlugin<T>(adrRouteOf(path), payload, undefined, {
    metadata: { action },
  })
}

/**
 * 群内发言：把一条消息交给**房间**地址。
 *
 * 与智能体侧的 `postToAgent`（`./agent`）是同一个动作的两种容器：
 * 这里是追加日志 + 扇出（回执带 `seq`），那边是写收件箱 + 空闲起轮（回执只有
 * `id`）。两个入口分开是因为**字段集不同**——一个能收 `mentions` / `quote` 的
 * 函数，迟早会被用来给单个智能体发「群消息」。
 */
export function postToRoom(roomAdr: string, request: RoomPostRequest): Promise<MessagePostResponse> {
  return callChat(roomAdr, MESSAGE_POST, request)
}

export async function updateRoom(path: string, title: string): Promise<void> {
  await writeAdr(path, JSON.stringify({ title }))
}

export function joinRoom(path: string, principalAdr: string): Promise<void> {
  return callChat(path, CHAT_ACT_JOIN, { principal_adr: principalAdr })
}

export function leaveRoom(path: string, principalAdr: string): Promise<void> {
  return callChat(path, CHAT_ACT_LEAVE, { principal_adr: principalAdr })
}
