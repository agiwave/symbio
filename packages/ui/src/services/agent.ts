/**
 * Agent 服务 —— 智能体域的**纯 VDFS 门面**
 *
 * ## 这里已经没有任何智能体专用路由
 *
 * 本文件曾有一张 `AGENT_ROUTES` 表（消息的清空 / 删除 / 改写三条）与一个
 * `callAgent` 信封函数。它们连同后端的三个 `invoke_*` 与三个 schema 一并退役
 * （2026-09-18）——**同一个操作两份实现**正是要消灭的东西。
 *
 * | 操作 | 入口 |
 * |---|---|
 * | 列智能体清单 | `vdfs.read(<根>/agent)`（子项面） |
 * | 读整份转写 | `vdfs.read(<完整 agent_adr>)` |
 * | 新建智能体 | `vdfs.write(<挂载目录>, { create: true })`，使用回执 `adr` |
 * | 删除智能体 | `vdfs.delete(<完整 agent_adr>)` |
 * | 改 metadata / 标题 | `vdfs.write(<完整 agent_adr>)` |
 * | **改写某条消息** | 智能体根 `agent.update_message`，请求带 `message_id` 与原补丁 |
 * | **删除某条及其后** | 智能体根 `agent.truncate`，请求带 `message_id` |
 * | **清空待发送队列** | 智能体根 `agent.clear` |
 *
 * 本文件只做**形状适配**（把 VDFS 域响应映射成 store 习惯的形状）。消息与收件箱
 * 的内部地址归 agent 插件所有，前端不解析、不拼接这些子路径。
 *
 * ## 地址里的「哪个空间」是**参数**，不是常量
 *
 * 上表里的 `<根>/agent` 只是**默认**挂载目录。子智能体空间
 * （`<根>/subagent/<id>/agent`）是一棵完整子树、内部有自己的 `agent` 挂载，
 * 因此每个函数都收一个可选的 `mountDir`：省略 = 默认（根空间，行为与从前一致），
 * 传入即作用于那个空间。**没有第二份实现**——同一个函数体按参数拼地址。
 *
 * ## 发言是对智能体地址的 owner 动作
 *
 * 发言不是写入，也不是前端编排的一轮（模型调用 → 工具执行 → 流式落库全在
 * 智能体 owner 内）：前端只向**完整智能体地址**发一次 `message.post`，收件箱与轮次
 * 由那个空间自己解释。前端不拼收件箱地址。见 `composables/useChatConnection`。
 */

import { callPlugin } from './plugin'
import { deleteAdr, listAdr, readAdr, runAction, writeAdr } from './adr'
import { READBACK_REASON } from './readback'
import { ensureAgentMountDir } from './adrScheme'
import {
  ADR_ACTION_TRUNCATE,
  adrRouteOf,
  type AdrItem,
} from '@/schemas/adr'
import {
  MESSAGE_POST,
  type AgentPostRequest,
  type MessagePostResponse,
} from '@/schemas/message_post'
import { isAgentNode } from '@/registry/adrTypes'
import { agentRuntimeOf } from '@/schemas/adr'
import {
  ChatNode as AgentMessage,
  CONTENT_PART_IMAGE_URL,
  messageTextOf,
} from '../schemas/chat_node'
import { readingSectionOf } from '../schemas/reading'
import * as AgentList from '../schemas/agent_list'
import type { AgentMetadata } from '../schemas/agent_meta'

export type { AgentMessage }

export type { AgentListItem } from '../schemas/agent_list'
export type { AgentMetadata } from '../schemas/agent_meta'

/**
 * 获取智能体列表（VDFS：`<根>/agent` 的目录内容）
 *
 * 智能体挂载点已把清单所需字段挂在节点上（`message_count` / `metadata` /
 * `meta_tags`，VDFS 只透传场景字段），故这里把节点直接映射为
 * `AgentListItem`，以便既有 `agents` store / 对话组件保持兼容。
 *
 * `vdfs.read` 是智能体清单的**唯一**读入口：不存在与之并行的第二套清单协议。
 *
 * 这里按 `ext` 过滤——**只认智能体节点**，不按名字特判（文件名可改，语义不变）。
 * 后端已经不再把插件配置文件（`PLUGIN.yml`，`ext = form`）并列进智能体清单
 * （「清单 = 业务列表」；它进设置菜单走的是 ConfigurableVisitor 那条通道），
 * 过滤因此是**防御**：万一哪天清单里混进了非智能体节点，智能体列表也不会被污染。
 */
/**
 * 列智能体清单。
 *
 * 不传 `limit` 时请求里**不带**窗口参数——后端行为与从前逐字节一致
 * （有界列表是可选能力，不是新契约）。
 *
 * `mountDir` 省略 = **默认挂载目录**（根空间那份，`ensureAgentMountDir()`），
 * 与从前逐字节一致；子智能体空间传 `agent/<id>/agent`。
 */
export async function listAgents(
  limit?: number,
  mountDir?: string
): Promise<AgentList.AgentListItem[]> {
  // 不传 limit 时**单参调用**——请求形状必须与从前一致（多一个 undefined
  // 实参也会被 `toHaveBeenCalledWith` 认成「多传了一个参数」）
  const path = mountDir ?? (await ensureAgentMountDir())
  const resp =
    limit === undefined
      ? await listAdr(READBACK_REASON.LIST_REFRESH, path)
      : await listAdr(READBACK_REASON.LIST_REFRESH, path, { limit })
  return (resp.items || [])
    .map((n) => agentListItemOf(n))
    .filter((it): it is AgentList.AgentListItem => it !== null)
}

/**
 * 单个 VDFS 节点 → 清单项（**唯一的映射**，`listAgents` 与「选中一个不在清单里的
 * 智能体」共用）。
 *
 * 为什么需要后者：子智能体（`<挂载目录>/<父智能体>/subagent/<子>`）**不会**出现在
 * 挂载目录的 `list` 里（后端 `read_all_summaries` 只扫挂载目录的直接子目录），
 * 可详情页选中它时，面板仍要拿它的 `metadata`（workdir / title）与运行态——
 * 那些字段全在智能体节点自述上，所以映射按**节点**做，而不是按「清单里的第几项」。
 *
 * @returns 不是智能体节点（`ext` 不命中）时 `null`
 */
export function agentListItemOf(n: AdrItem): AgentList.AgentListItem | null {
  if (!isAgentNode(n)) return null
  // 完整地址由 VDFS 访问层回填。缺失时不得退化成裸 `name`：那会把不同空间的
  // 同名智能体合并，并迫使调用方重新拼接内部地址。
  const agentAdr = n.path?.trim()
  if (!agentAdr) return null
  const v = n as Record<string, any>
  const runtime = agentRuntimeOf(n)
  return {
    agent_adr: agentAdr,
    // 后端 display_title：metadata.title 优先，否则从智能体内容自动生成
    name: n.title ?? '',
    message_count: Number(v.message_count ?? 0),
    has_first_exchange: v.has_first_exchange === true,
    updated_at: n.updated_at ?? 0,
    // 直接透传节点状态，不在边界上压缩成布尔（否则 error / disabled 会丢）
    status: runtime.status,
    outcome: runtime.outcome,
    error: runtime.error,
    metadata: v.metadata ?? {},
    // 选项定义随节点下发（`node.schema`）；清单一次取全，面板零回读
    schema: v.schema,
    // 上下文水位同样是节点属性：收成方言的一格读数（结构判据见 `readingSectionOf`）
    context_watermark: readingSectionOf(v.context_watermark),
  }
}

/**
 * 删除智能体（连同其全部消息）。
 *
 * **走 VDFS**：`delete(<根>/agent/<id>)`。后端 provider 的 `delete` 与曾经的
 * `agent/clear` 路由共用同一份实现（`delete_agent_internal`），因此这不是
 * 换一种删除方式，而是**同一个删除**换一个入口——专用路由已退役。
 *
 * 语义差异（有意接受）：VDFS 侧先做存在性校验，删不存在的智能体返回 `NotFound`；
 * 旧路由是静默成功。调用方（`stores/agents.ts::deleteAgent`）本就只在
 * 清单里找得到的智能体上调用，因此这条差异在真实路径上不可达——而"删不存在的东西
 * 报错"比"静默成功"更诚实。
 */
export async function deleteAgent(agentAdr: string): Promise<void> {
  await deleteAdr(agentAdr)
}

/**
 * 经 VDFS 读取整份转写（智能体叶子的内容是一份 JSON 文档）。
 *
 * 文档形状由后端 `agent_content` 决定（`{ id, title, metadata, messages, updated_at }`）；
 * 这里只取 `messages`，其余字段由智能体清单节点（`<根>/agent/<id>`）承载。
 *
 * 放在本文件的理由：**文档形状的知识属于智能体域**，不该出现在 store 里——
 * store 只需要 `ChatNode[]`。读失败（空内容 / 非 JSON）在此就地转成错误，
 * 调用方不必各自写一遍 `JSON.parse` 的 try/catch。
 */
export async function readAgentTranscript(agentAdr: string): Promise<AgentMessage[]> {
  const content = await readAdr(READBACK_REASON.TRANSCRIPT_LOAD, agentAdr)
  const text = content?.text
  if (!text) throw new Error(`读取智能体转写失败：${agentAdr}`)
  let doc: unknown
  try {
    doc = JSON.parse(text)
  } catch (e) {
    throw new Error(`智能体转写不是合法 JSON（${agentAdr}）：${e}`)
  }
  const messages = (doc as { messages?: unknown })?.messages
  return Array.isArray(messages) ? (messages as AgentMessage[]) : []
}

/**
 * 删除单条消息的**回执**。
 *
 * `deleted_ids` 是后端给出的**权威**被删列表（删除动作的 `data`）——
 * store 用它做幂等对齐：本地若因锚点缺失等原因删窄了，据它补齐。
 * 这也是「截断」走 `action` 而不是 `delete` 的收益之一
 * （`vdfs.delete` 只回 `{path}`，带不回这个列表）。
 */
export interface DeleteMessageResult {
  deleted_ids: string[]
}

/**
 * 删除单条智能体消息（连同其之后的所有消息一并删除）。
 *
 * **走 VDFS**：`action(<根>/agent/<id>/message/<mid>, "truncate")`。语义是
 * 「从这条到列表末尾全没了」，不是「删这一个」——VDFS 的变更词汇里**没有**对应
 * 取值，这类操作一条变更都不发（理由见 `DeleteMessageResult` 的说明）。
 *
 * 目标消息不存在时后端返回空列表且**不发变更**——「什么都没删」不该在 VDFS 上
 * 留下痕迹。回执照常返回，调用方的幂等对齐因此是空操作。
 *
 * 「截断」不是变更词汇里的取值——它是**动作**；落在变更面上的是被删各条的
 * `deleted`（逐条，无 `delta`）。
 */
export async function deleteMessage(
  agentAdr: string,
  messageId: string,
): Promise<DeleteMessageResult> {
  const res = await runAction(agentAdr, ADR_ACTION_TRUNCATE, { message_id: messageId })
  return {
    deleted_ids: Array.isArray(res.data)
      ? (res.data as unknown[]).filter((x): x is string => typeof x === 'string')
      : [],
  }
}

/**
 * 更新单条智能体消息（手工编辑 / 标错重试等）。
 *
 * **走 VDFS**：`write(<根>/agent/<id>/message/<mid>)`，请求体是消息的**字段子集**
 * （JSON 浅合并，未提供的字段保持不变）。后端 provider 只覆盖补丁里出现的字段。
 *
 * 这不是「发言」：它不触发任何编排，只是对**既有**节点的一次存储改写。新增消息
 * 仍只有聊天协议一个入口（后端对消息路径的 `create` 意图一律驳回）。
 */
export async function updateMessage(
  agentAdr: string,
  message: AgentMessage,
): Promise<void> {
  await runAction(agentAdr, AGENT_UPDATE_MESSAGE_ACTION, {
    message_id: message.id,
    patch: message,
  })
}

/**
 * 合并写入智能体 metadata（workdir / title / principal_adr 等）。
 *
 * **走 VDFS**：`write(<根>/agent/<id>)`，请求体即
 * `{ metadata?, title? }`。后端 provider 的 `write` 对这两个字段实现**浅合并**
 * （未提供的字段保持不变）——`Agent::merge_metadata_object` 是这件事的**唯一**
 * 实现，因此不存在"两条路径各自漂移"的窗口。
 *
 * 曾经的 `agent/update` 路由**已于 2026-09-23 退役**：它唯一多出来的能力是
 * 「客户端指定智能体 id」，而 VDFS 对**具名目标 + `create`** 的约定本来就是
 * 「不存在则就地创建、名字即身份」——CLI 因此改走
 * `vdfs.write(<根>/agent/<id>, {create:true, metadata})`，一次调用即 upsert。
 * 智能体与消息的增删改查现在**全部**在 VDFS 上。
 */
export async function updateAgent(
  agentAdr: string,
  metadata: AgentMetadata,
  title?: string,
): Promise<void> {
  await writeAdr(
    agentAdr,
    JSON.stringify({ metadata, ...(title ? { title } : {}) })
  )
}

/**
 * 本地消息节点 → `message.post` 的**请求体**（`AgentPostRequest`）。
 *
 * 界面层仍然构造 `ChatNode`（本地预览、失败重试、去重都要它），但**线上不再发
 * 整节点**：身份（`principal`）与时间戳由宿主生成，客户端只交正文、上传字节与
 * 自己的对账 id。整节点上线会让"谁发的"变成可伪造字段，也会让后端按可信度猜
 * 解析档——那是同一件事的第二种线格式。
 *
 * 形状由契约决定，不由界面决定：`AgentPostRequest` 是 `MessagePostRequest` 的
 * 窄化，房间字段在这里写不出来。
 */
export function messagePostOf(message: AgentMessage): AgentPostRequest {
  const request: AgentPostRequest = { text: '', id: message.id }
  const content = message.content
  if (typeof content === 'string') {
    request.text = content
    return request
  }
  if (!Array.isArray(content)) return request

  const images: Array<{ mime: string; b64: string }> = []
  for (const part of content) {
    if (part.type !== CONTENT_PART_IMAGE_URL) continue
    const bytes = dataUrlBytesOf(part.image_url.url)
    if (!bytes) {
      // 显式失败：静默丢图会让"发了截图"变成"只发了文字"，而界面上看不出区别。
      throw new Error('私聊只接受上传的图片字节：远程图片地址无法投递')
    }
    images.push(bytes)
  }
  // 正文的取法只有一份（`messageTextOf`）：它连 provider 的 `input_text` /
  // `output_text` 变体一起认，本函数不再自己挑分片。
  request.text = messageTextOf(content)
  if (images.length > 0) request.images = images
  return request
}

/** `data:<mime>;base64,<bytes>` → `{ mime, b64 }`；其它形态返回 `null`。 */
function dataUrlBytesOf(url: string): { mime: string; b64: string } | null {
  const match = /^data:([^;,]+);base64,([\s\S]*)$/.exec(url)
  if (!match) return null
  return { mime: match[1], b64: match[2] }
}

/**
 * 私聊：把一条消息交给**智能体**地址（`message.post`，作者由宿主注入）。
 *
 * 与房间侧 `postToRoom` 是同一个动作的两种容器，回执同形（`{id, seq?}`），
 * 只是这里 `seq` 恒缺——收件箱没有顺序锚。请求体的类型不让填 `mentions` /
 * `quote`：那是容器搞错了，后端会报错，这里先让它在编译期不可表达。
 */
export async function postToAgent(
  agentAdr: string,
  request: AgentPostRequest,
  ctx?: { workdir?: string; agent_adr?: string },
): Promise<MessagePostResponse> {
  return callPlugin<MessagePostResponse>(adrRouteOf(agentAdr), request, undefined, {
    workdir: ctx?.workdir,
    agent_adr: ctx?.agent_adr ?? agentAdr,
    metadata: { action: MESSAGE_POST },
  })
}

/** 管理面改写消息也可直接走该动作。 */
export const AGENT_UPDATE_MESSAGE_ACTION = 'agent.update_message'
