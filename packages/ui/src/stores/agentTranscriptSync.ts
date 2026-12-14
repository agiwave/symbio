/**
 * agentTranscriptSync — 智能体**实时面**的消费端（实时面走 VDFS 变更）
 *
 * ## 一条通道，地址即身份
 *
 * 智能体域的实时面只有一条（`event_bus` 的 `vdfs` 帧，由 `subscribeAdrChanged`
 * 登记作用域并接上本地通道）。**智能体是容器，其下是若干并列的集合**
 * （消息 / 子智能体 / 记忆 / 工作目录，后续还会有任务列表、请求队列……），因此
 * 地址形状统一为 `<aid>/<集合段>/<项 id>`，**身份就是地址末段**——路径与身份
 * 是同一个事实，消费端不必再从载荷里反推地址：
 *
 * | 地址 | 归属 |
 * |---|---|
 * | `<挂载目录>/<aid>` | 智能体节点自身（运行态 / 资源）→ `stores/agentNodeSync` |
 * | `<挂载目录>/<aid>/<集合段>/<项 id>` | 集合项；`<集合段>` 是消息段时归**本模块** |
 *
 * `<挂载目录>` **不止一份**：根空间是 `<根>/agent`，子智能体空间是
 * `<根>/subagent/<id>/agent`。转写变更按**已登记的挂载目录**取最长前缀匹配来归属，
 * 只认根那一份会让子空间的消息变更整片收不到（`registerAgentMount` 见下）。
 *
 * 载荷是**帧本身**（与后端内存图收到的同一条 `ChatNode`），语义全在字段上，
 * **没有操作枚举**：
 *
 * | `status` | `delta` | `content` | 动作 |
 * |---|---|---|---|
 * | `removed` | — | — | 就地移除（队列里该 id 的待落地增量一并丢弃） |
 * | — | 有 | — | **零回读**追加（流式正文的绝大多数帧）；id 未知才回读补身份 |
 * | — | — | 有 | **零回读**整条替换——首帧发的是图里**合并后的全量副本** |
 * | — | — | — | 状态帧（`llm_state_frame` 剥掉了正文）：本地已有 ⇒ **零回读**只迁移状态；身份未知才回读补基线 |
 *
 * 「零回读」不是省事的乐观：后端在**发帧那一刻**就把节点合并完毕，帧里的
 * 身份 / 正文 / 状态与 `stat` + `read` 同源。放着载荷不用、再发两个 IPC 去问
 * 一遍，等于把同一次状态迁移从 1 帧变成 1 帧 + 2 请求。
 *
 * ## 回读：只在**本端缺基线**时发生
 *
 * `delta` 是流式正文的增量来源，`read` 只供**身份**与**基线**。两种情形本端
 * 拿不到基线，才回读（`stat` + `read`）：
 *
 * - **窄增量 + 身份未知**：`{ id, delta }` 没有身份，增量先落地（占位）再回读；
 * - **状态帧 + 身份未知**：`llm_state_frame` 剥掉了正文，本地没有该节点 ⇒ 只有回读
 *   才能拿到正文基线。
 *
 * 一旦回读在飞，`deltaGen` 就是它的作废基准：读取窗口内本端正文又变过（增量
 * 落地 / 全量替换落地）⇒ **丢弃回读的 `content`、只取身份**——本地正文**总是**
 * 真值的前缀，而回读快照可能落后。这条规则记的是「读取前该路径已应用过几次追加，
 * 响应回来若这个数变了就丢弃该响应」——它与 `useAdr` 里详情视图的那一份是
 * **两个实例**：两个作废时机不同，共用一个会互相误伤。
 *
 * **为什么不能靠「谁新谁赢」**：两个字符串都是真值的前缀，长的那个不一定更接近
 * ——必须按「本地正文被写过几次」这个**代际**判，而不是比长度。
 *
 * 唯一接受回读 `content` 的场景是「代际未变」——此时快照包含队列里该 id 的
 * 全部待落地增量（它们都发生在读取发起**之前**），落地全量后必须**丢弃**队列
 * 增量，否则就是重复追加。
 *
 * 整份重读是另一条路：收到重同步信号（`event_bus` 的 `resync`，触发点有两个——
 * 后端通道曾满、本端重连成功）⇒ 按见过的智能体 `reload`，权威快照直接替换本地转写。
 *
 * ## 合帧：为什么增量要攒一小会儿再落地
 *
 * 后端把窗口内的同节点增量合成一帧后才下发，但一帧仍不等于一次渲染：本层再按
 * 48ms 的窗口把**增量帧按智能体攒批**一次交给落地口，避免每帧都付一次 store 提交
 * 与一次消息树重建（O(历史条数)）。**回读结果不等窗口**（低频且是身份/基线的
 * 权威来源）。
 *
 * ## 单订阅、跨页面
 *
 * 与 `stores/agentNodeSync.ts` 同构：由**应用外壳**（`MainLayout`）显式启动，
 * 落地目标（sink）注入。多智能体并发时所有智能体的转写都落 store，否则从 A 切到 B
 * 再切回 A 时，A 在后台收到的消息会丢失。
 */

import { subscribeAdrChanged } from '@/services/eventBus'
import { statAdr, readAdr } from '@/services/adr'
import { READBACK_REASON, type ReadbackReason } from '@/services/readback'
import { ensureAgentScheme, NoAgentForSchemeError } from '@/services/adrScheme'
import { type AdrChange, type AdrNode } from '@/schemas/adr'
import { NODE_STATUS_REMOVED, nodeKindOf, type ChatNode } from '@/schemas/chat_node'
import { isSkeletonKind } from '@/registry/messageTypes'
import { logger } from '@/utils/logger'

/**
 * 转写落地目标（**依赖倒置**：本模块不反向依赖 Pinia store）。
 *
 * 生产由应用外壳传 `useAgentsStore()`，测试传普通对象即可。
 *
 * ⚠️ 这里的 `agentAdr` 是**智能体完整地址**，与 store 的唯一键同源；VDFS 路径里的
 * 裸 id 只用于回读寻址，不能拿来当落地键——两者混用会让消息落进一个没人看的桶。
 */
export interface TranscriptSyncSink {
  /** 该智能体的本地转写图里是否已有这条消息（决定要不要回读补基线） */
  hasMessage(agentAdr: string, messageId: string): boolean
  /** 应用一批消息帧（语义与后端 `Transcript::apply` 的前端镜像一致） */
  applyTranscriptMessages(agentAdr: string, messages: ChatNode[]): void
  /** resync：按智能体整份重读（权威快照替换本地转写） */
  reload(agentAdr: string): void | Promise<void>
  /**
   * 本端已知的全部智能体地址（可选）。resync 时与 `seenAgents` 取并集：
   * 断线期间从未收到过帧的智能体不在 seenAgents 里，仅按后者重读会永久漏掉
   * 那段正文。生产由外壳传 agents store 的清单；缺省时退化为仅 seenAgents。
   */
  allAgentAdrs?(): string[]
}

/** 增量合帧窗口（毫秒）= 60Hz 显示刷新的 3 帧——攒批的收益在 2 帧后已基本到手，
 *  再长只会让「打字机」变顿。后端另有一层同类窗口（`Transcript::deliver`）。 */
const FLUSH_INTERVAL_MS = 48

interface SyncState {
  sink: TranscriptSyncSink | null
  unsubscribes: Array<() => void>
  subscribedMounts: Set<string>
  generation: number
  /**
   * **已登记的挂载目录 → 转写段名**。
   *
   * 不只一份：子智能体空间（`agent/<id>/…`）是一棵完整子树，内部有自己的
   * `agent` 挂载。只认根那一份会让子空间的消息变更**根本收不到**——它的
   * 地址是 `<根>/subagent/<id>/agent/<aid>/message/<mid>`，匹配不上根挂载的前缀。
   * 「智能体住在哪个空间」是地址的一部分，因此按挂载目录登记，而不是全局一份。
   */
  mounts: Map<string, string>
  /** 智能体 → 待落地的增量帧（保持到达顺序；flush 时按智能体一次提交） */
  pending: Map<string, ChatNode[]>
  flushTimer: ReturnType<typeof setTimeout> | null
/**
 * 消息路径 → 本地**正文写入代际**（`appendGuard` 的记法）。
 * 增量落地、全量替换落地各 +1；回读发起时记下起点，返回时比对。
 */
  deltaGen: Map<string, number>
  /** 已删除消息地址：作废同生命周期内尚未返回的 stat/read，防止旧回读重建节点 */
  removed: Set<string>
  /** 收到过消息变更的智能体（resync 时按它整份重读） */
  seenAgents: Set<string>
}

/**
 * 内部状态（globalThis 单例）。
 *
 * 理由与 `eventBus` 相同：Vite HMR 会重新执行本模块，模块级变量被
 * 重置后旧订阅成为孤儿，再次启动即叠一层监听器——同一次变更被处理两次。
 * 状态收敛到 globalThis 后，模块重载复用同一份。
 */
const _G = globalThis as typeof globalThis & { __symTranscriptSyncState?: SyncState }
const S: SyncState = _G.__symTranscriptSyncState ?? (_G.__symTranscriptSyncState = {
  sink: null,
  unsubscribes: [],
  subscribedMounts: new Set(),
  generation: 0,
  mounts: new Map(),
  pending: new Map(),
  flushTimer: null,
  deltaGen: new Map(),
  removed: new Set(),
  seenAgents: new Set(),
})
// HMR：模块重载后复用旧 state 对象，新字段可能不存在——补齐而不是让它变成 undefined。
S.deltaGen ??= new Map()
S.removed ??= new Set()
S.seenAgents ??= new Set()
S.unsubscribes ??= []
S.subscribedMounts ??= new Set()
S.generation ??= 0
S.mounts ??= new Map()

/** 消息节点的展示地址（订阅 handler 的路径过滤与守卫键共用这一种拼法） */
function messageAddr(mountDir: string, aid: string, mid: string): string {
  return `${mountDir}/${aid}/${S.mounts.get(mountDir) ?? ''}/${mid}`
}

/**
 * 变更地址落在哪个已登记的挂载目录下（没有就是不属于本消费端）。
 *
 * 取**最长**匹配：挂载目录互为前缀时（`<根>/agent` 与 `<根>/agent/…`
 * 不会，但 `<根>/subagent` 之下可能），最长匹配才是「属于谁」的正确答案。
 */
function mountOf(path: string): string | null {
  let best: string | null = null
  for (const m of S.mounts.keys()) {
    if (!path.startsWith(`${m}/`)) continue
    if (best === null || m.length > best.length) best = m
  }
  return best
}

/** 某消息路径当前的增量代际（没应用过 = 0） */
function deltaGenOf(addr: string): number {
  return S.deltaGen.get(addr) ?? 0
}

/** 把待落地的增量帧交给落地口（按智能体各提交一次） */
function flushPending(): void {
  if (S.flushTimer) {
    clearTimeout(S.flushTimer)
    S.flushTimer = null
  }
  const sink = S.sink
  if (!sink) {
    S.pending.clear()
    return
  }
  // 键是智能体**完整地址**（与 store 的唯一键同源），不是地址末段的裸 id。
  for (const [agentAdr, msgs] of S.pending.entries()) {
    S.pending.delete(agentAdr)
    try {
      sink.applyTranscriptMessages(agentAdr, msgs)
    } catch (err) {
      logger.error('[transcript-sync]', `转写落地失败：${agentAdr}`, err)
    }
  }
}

/** 丢弃某智能体待落地的增量帧（重读前调用：权威快照会覆盖它们） */
function dropPending(agentAdr?: string): void {
  if (agentAdr === undefined) S.pending.clear()
  else S.pending.delete(agentAdr)
  if (S.pending.size === 0 && S.flushTimer) {
    clearTimeout(S.flushTimer)
    S.flushTimer = null
  }
}

/** 入队一条增量帧，并在需要时启动合帧定时器（按完整智能体地址归组） */
function enqueueDelta(agentAdr: string, mid: string, delta: string): void {
  const q = S.pending.get(agentAdr)
  const frame: ChatNode = { id: mid, delta }
  if (q) q.push(frame)
  else S.pending.set(agentAdr, [frame])
  if (!S.flushTimer) {
    S.flushTimer = setTimeout(flushPending, FLUSH_INTERVAL_MS)
  }
}

/**
 * 从节点视图 + 正文还原一条消息（后端 `nodes.rs::message_of_node` 的前端镜像）。
 *
 * 属性经 `#[serde(flatten)]` 平铺在节点顶层（role / type / parent_id / seq /
 * error / meta / tool_name）；`status` 是节点字段；`updated_at`
 * 即消息 timestamp。正文有两种上线形态（后端 `message_text`）：
 * 骨架（容器节点）的正文是**整条消息的 JSON**（靠子节点呈现，正文承载
 * 结构），其余是纯文本。
 *
 * 返回 `null` = 状态词不在词表里（两侧已分叉，宁可丢这条也不造出状态错误的消息）。
 */
function messageOfNode(node: AdrNode, text: string): ChatNode | null {
  const v = node as Record<string, unknown>
  const status = typeof node.status === 'string' ? node.status : ''
  const known = [
    'pending', 'streaming', 'waiting_user_action',
    'completed', 'aborted', 'failed', 'removed',
  ]
  if (!known.includes(status)) return null
  // `attributes.type` 可能是五值形态的新词（写方迁移后）或旧业务词（存量），
  // 一律经 `nodeKindOf` 在读边界一次性归一成五值——折叠幂等，落地口再折一次不会漂移。
  const folded = typeof v.type === 'string' ? nodeKindOf(v.type) : undefined

  // 容器节点（`skeleton`）的正文是整条消息 JSON：结构字段以它为准（比 attributes 全）。
  if (folded && isSkeletonKind(folded)) {
    try {
      const parsed = JSON.parse(text) as ChatNode
      if (parsed && typeof parsed === 'object' && parsed.id) {
        // 历史正文 JSON 还带顶层 `name`：折进 meta.tool_name（非覆盖），
        // 与后端 message_of_node 的属性折叠同一纪律。
        const legacy = (parsed as { name?: string }).name
        const pm = parsed.meta as Record<string, unknown> | undefined
        if (legacy && pm?.tool_name == null) {
          parsed.meta = { ...(pm ?? {}), tool_name: legacy } as ChatNode['meta']
        }
        return { ...parsed, id: node.name }
      }
    } catch {
      // 解析失败退回属性拼装——正文形态漂移不该让整条消息消失
    }
  }

  const out: ChatNode = { id: node.name }
  // 身份只有 `attrs.principal` 一份：后端 `message_node` 不再写 `role`，
  // 存量节点的 `role` 属性已由 `message_of_node` 在读边界折进主体。
  if (v.principal != null) out.principal = v.principal as ChatNode['principal']
  if (folded) out.type = folded
  if (typeof v.parent_id === 'string') out.parent_id = v.parent_id
  // `tool_call_id` 不再上 wire，VDFS attrs 里的同名键是后端到后端的存储形状。
  if (typeof v.seq === 'number') out.seq = v.seq
  if (typeof v.error === 'string') out.error = v.error
  if (v.meta != null && typeof v.meta === 'object') out.meta = v.meta as ChatNode['meta']
  // 存量 attrs.tool_name 折进 meta.tool_name（非覆盖）——顶层 name 已退役
  if (typeof v.tool_name === 'string') {
    const m = (out.meta ??= {}) as Record<string, unknown>
    if (m.tool_name == null) m.tool_name = v.tool_name
  }
  if (typeof node.updated_at === 'number') out.timestamp = node.updated_at
  if (status) out.status = status as ChatNode['status']
  if (text) out.content = text
  return out
}

/**
 * 回读一条消息节点（`stat` + `read`）并按代际规则落地。
 *
 * `reason` 是**为什么**回读（`MISSING_BASELINE` / `IDENTITY_UNKNOWN`）——它随两次
 * 请求进路由留痕，于是「这一轮为什么多读了一次」在日志里直接可读，不必从时间戳
 * 反推。它由调用点给定而不是本函数推断：两种触发在代码里就分得清（下面 ② / ⑤），
 * 到了这里只剩一个动作。
 */
async function readMessage(
  mountDir: string,
  aid: string,
  agentAdr: string,
  mid: string,
  reason: ReadbackReason,
): Promise<void> {
  const sink = S.sink
  if (!sink) return
  const generation = S.generation
  const addr = messageAddr(mountDir, aid, mid)
  // 正文写入代际快照：读取期间若本端正文又变过（增量 / 全量），本地比这次响应新
  const gen = deltaGenOf(addr)
  try {
    const [node, content] = await Promise.all([
      statAdr(reason, addr),
      readAdr(reason, addr),
    ])
    if (generation !== S.generation || sink !== S.sink || S.removed.has(addr)) return
    if (!node) return // 已删（或智能体没了）：删除另有 `status = removed` 帧兜底
    const changed = deltaGenOf(addr) !== gen
    const text = content?.text ?? ''

    if (changed) {
      // 读取窗口内有正文落地：只取身份，不取 content（本地正文是真值前缀）。
      const identity = messageOfNode(node, '')
      if (!identity) {
        logger.warn('[transcript-sync]', `消息节点状态词不可识别，丢弃：${addr}`)
        return
      }
      delete identity.content
      delete identity.status
      delete identity.error
      delete identity.meta
      delete identity.timestamp
      delete identity.seq
      sink.applyTranscriptMessages(agentAdr, [identity])
      return
    }

    const message = messageOfNode(node, text)
    if (!message) {
      logger.warn('[transcript-sync]', `消息节点状态词不可识别，丢弃：${addr}`)
      return
    }
    // 代际未变 ⇒ 快照包含队列里该 id 的全部待落地增量（它们都发生在读取发起
    // 之前），落地全量后丢弃队列增量，否则就是重复追加。
    dropQueuedDelta(agentAdr, mid)
    sink.applyTranscriptMessages(agentAdr, [message])
  } catch (err) {
    logger.warn('[transcript-sync]', `回读消息节点失败：${addr}`, err)
  }
}

/** 从待落地队列里移除某条消息的增量帧（回读接受 content 前调用） */
function dropQueuedDelta(agentAdr: string, mid: string): void {
  const q = S.pending.get(agentAdr)
  if (!q) return
  const rest = q.filter((m) => m.id !== mid)
  if (rest.length === 0) S.pending.delete(agentAdr)
  else S.pending.set(agentAdr, rest)
}

/**
 * 处理一条变更（订阅回调与单测共用同一入口）。
 *
 * 分派只按**地址形状**（集合项 vs 别的东西）与**字段**（`status` / `delta` /
 * `content` 的有无），没有需要推断的操作枚举。
 */
export function handleAdrChange(change: AdrChange): void {
  const sink = S.sink
  if (!sink) return
  const path = change.path
  if (!path) return
  // 「属于哪个空间」由**地址**回答：登记过的挂载目录里取最长匹配。只认根那一份
  // 会让子智能体空间（`agent/<id>/agent/…`）的转写变更整片收不到。
  const mountDir = mountOf(path)
  if (!mountDir) return

  // 地址形状：`<mountDir>/<aid>/<集合段>/<项 id>`（恰三段）才是**集合项**。
  // 本模块只认**消息**这一类集合（`segs[1] === messagesSeg`）：
  // - `<aid>`（一段）= 智能体节点自身，归 `agentNodeSync`（它按 directChildren
  //   订阅，收到的正是这一段）；
  // - `<aid>/<集合段>`（两段）= 集合目录，列表的收敛走各自的列表刷新，不是逐项
  //   实时面的职责；
  // - 其余集合段（子智能体 / 记忆 / 工作目录，以及后续的任务列表、请求队列……）
  //   各有各的消费端——本模块不认识它们，也不该假装认识。
  const rel = path.slice(mountDir.length + 1)
  const segs = rel.split('/')
  if (segs.length !== 3 || segs[1] !== S.mounts.get(mountDir)) return
  const aid = segs[0]
  const mid = segs[2]
  if (!aid || !mid) return
  // 裸 id 只用于**拼 VDFS 读取地址**；store / sink / resync 的唯一键是完整地址，
  // 取事件路径的前缀即可——不再由末段反查任何东西（子智能体地址原样保留）。
  const agentAdr = `${mountDir.replace(/\/+$/, '')}/${aid}`

  const payload = change.data as Partial<ChatNode> | null | undefined
  if (payload == null || typeof payload !== 'object') return
  // **地址即身份**（末段），载荷的 `id` 只是同一个事实的复述。以地址为准落地，
  // 于是「载荷漏了 id」不再丢帧；两者不一致是生产端的 bug，喊出来但不丢帧。
  if (payload.id !== undefined && payload.id !== mid) {
    logger.warn('[transcript-sync]', `帧身份与地址不一致（按地址落地）：${path}`)
  }
  const msg: ChatNode = payload.id === mid ? (payload as ChatNode) : { ...payload, id: mid }
  const addr = messageAddr(mountDir, aid, mid)
  S.seenAgents.add(agentAdr)

  // ① 删除：`status = removed`（消息词汇的删除语义——信封上没有 deleted 取值）。
  //    立即落地，不等合帧窗口：删除后本地不该再多出正文。
  if (msg.status === NODE_STATUS_REMOVED) {
    S.removed.add(addr)
    S.deltaGen.set(addr, deltaGenOf(addr) + 1)
    dropQueuedDelta(agentAdr, mid)
    try {
      sink.applyTranscriptMessages(agentAdr, [msg])
    } catch (err) {
      logger.error('[transcript-sync]', `删除落地失败：${agentAdr}/${mid}`, err)
    }
    return
  }
  // 同 id 再次出现即恢复生命周期；旧删除墓碑只作废在飞回读，不永久拉黑该地址。
  S.removed.delete(addr)

  // ② 增量帧：窄载荷（只有 `delta`），流式正文的主干道。
  if (typeof msg.delta === 'string') {
    // 代际先于落地推进：回读的判定基准是「正文被写过几次」，与是否合帧无关
    S.deltaGen.set(addr, deltaGenOf(addr) + 1)
    enqueueDelta(agentAdr, mid, msg.delta)
    if (sink.hasMessage(agentAdr, mid)) return
    // 身份未知：增量先落（占位），回读补身份——返回时按代际决定取不取 content
    void readMessage(mountDir, aid, agentAdr, mid, READBACK_REASON.IDENTITY_UNKNOWN)
    return
  }

  // ③ 全量帧：载荷自带正文 ⇒ **零回读**就地落地。
  //    首帧（后端发图里合并后的全量副本）与 `content` 整条替换都走这里。载荷是
  //    权威全文，队列里该 id 的待落地增量必然被它包含 ⇒ 一并丢弃，否则重复追加。
  //    代际照常推进：若此刻有回读在飞，它拿到的快照可能比这份全量旧。
  if (msg.content != null) {
    S.deltaGen.set(addr, deltaGenOf(addr) + 1)
    dropQueuedDelta(agentAdr, mid)
    sink.applyTranscriptMessages(agentAdr, [msg])
    return
  }

  // ④ 状态帧（`llm_state_frame` 剥掉了正文）：本地已有该节点 ⇒ 正文就是权威的
  //    前缀，逐字段合并只迁移状态（`applyTranscriptMessages` 不碰没带的字段），
  //    **零回读**。
  if (sink.hasMessage(agentAdr, mid)) {
    S.deltaGen.set(addr, deltaGenOf(addr) + 1)
    sink.applyTranscriptMessages(agentAdr, [msg])
    return
  }

  // ⑤ 本端缺基线（状态帧 + 身份未知）：回读补齐身份与正文。
  //
  // **例外：骨架是组合节点，从来没有正文。** 后端两处都写死了这一点
  // （`emit_streaming_start`：「Turn 组合节点无正文」；`message_text`：Turn /
  // ToolCall「组合节点，本身无正文」，`vdfs.read` 给它的是**整条消息的 JSON
  // 视图**——而这一帧本身就是同一条消息的序列化，字段一个不少）。于是「回读
  // 补正文」在这类节点上**取不到任何新信息**：`stat` + `read` 两次 IPC 换来一份
  // 帧里已有的东西。
  //
  // 判据是**节点形态**，不是帧的形状——同一形状的状态帧落在正文叶上时，
  // 回读确实能补回本端漏掉的正文，那一次是必要的。这也正是每轮智能体都会多出
  // 一对 `vdfs.read` + `vdfs.read` 的成因（骨架根节点的首帧就是「无正文」）。
  if (isSkeletonKind(nodeKindOf(msg.type))) {
    S.deltaGen.set(addr, deltaGenOf(addr) + 1)
    sink.applyTranscriptMessages(agentAdr, [msg])
    return
  }

  void readMessage(mountDir, aid, agentAdr, mid, READBACK_REASON.MISSING_BASELINE)
}

/**
 * 登记一个智能体挂载目录（幂等）。
 *
 * 进入子智能体空间、或选中该空间里的智能体时调用——那棵子树的 `agent` 挂载
 * 到此才进入视野，其下的消息变更（地址前缀与根那份**不同**）才开始被路由。
 * 已登记的目录重复调用是空操作。
 *
 * 与 `agentNodeSync.registerAgentMount` 是**两个消费端各自的登记**（一个管
 * 智能体节点、一个管转写），名字因此分开：同名的两个函数在接线处要靠别名区分，
 * 而别名正是「谁登记了谁」这件事最容易读错的地方。
 *
 * 解析失败（该挂载下还没有任何智能体 ⇒ 推导不出集合段）返回 `false`，调用方
 * 在新建智能体 / 清单刷新后补一次即可——与引导窗口同一套兜底。
 */
export async function registerTranscriptMount(mountDir: string): Promise<boolean> {
  if (!mountDir || S.mounts.has(mountDir)) return false
  const sink = S.sink
  const generation = S.generation
  let messagesSeg: string
  try {
    messagesSeg = (await ensureAgentScheme(mountDir)).messagesSeg
  } catch (err) {
    if (err instanceof NoAgentForSchemeError) return false
    logger.warn('[transcript-sync]', `智能体挂载目录 ${mountDir} 的转写段未解析`, err)
    return false
  }
  // 解析期间可能已被另一次调用登记（同一个目录并发进入）——后到者不重复挂
  if (S.mounts.has(mountDir) || generation !== S.generation || sink !== S.sink) return false
  S.mounts.set(mountDir, messagesSeg)
  if (sink) attachMount(mountDir, sink)
  logger.info('[transcript-sync]', '登记智能体挂载目录', mountDir)
  return true
}

/** 为一个挂载目录挂订阅（每个目录一份：前缀不同，登记也不同） */
function attachMount(mountDir: string, sink: TranscriptSyncSink): void {
  if (S.subscribedMounts.has(mountDir)) return
  S.subscribedMounts.add(mountDir)
  S.unsubscribes.push(subscribeMount(mountDir, sink))
}

function subscribeMount(mountDir: string, sink: TranscriptSyncSink): () => void {
  const generation = S.generation
  return subscribeAdrChanged(
    // 订阅范围 = 智能体挂载目录的**整棵子树**（消息项在 `<aid>/<集合段>/<项 id>`，
    // 不在直接子节点上，故不能用 directChildren）。
    { prefix: mountDir },
    handleAdrChange,
    () => {
      if (generation !== S.generation || sink !== S.sink) return
      logger.warn('[transcript-sync]', '收到重同步信号，整份重读在途智能体')
      // 先丢弃待落地增量再重读：权威快照会覆盖它们，不丢就会把同一段正文追加两次。
      dropPending()
      // 与「本端已知全部智能体」取并集：seenAgents 只含收到过帧的智能体，断线期间
      // 完全静默的智能体不在其中，仅按它重读会永久漏掉那段正文。
      const targets = new Set([...S.seenAgents, ...(sink.allAgentAdrs?.() ?? [])])
      for (const agentAdr of targets) {
        void Promise.resolve(sink.reload(agentAdr)).catch((err: unknown) =>
          logger.warn('[transcript-sync]', `重读转写失败：${agentAdr}`, err),
        )
      }
    },
  )
}

/**
 * 启动智能体转写同步（先停旧订阅再挂新的 → 进程内天然单订阅）。
 *
 * @param sink 落地目标。**必须显式注入**（生产由应用外壳传 `useAgentsStore()`，
 *   测试可传普通对象）——本模块不认识 Pinia。
 */
export async function startAgentTranscriptSync(sink: TranscriptSyncSink): Promise<void> {
  stopAgentTranscriptSync()
  S.sink = sink
  const generation = S.generation

  // 默认挂载目录（根空间那份）。地址方案是运行期数据（段名是展示名，随后端下发），
  // 解析失败就不订阅：宁可没有订阅，也不要订到一个拼错的 prefix 上。
  let scheme: Awaited<ReturnType<typeof ensureAgentScheme>>
  try {
    scheme = await ensureAgentScheme()
  } catch (err) {
    if (err instanceof NoAgentForSchemeError) return
    logger.error('[transcript-sync]', '智能体挂载目录解析失败，订阅未启动', err)
    return
  }
  if (generation !== S.generation || S.sink !== sink) return
  if (!S.mounts.has(scheme.mountDir)) S.mounts.set(scheme.mountDir, scheme.messagesSeg)
  for (const m of S.mounts.keys()) attachMount(m, sink)
  logger.info('[transcript-sync]', '智能体转写同步已启动', [...S.mounts.keys()])
}

/** 停止智能体转写同步（重复启动 / HMR / 测试时调用） */
export function stopAgentTranscriptSync(): void {
  S.generation += 1
  for (const u of S.unsubscribes) u()
  S.unsubscribes = []
  S.subscribedMounts.clear()
  if (S.flushTimer) {
    clearTimeout(S.flushTimer)
    S.flushTimer = null
  }
  S.pending.clear()
  S.sink = null
  // S.mounts 保留：地址方案与订阅无关，重启动省一次解析（`resetAgentTranscriptSyncForTest` 才清）
  // deltaGen 保留：代际是「路径级」事实，不随订阅生命周期作废
  S.removed.clear()
  S.seenAgents.clear()
}

/** 测试辅助：清空全部内部状态（globalThis 单例跨用例残留时调用） */
export function resetAgentTranscriptSyncForTest(): void {
  stopAgentTranscriptSync()
  S.deltaGen.clear()
  S.removed.clear()
  S.seenAgents.clear()
  S.mounts.clear()
}
