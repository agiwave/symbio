/**
 * 智能体对话工作区的协议类型与纯解析函数；不进入 schemas/registry 业务登记面。
 *
 * 载荷形状与后端 `crates/symbio-plugin-agent/src/model.rs` 的 `AgentWorkspace`
 * 对齐：**一次读全**（智能体 + 对话节点 + 运行态），面板因此只有一个加载态、
 * 一个失败态。
 *
 * 与 `roomChat.ts`（群聊）的分工：房间载荷里是扁平的 `ChatMessage`（房间插件
 * 自己的消息模型），这里直接是 `ChatNode`（与智能体转写同一模型）——智能体的
 * 一段对话就是一份智能体转写（用户消息 / 回复 / 工具往返同一条流），渲染交给
 * `MessageNode`，面板只补「我的消息」判据与图片读取这两件智能体面板
 * 已经做过的事。
 */

import type { ChatNode } from '@/schemas/chat_node'
import { messageTextOf } from '@/schemas/chat_node'

export type AgentTimestamp = number

export interface AgentProfile {
  id: string
  name: string
  description?: string
  enabled: boolean
  auto_reply: boolean
}

// 图片引用类型与取值口都在 registry（M-001：meta 字段的取值集中一处）；
// 这里只 re-export，面板从本文件取，不直接依赖 registry 的另一条路径。
export type { ConversationImage } from '@/registry/messageFacts'

/** 智能体条目地址（`read`）交回的整份工作区载荷 */
export interface AgentWorkspace {
  agent: AgentProfile
  /**
   * **本机这一侧的完整主体地址**（后端给，必填）——「我的消息靠右」的判据；
   * 与群聊同一格。缺失或为空即协议错误，不保留旧空串降级。
   */
  self_principal_adr: string
  /** 按创建顺序（序号升序）的节点流：后端的口径，前端不重排 */
  messages: ChatNode[]
  status: string
  /** 最新动态（后端逐级退回：正在做什么 → 最后一条消息 → 职责说明） */
  activity: string
  updated_at?: AgentTimestamp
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

function requiredAdr(value: unknown, field: string): string {
  const adr = text(value, field).trim()
  if (!adr) throw new Error(`${field} 不能为空`)
  return adr
}

function optionalText(value: unknown, field: string): string | undefined {
  if (value == null) return undefined
  return text(value, field)
}

function bool(value: unknown, field: string): boolean {
  if (typeof value !== 'boolean') throw new Error(`${field} 必须是布尔值`)
  return value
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

function profile(value: unknown): AgentProfile {
  const raw = record(value, 'agent')
  return {
    id: text(raw.id, 'agent.id'),
    name: text(raw.name, 'agent.name'),
    description: optionalText(raw.description, 'agent.description'),
    enabled: bool(raw.enabled, 'agent.enabled'),
    auto_reply: bool(raw.auto_reply, 'agent.auto_reply'),
  }
}

/**
 * 消息里的图片引用：唯一取值口在 `registry/messageFacts.conversationImagesOf`
 * （`meta.images` 是后端 `send_message` 落盘时写入的场景键，meta 的读法不允许
 * 散在组件层）。这里 re-export，面板与测试从本文件取。
 */
export { conversationImagesOf } from '@/registry/messageFacts'

/** 节点正文文本（`MessageContent` 的取值口；空串 = 无正文） */
export function nodeTextOf(node: ChatNode): string {
  return messageTextOf(node.content)
}

function inputOf(input: unknown): unknown {
  return typeof input === 'string' ? JSON.parse(input) : input
}

export function parseAgentWorkspace(input: unknown): AgentWorkspace {
  const raw = record(inputOf(input), 'agent workspace')
  return {
    agent: profile(raw.agent),
    self_principal_adr: requiredAdr(raw.self_principal_adr, 'self_principal_adr'),
    // 节点流由后端按序号给出且**只取最近一段**（`CONVERSATION_WINDOW`）：
    // 缺失 / 非数组一律按空对话处理，面板仍要打得开。
    messages: array(raw.messages ?? [], 'messages').map(
      (node) => node as ChatNode,
    ),
    status: text(raw.status, 'status'),
    activity: raw.activity == null ? '' : text(raw.activity, 'activity'),
    updated_at: raw.updated_at == null ? undefined : numberValue(raw.updated_at, 'updated_at'),
  }
}
