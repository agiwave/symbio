/**
 * 会话状态管理（Pinia）
 *
 * ## 多会话缩略窗口架构
 *
 * - 每个 session 都有独立的状态空间（`sessionMessages[id]` / `sessionStatuses[id]`）
 * - 左侧列表项 = 缩略卡片：实时显示"最后一条消息预览 + 状态点"
 * - 中间主区 = 详细窗口：单一 activeId 详细渲染（与现有行为一致）
 * - 所有数据（历史 + 流式）都写入 store，组件**只读** — 消除切换赛跑
 *
 * ## 状态来自节点，也来自**一条**通道
 *
 * 会话的运行态是**会话节点的属性**（`status` + `attributes.outcome` / `.error`），
 * 随 `<根>/session/<sid>` 上的变更**带全量节点视图**下发（`data` = `VdfsNode`，
 * 与 `stat` 同一构造点），消费端零回读就地落定。因此本 store 不订阅任何事件通道、
 * 也不需要「防乱序」缓冲——状态是幂等的全量视图，变更可丢、可重放。
 *
 * 会话域只有一条实时通道（`event_bus` 的 `vdfs` 频道）。订阅与收敛不在本文件：
 * 会话节点归 `stores/sessionNodeSync.ts`、消息项归 `stores/sessionTranscriptSync.ts`，
 * 由应用外壳（`MainLayout`）显式启动；本 store 只提供状态与收敛动作，
 * 因此可被独立构造与测试。
 *
 * 规范见 `../../../../crates/symbio-plugin-session/src/docs/105-node-state-streaming.md`。
 *
 * ## 关键状态
 *
 * - `list`           : SessionListItem[]（来自后端 list + 本地状态镜像合并）
 * - `sessionSpace`   : 当前空间的**会话挂载目录**（根空间 `<根>/session`；
 *                      子智能体空间 `<根>/subagent/<id>/session`）——「会话住在哪个
 *                      空间」是地址的一部分，清单 / 新建 / 发送都按它寻址
 * - `sessionMounts`  : 会话 id → 它所在的挂载目录（按 id 反查空间，供叶子操作用）
 * - `activeId`       : 当前"详细窗口"展示的会话（**地址末段**；地址见 `activeAddr`）
 * - `activeAddr`     : 当前会话的完整地址 = `<挂载目录>/<id>`（输入 / 读取的落点）
 * - `sessionMessages`: 实时 messages map，key 是 sessionId，value 是 `{msgId: ChatNode}`
 *                      写入：`sessionTranscriptSync`（VDFS 变更消费端）与 loadMessages
 *                      读取：ModelChatPanel（详细）
 * - `sessionStatuses`: 实时状态，key 是 sessionId
 *                      写入：`applySessionState`（节点视图帧）/ send 的乐观置位
 *                      读取：会话列表项状态展示（`<根>/session` 实例）
 *
 * **键为什么仍是 `sid` 而不是地址**：会话 id 由后端生成为短 guid
 * （`plugin/vdfs_provider.rs::new_session_id`），跨空间全局唯一——于是「同一个
 * 会话」在 store 里只有一份状态，而「它在哪个空间」作为**寻址信息**单独记在
 * `sessionMounts` 上。把键换成地址不会多解决任何问题，只会让每个消费方都要先
 * 解析一次地址才能查表。
 */

import { defineStore } from 'pinia'
import { computed, ref, shallowRef } from 'vue'
import {
  listSessions,
  deleteSession as apiDeleteSession,
  updateSession,
  readSessionTranscript,
  deleteMessage as apiDeleteMessage,
  updateMessage as apiUpdateMessage,
  sessionListItemOf,
  type SessionListItem,
  type SessionMetadata
} from '@/services/session'
import { writeVdfs, runVdfsAction, listVdfs } from '@/services/vdfs'
// 档位序取自契约层（`SESSION_RISK_LEVELS` 的顺序即「从松到严」）——本 store
// 只做比较，不重新声明档位。
import { riskRankOf } from '@/schemas/session_meta'
import {
  VDFS_ACTION_ABORT,
  chimeKindOfOutcome,
  isWorkingStatus,
  parseVdfsSessionAddr,
  sessionRuntimeOf,
  vdfsInboxAddr,
  vdfsSessionAddr,
  type VdfsItem,
  type VdfsNode,
} from '@/schemas/vdfs'
import { setLastWorkdir, getLastWorkdir } from '@/services/plugin'
import { useSessionUiStateStore } from './sessionUiState'
import { publishVdfsChangedLocal } from '@/services/eventBus'
import { ensureSessionMountDir, ensureSessionScheme } from '@/services/vdfsScheme'
import { playCompletionChime } from '@/services/completionChime'
import { READBACK_REASON } from '@/services/readback'
import { logger } from '@/utils/logger'
import { useToast } from '@/composables/useToast'
import {
  NODE_STATUS_ABORTED,
  NODE_STATUS_COMPLETED,
  NODE_STATUS_REMOVED,
  type ChatNode,
} from '@/schemas/chat_node'
import type { ImageAttachment } from '@/types'
// 消息转写规则（纯逻辑）：增量追加 / 水合 / 预览 / 排序 / 截断
import {
  appendContent,
  hydrateTranscript,
  previewOf,
  sortTranscript,
  truncateIdsFrom,
} from './sessionTranscript'
// 骨架惰性重取账本（[] 前端半）：水合时回放「已释放」——全量快照会把被本地
// 摘掉的子树带回来，账本说它折叠着就得再摘一次（「跨刷新保留」的后半句）。
import { useReleasedSkeletonsStore, subtreeOf } from './skeletonLazy'
// wire 五值形态在**唯一落地口**折叠成呈现键：store 里的 `type`
// 从此只可能是呈现词表，下游（渲染 / 判定）不再接触 wire 词。
import { messageTypeOf } from '@/registry/messageTypes'
// 会话实时状态的派生规则（纯逻辑）：清单条目 / 运行态 / 选项回填
import {
  listItemPatchOf,
  liveStatusPatchOf,
  mergeListWithLive,
  modeRiskBackfillOf,
  titleOf,
  workdirOf,
  type SessionMode,
  type SessionRiskLevel,
} from './sessionLive'
import { useSessionLiveState } from './sessionLiveState'

// 对外类型契约保持原路径（消费方一直从 `@/stores/sessions` 取）
export type { SessionLiveStatus } from './sessionLive'
// 排队中的用户消息（「待发送」气泡的形状）——契约在 sessionInboxSync，此处 re-export
export type { InboxEntry } from './sessionInboxSync'
import type { InboxEntry } from './sessionInboxSync'

/** 单个 session 的实时状态（用于缩略卡展示）—— 定义见 `./sessionLive`，此处仅经上方 re-export 暴露 */

export const useSessionsStore = defineStore('sessions', () => {
  // 列表（来自后端 list + 本地状态镜像）
  const list = ref<SessionListItem[]>([])
  /** 会话状态代际：清单请求期间发生的新迁移必须晚于该请求的快照。 */
  const sessionStateRevisions = new Map<string, number>()
  const deletedSessionIds = new Set<string>()
  let listRequestSequence = 0
  const transcriptLoadSequences = new Map<string, number>()
  const transcriptMutations = new Map<string, Map<string, number>>()
  let transcriptMutationClock = 0
  const inboxLiveRevisions = new Map<string, number>()
  const inboxLoadSequences = new Map<string, number>()
  const inboxRemovedIds = new Map<string, Set<string>>()
  function touchSessionState(id: string): void {
    sessionStateRevisions.set(id, (sessionStateRevisions.get(id) ?? 0) + 1)
  }
  const activeId = ref<string | null>(null)
  const loading = ref(false)
  const error = ref<string | null>(null)

  // ===== 空间维度（「会话住在哪个空间」是地址的一部分） =====
  //
  // 会话挂载目录**不是唯一的一份**：根空间是 `<根>/session`，子智能体空间是
  // `<根>/subagent/<id>/session`（一棵完整子树，内部有自己的 `session` 挂载）。
  // 清单读哪个目录、新建写哪个目录、发送落在哪个 inbox，全都由它决定。
  //
  // 它**不是**「上次选中的会话的空间」那么简单——它同时是「我现在在哪个空间」，
  // 因此有两个写入方，语义一致：选中一项（`selectSession`，从地址解析出来）与
  // 进入一个会话挂载目录（`setSessionSpace`，由工作台按当前目录声明）。
  /** 当前空间的会话挂载目录；空串 = 还没解析（一律回退默认挂载目录） */
  const sessionSpace = ref<string>('')
  /**
   * 会话 id → 它所在的挂载目录。
   *
   * 为什么要按 id 反查而不是只用 `sessionSpace`：`list` 是**异步**收敛的，
   * 切换空间期间旧条目仍在表里，而叶子操作（读 / 删 / 改 / 清空）可能正落在那
   * 一条上。反查表让「这个会话属于哪个空间」成为一个**已确定的事实**，而不是
   * 一个「现在正好在哪个空间」的猜测。
   */
  const sessionMounts = ref<Record<string, string>>({})

  /**
   * **不在本空间清单里**的会话的节点自述（id → 清单项）。
   *
   * 目前唯一的来源是子会话：它住在父会话内部的清单目录下
   * （`<挂载目录>/<父会话>/subsession/<子>`），后端的清单只扫挂载目录的直接子目录，
   * 因此它**永远不会**出现在 `list` 里。可详情页选中它时，面板要的 `workdir` /
   * 标题 / 运行态全在清单项上（`activeWorkdir` 等一律从 `activeListItem` 取）——
   * 不登记这一份，面板就会退化成「请先选工作目录」，转写明明读到了也不显示。
   *
   * 与 `list` 分开存是**故意的**：往 `list` 里塞一条不属于本空间的会话，会让
   * 「清单」这一事实变成两种来源的拼合（而后端清单仍是唯一真相）。这里只是
   * 「选中项的详情自述」，用完即弃，随下一次选中被覆盖。
   */
  const offListSessions = ref<Record<string, SessionListItem>>({})

  /**
   * 某会话的挂载目录（叶子操作的寻址依据）。
   *
   * 反查不到时回退 `sessionSpace`——那是「用户此刻所在的空间」，比恒回退根空间
   * 更接近事实（子空间里的会话地址就该是子空间的）。`undefined` 交给
   * `services/session` 回退默认挂载目录。
   */
  function mountDirOf(id: string): string | undefined {
    return sessionMounts.value[id] || sessionSpace.value || undefined
  }

  /** 记住一批会话所在的挂载目录（清单刷新 / 新建时调用） */
  function rememberMounts(ids: string[], mountDir: string): void {
    if (!mountDir || ids.length === 0) return
    const next = { ...sessionMounts.value }
    let changed = false
    for (const id of ids) {
      if (next[id] !== mountDir) {
        next[id] = mountDir
        changed = true
      }
    }
    if (changed) sessionMounts.value = next
  }

  /**
   * 声明「当前空间」= 这个会话挂载目录（幂等）。
   *
   * 由工作台在**当前目录自身声明可新建 `ext = session`** 时调用——判据与
   * `vdfsScheme.ensureSessionMountDir` 认出根挂载用的是同一个（「能新建会话的
   * 目录就是会话挂载」），因此这里不需要任何段名字面量。
   *
   * 变化时清空清单并重拉：清单是**空间内**的事实，换了空间旧的就不该继续显示
   * （否则两个空间的会话会混在一张表里，而它们的 id 空间互不相干）。
   */
  function setSessionSpace(mountDir: string): void {
    if (!mountDir || mountDir === sessionSpace.value) return
    sessionSpace.value = mountDir
    list.value = []
    activeId.value = null
    void refreshList()
  }

  // 标题缓存（id -> title）
  const titles = ref<Record<string, string>>({})

  // 最近一次使用的 workdir（用于新建会话时自动填充）
  const lastUsedWorkdir = ref<string | null>(null)

  // ===== 新建模式（无 id 详情）：首条消息发送时才真正创建会话（懒创建） =====
  //
  // 新建态不创建节点、清单不更新；用户发送首条消息时经
  // `createSessionWithFirstMessage` **原子地**建会话 + 把首条消息排进下面的邮箱。
  // 新会话面板（ModelChatPanel）挂载后消费（按 id 匹配），完成「建会话 + 发首条
  // 消息」的闭环。
  //
  // 为什么必须是邮箱（而不是 prop 逐级传）：生产者在 `Session`（草稿详情）里，
  // 消费者是**创建成功后才被选中、才挂载**的另一个组件——消费者此刻还不存在，
  // 没有可传的对象。故只能经由 store 这个双方共同祖先转交。
  //
  // 为什么必须原子（而不是「先 create 再赋值」两步）：队列项的 `id` 必须等于
  // 刚建出来的 `id`。两步写法下这条不变式由调用方的局部变量维持，漏第二步就是
  // 静默丢首条消息；收进 store 后此不变式无法被破坏。

  /**
   * 排队中的首条消息：文本 + 可选的图片附件。
   *
   * **所有权契约**：附件的 `thumbnailUrl` 是 `URL.createObjectURL` 出来的
   * object URL，所有权随载荷从「草稿输入区」转移到本邮箱，再转移到消费它的会话
   * 面板。转移链上的任何一环**都不得 revoke**——只有最终发送者（ModelChatPanel
   * 的 `handleSend`）在消息发出后才 revoke。提前 revoke 会让预览图变成裂图。
   */
  interface PendingFirstMessage {
    /** 队列项属于哪个会话（= 刚创建出来的会话 id） */
    id: string
    text: string
    images?: ImageAttachment[]
  }

  const pendingFirstMessage = ref<PendingFirstMessage | null>(null)

  /** 取出属于 sessionId 的排队首条消息（取出即清除；不匹配返回 null） */
  function consumePendingFirstMessage(sessionId: string): PendingFirstMessage | null {
    const p = pendingFirstMessage.value
    if (!p || p.id !== sessionId) return null
    pendingFirstMessage.value = null
    return p
  }

  // 会话运行模式（auto / interactive），按 sessionId 记忆，切换会话不丢
  // 与 agent_id/provider_id/risk_level 同级别：持久化到 session.metadata.mode
  const sessionModes = ref<Record<string, SessionMode>>({})
  // 会话执行风险等级（low / medium / high），按 sessionId 记忆，切换会话不丢
  // 与 agent_id/provider_id/mode 同级别：持久化到 session.metadata.risk_level
  const sessionRiskLevels = ref<Record<string, SessionRiskLevel>>({})

  // ── 多会话实时状态 ──
  // 每个 session 一份独立的 messages 字典（key: msgId, value: ChatNode）
  // 用 shallowRef + 手动 triggerRef 保证响应式而不深 watch
  const sessionMessages = shallowRef<Record<string, Record<string, ChatNode>>>({})
  const sessionSeq = ref<Record<string, number>>({})

  // ── 收件箱（排队中的用户消息） ──
  //
  // 与 `sessionMessages` 分开两张表，因为它们是**两个集合**：转写里是已落库的
  // 消息，这里是还没被消费的待发消息（ inbox）。同一条用户消息先在这
  // 里、被消费后换到转写里——**id 不变**，所以是「换位置」不是「多一条」。
  //
  // 值就是展示所需的全部（地址末段即身份 + 后端给的预览文案），不做成
  // `ChatNode`：帧里本来就没有正文，硬造一个空壳只会诱导下游去读不存在的字段。
  const inboxItems = shallowRef<Record<string, InboxEntry[]>>({})

  // 实时状态的落地层（状态 / 错误 / 告警三张表与唯一变更通道）按职责拆去
  // `./sessionLiveState`；同名解构进来，使调用点零改动。
  const {
    sessionStatuses,
    isSessionWorking,
    isSessionFailed,
    getSessionStatus,
    getSessionStaleReason,
    newLiveStatus,
    commitStatuses,
    updateStatus,
    putStatus,
    getSessionError,
    setSessionError,
  } = useSessionLiveState()

  // 转写版本号：每次 `commitMessages` 提交 +1。
  //
  // 消费方（ModelChatPanel）只 watch 这一个**浅值**，不必 deep watch 整棵消息树——
  // 深 watch 在流式期间每个 token 都要遍历整棵树，是端到端 O(n²) 的主因。
  const transcriptVersion = ref(0)

  /**
   * 提交一份新的 messages 映射 —— **唯一**写入口（版本号在此统一推进）。
   *
   * 收口的意义：版本号不会漏加，也不会有第二个地方绕过它直接写。
   */
  function commitMessages(next: Record<string, Record<string, ChatNode>>): void {
    sessionMessages.value = next
    transcriptVersion.value += 1
  }

  /**
   * 对某个会话的消息字典做一次变更并提交 —— **唯一的变更通道**。
   *
   * 「展开外层 → 展开本会话 → 改 → 塞回 → `commitMessages`」这五步此前在六处
   * 各写一遍（写一条 / 合并 patch / 删单条 / 删一批 / 从某条起截断 / 回滚），
   * 每处都得自己记得调 `commitMessages`——漏一次就是版本号不推进、视图不刷新，
   * 而且这种漏法**不报错**（只是界面悄悄不更新）。
   *
   * 收敛到这里之后，调用方只写「这一步要改什么」：`mutate` 直接改传入的字典，
   * 或返回一份新的（返回 `undefined` 表示已在原地改完）。
   */
  function updateMessages(
    sessionId: string,
    mutate: (cur: Record<string, ChatNode>) => Record<string, ChatNode> | void,
  ): void {
    if (!sessionId) return
    const next = { ...sessionMessages.value }
    const cur = { ...(next[sessionId] || {}) }
    next[sessionId] = mutate(cur) ?? cur
    commitMessages(next)
  }


  /** 当前主 API：返回 messages 数组形式（按 seq 排序；缺失 seq 时回退 timestamp）。
   *  转写树由调用方按 `parent_id` 组装；本函数只做「字典 → 有序列表」这一次投影。 */
  function getSessionMessages(id: string): ChatNode[] {
    return sortTranscript(Object.values(sessionMessages.value[id] || {}))
  }


  /**
   * 应用**一批**消息帧到本地转写图 —— **唯一**的消息落地口（后端 `Transcript::apply`
   * 的前端镜像）。转写实时流、乐观本地回显、编辑消息都走这一条路径。
   *
   * 单条帧也走这里（传长度 1 的数组，见 `applyTranscriptMessage`）。批处理的收益
   * 落在**提交次数**上：一批 N 帧只做**一次**字典拷贝与**一次**版本号推进，
   * 于是视图侧只重建一次消息树。而每帧的语义仍**逐条**应用，顺序与单帧时完全一致。
   *
   * ## 帧就是一整条消息，语义全在字段上
   *
   * | 帧里有什么 | 本地发生什么 |
   * |---|---|
   * | `delta` | 追加到该节点正文尾部（该内容的首次传输） |
   * | `content` | 整条替换该节点正文（幂等） |
   * | `status = removed` | 就地移除该节点 |
   * | `status`（其余） / `error` | 状态迁移 |
   * | 身份字段 / `meta` / `seq` / `timestamp` | 有则合并（发射端持有当前完整值） |
   *
   * 未知 id 用帧内信息建占位再合并——**帧自给自足**，不依赖任何先行帧。这正是旧
   * 协议「`append` 要求目标已存在」那条特例被删除的原因：帧自己带着建立它所需的
   * 一切，无需再从节点 `type` / `role` 反推「该追加还是该替换」。
   *
   * ## 协议违例：同帧既带增量又带完整正文
   *
   * 该拼接还是该替换？语义不可判定，报错丢弃——与后端写入点（`Transcript::apply`）
   * 同一条判据，报错留痕便于定位协议漂移。**只丢这一帧**，同批其余帧照常应用。
   *
   * ## `seq` 的两条规则（顺序锚点不得被写入动作破坏）
   *
   * 1. **载荷带 `seq`（后端权威）**：原样采用，并把本地续接游标抬到不低于它——
   *    游标若落后于已观测到的后端序号，下一条本地消息会被排到它**前面**；
   * 2. **载荷不带 `seq`**（落库前无序号）：新节点按本地游标接在末尾；
   *    **已存在的节点保留原序号**——否则任何一次"不带 seq 的更新"（状态迁移 /
   *    压缩后重发）都会把消息顶到列表末尾。
   */
  function markTranscriptMutations(sessionId: string, messageIds: string[]): void {
    if (messageIds.length === 0) return
    const mutations = transcriptMutations.get(sessionId) ?? new Map<string, number>()
    for (const id of messageIds) mutations.set(id, ++transcriptMutationClock)
    transcriptMutations.set(sessionId, mutations)
  }

  function applyTranscriptMessages(sessionId: string, messages: ChatNode[]): void {
    if (!sessionId || messages.length === 0) return

    // 先剔除必然无副作用的帧（协议违例）；全被剔除时不提交，
    // 免得为一批错误帧白拷贝整份字典、白推一次版本号。
    const effective: ChatNode[] = []
    for (const message of messages) {
      if (!message.id) continue
      if (message.delta != null && message.content != null) {
        logger.error(
          'sessions',
          `[applyTranscriptMessages] 协议违例：节点 ${message.id} 同帧携带 delta 与 content（增量/全量语义互斥），帧丢弃`,
        )
        continue
      }
      effective.push(message)
    }
    if (effective.length === 0) return
    // 写入代际也记录幂等删除：本地尚无该 id 的 removed 仍必须作废在飞旧快照。
    markTranscriptMutations(sessionId, effective.map((message) => message.id))

    // 全是空操作时不提交：`updateMessages` 会白拷贝整份字典并推一次版本号，
    // 而「删除一个本地不存在的节点」正是幂等收口的常见路径（截断删除会连带
    // 发出一串这样的帧）。判据逐帧独立，故 [新建 X, 删除 X] 这种同批组合仍会提交。
    const cur0 = sessionMessages.value[sessionId]
    const actionable = effective.some(
      (m) => m.status !== NODE_STATUS_REMOVED || Boolean(cur0?.[m.id]),
    )
    if (!actionable) return

    let lastMerged: ChatNode | null = null
    updateMessages(sessionId, (cur) => {
      for (const message of effective) {
        // 删除：`status = removed` ⇒ 就地移除该节点（协议里没有 remove 操作）。
        // 不存在时静默跳过——幂等收口的常见路径，不值得为它推一次版本号。
        if (message.status === NODE_STATUS_REMOVED) {
          delete cur[message.id]
          continue
        }

        // 帧自给自足：未知 id 用帧内信息建占位。`existing` 只读、不就地改
        // （浅 ref 原地改不触发更新），所有变更都写进这份新副本。
        let node: ChatNode = { ...(cur[message.id] ?? { id: message.id }) }

        // 身份字段：有则合并（首帧建立身份；重复携带以最后到达为准）。
        if (message.parent_id != null) node.parent_id = message.parent_id
        // 主体同「有则覆盖」：身份的唯一承载点是 `principal.kind`（`role` 已退出
        // wire），流式窄帧不带、终态权威帧带——合并规则两边通用。
        if (message.principal != null) node.principal = message.principal
        if (message.type != null) node.type = messageTypeOf(message)
        // `tool_call_id` 不再上 wire——后端 `#[serde(skip)]`，前端无消费点。
        // 顶层 `name` 已退役——工具名随下面的 meta 合并（meta.tool_name）到位。
        if (message.meta != null) node.meta = message.meta
        // 呈现数据（[] 交互面下发）：后端把「这条长什么样」折进顶层 `title`/`icon`/
        // `actions`，渲染期 `facetsOf` 从节点顶层直读。合并必须与身份字段同口径「有则覆盖」——
        // 否则首帧带来的工具名/图标/可用动作被后续窄帧丢光，界面退回按形态兜底（工具名消失）。
        if (message.title != null) node.title = message.title
        if (message.icon != null) node.icon = message.icon
        if (message.actions != null) node.actions = message.actions
        // 读数行同口径「有则覆盖」：它由后端在
        // 交付出口现算，压缩那条节点终态帧带来，窄增量帧不带 ⇒ 不覆盖掉已有的一格。
        if (message.stats != null) node.stats = message.stats
        // 存储侧权威值（落库后回发的对齐帧）：原样覆盖。
        if (message.seq != null) node.seq = message.seq
        if (message.timestamp != null) node.timestamp = message.timestamp
        // 状态迁移。
        if (message.status != null) node.status = message.status
        if (message.error != null) node.error = message.error
        else if (
          message.status === NODE_STATUS_COMPLETED ||
          message.status === NODE_STATUS_ABORTED
        ) delete node.error
        // 正文：增量追加 / 完整替换，互斥（违例已在上面拒绝）。
        // 图里只留**累积后的 `content`**：`delta` 是传输形态，不是节点形态。
        // 追加规则走纯逻辑层唯一实现（`appendContent`），store 只负责状态落地。
        if (message.delta != null) {
          node = appendContent(node, message.delta)
        } else if (message.content != null) {
          node.content = message.content
        }
        // 顺序锚点：帧未带权威号 ⇒ 新节点按本地游标接在末尾（已存在者保留原号）。
        if (typeof node.seq !== 'number') node.seq = nextSeq(sessionId)

        cur[message.id] = node
        lastMerged = node
        if (typeof node.seq === 'number') raiseSeqFloor(sessionId, node.seq)
      }
    })

    // 同步 status.last_preview（取合并后的 assistant 文本；取不到则不动）
    const preview = lastMerged ? previewOf(lastMerged) : null
    // 走统一变更通道：`last_event_at` 由它推进，写入方不手动维护（与其它写点同口径）
    if (preview !== null) putStatus(sessionId, { last_preview: preview })
  }

  /**
   * 应用**一条**消息帧（单帧入口；语义与批处理完全一致，只是批长为 1）。
   *
   * 保留它是因为相当多调用点是单帧语义（乐观回显、编辑回写），
   * 让它们不必自己包数组。落地实现只有 `applyTranscriptMessages` 一处。
   */
  function applyTranscriptMessage(sessionId: string, message: ChatNode): void {
    applyTranscriptMessages(sessionId, [message])
  }

  /**
   * 本地转写图里是否已有这条消息。
   *
   * 消费端（`stores/sessionTranscriptSync.ts`）的 `delta` 分派判据：id 已知 ⇒
   * **零回读**直接追加（流式热路径）；id 未知 ⇒ 先落增量再回读身份。
   * 放在 store 是因为「本地有没有」只有这里有——它就是那张消息字典本身。
   */
  function hasMessage(sessionId: string, messageId: string): boolean {
    return Boolean(messageId && sessionMessages.value[sessionId]?.[messageId])
  }

  /**
   * 把本地续接游标抬到不低于 `seq`（只升不降）。
   *
   * 游标语义是"已分配过的最大序号"，因此收到一个更大的后端序号时必须跟上；
   * 收到更小的（压缩把序号挪到被压内容的槽位上）则**不动**——那正是"游标在前、
   * 后端序号在后"的正常情形，压回去只会让后续本地消息撞号。
   */
  function raiseSeqFloor(sessionId: string, seq: number) {
    const cur = sessionSeq.value[sessionId] ?? 0
    if (seq <= cur) return
    sessionSeq.value = { ...sessionSeq.value, [sessionId]: seq }
  }

  function nextSeq(sessionId: string): number {
    const cur = sessionSeq.value[sessionId] ?? 0
    const n = cur + 1
    sessionSeq.value = { ...sessionSeq.value, [sessionId]: n }
    return n
  }




  /** 清空某个 session 的实时状态（删除时调用） */
  function dropSessionState(sessionId: string) {
    transcriptMutations.delete(sessionId)
    transcriptLoadSequences.set(sessionId, (transcriptLoadSequences.get(sessionId) ?? 0) + 1)
    const mnext = { ...sessionMessages.value }
    delete mnext[sessionId]
    commitMessages(mnext)
    const snext = { ...sessionStatuses.value }
    delete snext[sessionId]
    commitStatuses(snext)
    const inext = { ...inboxItems.value }
    delete inext[sessionId]
    inboxItems.value = inext
    // 惰性重取账本同批清偿：会话没了，它的「已释放骨架」条目永远等不到展开——
    // 留着只会在同 id 复用时把新骨架误判成已释放。
    useReleasedSkeletonsStore().forgetSession(sessionId)
  }

  /**
   * 把后端拉来的历史**合并**进 store 的实时缓存（loadMessages 调用）。
   *
   * 合并规则（保留谁 / 丢弃谁 / `seq` 怎么分配）全部在
   * `sessionTranscript.hydrateTranscript` —— 那是「快照 vs 在途节点」的唯一判据实现。
   *
   * ## 惰性重取账本在这里回放（[] 前端半）
   *
   * 全量快照会把**本地已释放**的骨架子树一并带回来（后端从不知道前端释放过）。
   * 账本（localStorage）说某骨架折叠着，就在合并后再摘一次它的子树——否则
   * 「跨刷新保留」只留在 localStorage 里，界面上的子树却全须重新长出来，
   * 折叠 chip 的计数也与实际持有对不上。顺带清偿**骨架已不在**的条目：
   * 会话被截断 / 删除后那些条目永远不会再被展开，留着只会让账本单调增长，
   * 并在同 id 复用时把新骨架误判成「已释放」。
   */
  function hydrateFromHistory(sessionId: string, messages: ChatNode[]) {
    const { map, waitingApproval, lastSeq } = hydrateTranscript(
      messages,
      sessionMessages.value[sessionId] || {},
    )
    const released = useReleasedSkeletonsStore()
    const byMid = released.ledger[sessionId]
    if (byMid) {
      const values = Object.values(map)
      for (const mid of Object.keys(byMid)) {
        if (map[mid] == null) {
          // 骨架自身已不在（被截断 / 换过 id）⇒ 清偿该条目
          released.forget(sessionId, mid)
          continue
        }
        for (const n of subtreeOf(values, mid, 'all')) delete map[n.id]
      }
    }

    commitMessages({ ...sessionMessages.value, [sessionId]: map })
    // 续接游标取"已分配 seq 的最大值"，保证下一轮 nextSeq 严格递增。
    sessionSeq.value = { ...sessionSeq.value, [sessionId]: lastSeq }

    // 只还原"等待审批"（它由转写派生，是**消息**节点的属性）。
    // 「上一轮失败」不在此还原：它是**会话节点**的状态（`status == 'failed'`），
    // 由 `list` 快照 / 节点变更落定——从消息历史反推会造出第二份真相，
    // 且与节点状态可能不一致（历史里有失败骨架 ≠ 会话当前处于失败态）。
    // 缺省状态由通道给（`last_event_at` = 当前时刻）——历史里没有状态条目时，
    // 若写成 0 会被 `getSessionStaleReason` 立刻判成「状态已过期」。
    updateStatus(sessionId, (cur) => ({ ...cur, is_waiting_approval: waitingApproval }))
  }

  /** 读取会话运行模式（默认 interactive） */
  function getSessionMode(id: string): SessionMode {
    return sessionModes.value[id] || 'interactive'
  }

  /** 读取会话执行风险等级（默认 medium） */
  function getSessionRiskLevel(id: string): SessionRiskLevel {
    return sessionRiskLevels.value[id] || 'medium'
  }

  /**
   * 从清单项回填会话级选择（mode / risk_level）到 store map。
   *
   * 合法取值判定在 `sessionLive.modeRiskBackfillOf`；本函数只负责写回 ref。
   */
  function backfillSessionMaps(items: SessionListItem[]) {
    const { modes, risks } = modeRiskBackfillOf(items)
    if (Object.keys(modes).length > 0) {
      sessionModes.value = { ...sessionModes.value, ...modes }
    }
    if (Object.keys(risks).length > 0) {
      sessionRiskLevels.value = { ...sessionRiskLevels.value, ...risks }
    }
  }

  /**
   * 把一次 `session.metadata` 补丁镜射到本地（后端浅合并语义）。
   *
   * 供**会话选项栏**使用：选项选择统一经 `vdfs/write(<根>/session/<id>,
   * {"metadata": {…}})` 落库（后端 `Session::merge_metadata_object` 是浅合并的
   * 唯一实现），
   * 本方法让前端无需等待资源变更事件往返即可收敛本地视图（`activeWorkdir`、
   * mode/risk 回退取值、最近使用目录）。它不含选项语义——只是「metadata 浅合并」
   * 的本地镜像，故任何带 metadata 补丁的调用方都可复用。
   *
   * 为什么不能省掉它、只等后端事件：`sessionNodeSync` 对 `updated` 是**防抖重拉
   * 清单**（800ms），让按钮上的当前值等一个往返才更新是可见的迟钝。
   */
  function applySessionMetadataPatch(id: string, patch: Record<string, unknown>) {
    const idx = list.value.findIndex((s) => s.id === id)
    if (idx < 0) return
    const cur = list.value[idx]
    const metadata = { ...(cur.metadata || {}), ...patch } as SessionMetadata
    list.value[idx] = { ...cur, metadata }
    backfillSessionMaps([list.value[idx]])
    // workdir 的既有副作用：最近使用目录（作为新建会话的默认目录）
    const wd = metadata.workdir
    if (typeof wd === 'string' && wd) {
      setLastWorkdir(wd)
      lastUsedWorkdir.value = wd
    }
  }

  /**
   * 会话 metadata 的**唯一写入实现**（后端 `vdfs/write` 浅合并 + 本地镜射）。
   *
   * ## 为什么从选项栏下沉到这里
   *
   * 写口此前只有 `useSessionOptionBar.save` 一处，于是「改会话 metadata」被绑在
   * **选项栏这个 UI 机制**上：任何在会话层面改一个字段的动作（例如「本会话放行」
   * 把风险阈值抬一档）都得先拿到选项栏实例，否则只能自己再写一遍 `updateSession`
   * + 本地镜射——那就是第二份实现，而两份之后迟早分叉（「选项栏改生效、别的入口
   * 改不生效」这类只在一条路径上出现的行为差异，恰好没有测试会覆盖）。
   *
   * 层次因此调平：本函数是**写**（浅合并的唯一前端实现），`useSessionOptionBar`
   * 是「字段值 + 草稿缓冲 + 禁用态」的语义层，两者之上不再有第三条路。
   *
   * ## 先写后镜射
   *
   * 顺序不可颠倒：先镜射后写会造成「界面已经变了、后端没变」，而那条歧义要等
   * 用户下次操作（或重启）才暴露。写失败直接抛出，由调用方决定怎么提示。
   */
  async function patchSessionMetadata(
    id: string,
    patch: Record<string, unknown>
  ): Promise<void> {
    await updateSession(id, patch as SessionMetadata)
    applySessionMetadataPatch(id, patch)
  }

  /**
   * 「本会话放行」：把会话的执行阈值抬到 `level`（**只抬不降**）。
   *
   * ## 为什么抬阈值就够，不必新增一条授权事实
   *
   * 阈值的语义是「比它更危险才问」（后端 `CapabilityRiskLevel::approval_basis`），
   * 它本来就住在会话 metadata 里、由后端解析成 `ctx[RISK_LEVEL]` 交给授权级联。
   * 因此「这个会话里同档的调用别再问了」= 抬一次阈值，**不新增任何事实**：
   * 这一次调用的 `authz.granted` 仍由用户对它的批准写。
   *
   * 粒度的代价要说清：抬档放过的是**整档**（含同档别的工具），不是「这一个
   * 工具」。按工具免问是另一档动作（审批卡上的「永久放行」，写 sandbox 插件
   * 按沙箱档案隔离保存的授权清单，走 `sandbox/grant`），两者的作用域与撤销方式
   * 都不同——这里只做**本会话**这一格。
   *
   * ## 只抬不降
   *
   * 本动作的用途是**减少打扰**；降阈值（更严格）是用户在选项栏里的显式选择，
   * 不该由一次批准顺手做掉。已经是该档或更宽时直接返回、**不写**——一次无意义
   * 的 metadata 写会广播一次资源变更，让会话清单白重拉一遍。
   */
  async function raiseSessionRiskLevel(
    id: string,
    level: SessionRiskLevel
  ): Promise<SessionRiskLevel> {
    const cur = getSessionRiskLevel(id)
    if (riskRankOf(level) <= riskRankOf(cur)) return cur
    await patchSessionMetadata(id, { risk_level: level })
    return level
  }

  // ---- 计算属性 ----
  const activeListItem = computed(
    () =>
      list.value.find((s) => s.id === activeId.value) ||
      // 不在本空间清单里的会话（子会话）：用选中时登记的节点自述顶上，
      // 否则 `activeWorkdir` / 标题 / 运行态全部退化成「未知」。
      offListSessions.value[activeId.value ?? ''] ||
      null
  )

  /**
   * 当前会话的**完整地址**（`<挂载目录>/<id>`）——输入与读取的唯一落点。
   *
   * 会话在前端的身份是地址而不是裸 id（两个空间里可以有同名 id）。`activeId`
   * 保留下来是因为 store 的状态字典仍以 id 为键（见模块头「键为什么仍是 sid」），
   * 但**跨进程的每一次寻址都必须用这个地址**：发言写 `<activeAddr>/inbox`、
   * 中止动作打在 `activeAddr` 上、读转写读 `activeAddr`。
   */
  const activeAddr = computed(() => {
    const id = activeId.value
    if (!id) return ''
    const dir = mountDirOf(id)
    return dir ? vdfsSessionAddr(dir, id) : ''
  })
  const activeTitle = computed(() => {
    if (!activeId.value) return '会话'
    // 标题按**同一判别顺序**取：缓存（新建 / 重命名时就地写过）→ 清单项的标题，
    // 清单项的标题由 `titleOf` 给（`metadata.title` 优先，回退节点名）。
    // 回退节点名这一条是子会话要的：它不在清单里，节点自述的 `title` 就是它的名字。
    const fromItem = activeListItem.value ? titleOf(activeListItem.value) : ''
    return titles.value[activeId.value] || fromItem || '新对话'
  })
  const activeWorkdir = computed(() => {
    const m = activeListItem.value?.metadata
    return (m?.workdir as string | undefined) || undefined
  })
  /**
   * 当前会话是否**在本空间清单里**。
   *
   * 面板据此区分两种「没有工作目录」：清单里的会话没有工作目录 ⇒ 该让它先挑一个
   * 工作区（那是「在这里干活」的前提）；**不在清单里**的会话（子会话，它住在父
   * 会话内部的清单目录下，后端清单永远不会列它）⇒ 它是一段**已经跑完的转写**，
   * 没有工作区可挑——拿「请先选工作目录」挡住它，这段转写就永远看不到了。
   */
  const activeSessionListed = computed(() => {
    const id = activeId.value
    return Boolean(id && list.value.some((s) => s.id === id))
  })
  const isActiveWorking = computed(() => isWorkingStatus(activeListItem.value?.status))
  const runningCount = computed(() => list.value.filter(s => isWorkingStatus(s.status)).length)

  // ---- 操作 ----

  /** 刷新会话列表（合并持久化 + 实时状态） */
  async function refreshList() {
    const request = ++listRequestSequence
    const requestedSpace = sessionSpace.value
    const deletedAtStart = new Set(deletedSessionIds)
    loading.value = true
    error.value = null
    try {
      const mountDir = requestedSpace || undefined
      const revisionsAtStart = new Map(sessionStateRevisions)
      const items = await listSessions(undefined, mountDir)
      const dir = mountDir ?? (await ensureSessionMountDir())
      if (request !== listRequestSequence) return
      if (requestedSpace
        ? sessionSpace.value !== requestedSpace
        : sessionSpace.value !== '' && sessionSpace.value !== dir) return

      const deletedDuringRequest = new Set(
        [...deletedSessionIds].filter((id) => !deletedAtStart.has(id)),
      )
      const visibleItems = items.filter((it) => !deletedDuringRequest.has(it.id))
      const changedIds = new Set(
        [...new Set([
          ...revisionsAtStart.keys(),
          ...sessionStateRevisions.keys(),
          ...visibleItems.map((it) => it.id),
          ...list.value.map((it) => it.id),
        ])].filter((id) => sessionStateRevisions.get(id) !== revisionsAtStart.get(id)),
      )
      const incomingIds = new Set(visibleItems.map((it) => it.id))
      const locallyAdded = list.value.filter((it) => changedIds.has(it.id) && !incomingIds.has(it.id))
      if (!sessionSpace.value) sessionSpace.value = dir
      rememberMounts(visibleItems.map((it) => it.id), dir)
      if (visibleItems.length > 0) {
        void ensureSessionScheme(dir).catch((e: unknown) =>
          logger.warn('[sessions]', '转写段解析失败', e),
        )
      }
      for (const it of visibleItems) {
        const wd = workdirOf(it)
        if (wd) lastUsedWorkdir.value = wd
        const t = titleOf(it)
        if (t) titles.value[it.id] = t
      }
      backfillSessionMaps(visibleItems)

      const liveStatuses = sessionStatuses.value
      list.value = [...locallyAdded, ...mergeListWithLive(visibleItems, liveStatuses, changedIds)]
      for (const item of list.value) {
        if (locallyAdded.includes(item)) continue
        const live = changedIds.has(item.id) ? liveStatuses[item.id] : undefined
        applySessionState(item.id, {
          ...item,
          title: item.name,
          ...(live
            ? {
                status: live.status,
                outcome: live.outcome,
                error: getSessionError(item.id) ?? undefined,
              }
            : {}),
        }, false)
      }
      for (const id of deletedAtStart) {
        if (!incomingIds.has(id)) deletedSessionIds.delete(id)
      }
    } catch (e) {
      if (request === listRequestSequence && (!requestedSpace || sessionSpace.value === requestedSpace)) {
        error.value = e instanceof Error ? e.message : String(e)
        logger.error('[sessions]', 'refreshList 失败', e)
      }
    } finally {
      if (request === listRequestSequence) loading.value = false
    }
  }

  /**
   * 创建新会话。
   *
   * @param metadata 草稿态（新建会话前）累积的 metadata 补丁——由会话选项栏的
   *   通用缓冲产出（workdir / agent_id / provider_id / mode / risk_level / heartbeat…），
   *   与后端浅合并语义一致，故这里直接透传，前端不解释字段名。
   *   workdir 缺省时回退最近使用目录（`lastUsedWorkdir` → `getLastWorkdir`）。
   *
   * 流程：**经 VDFS 在会话挂载根上写一次**（`create: true`，不给名字）→ 后端生成
   * id 并把 metadata 一并落库 → 本地乐观插入条目（与后端写同一份 metadata，
   * 保证挂载即水合）→ 发布前端 created 事件（后端事件随后幂等收敛）。
   *
   * **写的是「当前空间」的挂载根**（`sessionSpace`），不是恒定的根空间那一个：
   * 在子智能体空间里点「新建会话」必须建到**那个**空间去——否则会话一建出来
   * 就住错了地方，后面发送再对也没用。
   *
   * 「新建」在机制上就是对**目录自身**的一次 `vdfs/write`（见后端
   * `VdfsProvider::write` 的两种目标形态）：id 是 provider 的私有知识，前端不预先
   * 编造——它只需要知道「建在哪」（`<挂载目录>`），名字由后端给。
   */
  async function createSession(metadata?: Record<string, unknown>): Promise<string> {
    const meta = { created_via: 'ui', ...(metadata ?? {}) } as SessionMetadata
    // 兜底顺序：草稿显式选择 > 最近使用目录；lastWorkdir 仅作新建默认。
    if (!meta.workdir) {
      const fallback = lastUsedWorkdir.value ?? getLastWorkdir() ?? undefined
      if (fallback) meta.workdir = fallback
    }

    // 1. 后端生成 id：写会话挂载根 = 「新建一个会话，名字由 provider 定」。
    //    匿名写的回执只给**名字**（`VdfsWriteResponse.name`），地址由调用方拼——
    //    这里要的就是那一段 id。
    //
    //    **可能就是既有会话**：后端按「一工作区一活跃会话」判断，目标工作区已有
    //    活跃会话时不建第二份，直接把它的 id 交回（`created: false`）。前端因此
    //    不需要认识工作区概念——按返回的 id 走同一条流程即可。
    const mountDir = sessionSpace.value || (await ensureSessionMountDir())
    const resp = await writeVdfs(
      mountDir,
      JSON.stringify({ metadata: meta }),
      { create: true }
    )
    const id = resp.name
    if (!id) throw new Error('新建会话未返回名字（provider 未给出新条目名）')
    // 刚建出来的会话住在**当前空间**——记下来，后续每一次寻址都靠它
    rememberMounts([id], mountDir)
    if (!resp.created) {
      // 复用既有会话：它在清单里已经存在，不插本地条目、不初始化空转写，
      // 选中由调用方（`emit('created')`）走机制的「刷新 + 选中」通道完成。
      if (typeof meta.workdir === 'string' && meta.workdir) {
        lastUsedWorkdir.value = meta.workdir
      }
      return id
    }

    // 2. 立即在本地插入"未持久化"条目（与后端写同一份 meta，保证
    //    ModelChatPanel onMounted 从本地 list.metadata 同步水合时拿得到草稿选择）
    const local: SessionListItem = {
      id,
      message_count: 0,
      updated_at: Math.floor(Date.now() / 1000),
      metadata: meta
    }
    list.value = [local, ...list.value]
    deletedSessionIds.delete(id)
    touchSessionState(id)
    titles.value[id] = '新对话'
    activeId.value = id
    // 回填会话级选择（mode / risk_level）到 store map，使选择器即时反映草稿
    backfillSessionMaps([local])

    // 初始化空 messages / status
    const mnext = { ...sessionMessages.value, [id]: {} }
    commitMessages(mnext)
    commitStatuses({ ...sessionStatuses.value, [id]: newLiveStatus() })

    if (typeof meta.workdir === 'string' && meta.workdir) lastUsedWorkdir.value = meta.workdir

    // 前端模式通知：以同构载荷即时告知其他页面（工作台清单等），不等后端事件往返；
    // 信封没有操作枚举——无载荷变更，其他页面按各自语义回读收敛；
    // 后端事件（`vdfs/write` 落库后广播）随后到达，各订阅方幂等收敛
    publishVdfsChangedLocal({ path: vdfsSessionAddr(mountDir, id) })

    // 新建完就有了会话 ⇒ 转写段现在推导得出来了。补一次解析，把「引导窗口」
    // （方案未就绪时转写变更无法路由）在第一次发言之前关掉。
    void ensureSessionScheme(mountDir).catch((e: unknown) =>
      logger.warn('[sessions]', '转写段解析失败（将在下次清单刷新时重试）', e),
    )

    return id
  }

  /**
   * 新建会话并排队其首条消息（懒创建的唯一入口）。
   *
   * 把「建会话」与「排队首条消息」合成**一个原子操作**：队列项的 `id` 由本函数
   * 直接取自 `createSession` 的返回值，故「排队项的 id === 新建出来的 id」这条
   * 不变式不可能被调用方写错（此前是调用方先拿 id、再赋值 `pendingFirstMessage`，
   * 漏第二步即静默丢首条消息）。
   *
   * 失败语义：`createSession` 抛错时邮箱**保持原样**（不会留下指向不存在会话的
   * 半截队列项），调用方保留草稿即可重试。
   */
  async function createSessionWithFirstMessage(
    metadata: Record<string, unknown> | undefined,
    first: { text: string; images?: ImageAttachment[] }
  ): Promise<string> {
    const id = await createSession(metadata)
    pendingFirstMessage.value = { id, text: first.text, images: first.images }
    return id
  }

  /**
   * 选中一个会话。
   *
   * 入参是**会话地址**（`<挂载目录>/<id>`，即详情页拿到的 `VdfsItem.path`）——
   * 「选中哪一项」与「它在哪个空间」在机制上是同一个事实，所以只传一次。
   * 传裸 id 也接受（兼容只碰根空间的调用方）：地址解析不出来时按「当前空间」处理。
   *
   * 从地址里解析出的挂载目录会被记进 `sessionMounts`，于是后续的读取 / 发送 /
   * 删除都落回**同一个空间**——这正是「子空间里选中的会话，消息却发到父智能体」
   * 那条链路的断点所在（地址在组件间传递时被丢成裸名字）。
   *
   * `node` = 那一项的节点自述（详情页手上就有）。**子会话必须传**：它不在挂载目录的
   * `list` 里（住在父会话内部的清单目录下），而 `activeWorkdir` / 标题 / 运行态都从
   * 清单项取——不登记这一份，面板会以为它没有工作目录，转写读到了也不显示。
   */
  async function selectSession(addr: string, node?: VdfsItem | null) {
    const parsed = parseVdfsSessionAddr(addr)
    const id = parsed?.id ?? addr
    if (!id) return
    if (parsed) {
      // 先落空间再落选中：`setSessionSpace` 在空间变化时会清空清单与选中，
      // 顺序反了会把刚设好的 activeId 抹掉。
      setSessionSpace(parsed.mountDir)
      rememberMounts([id], parsed.mountDir)
    }
    // 清单里查不到 ⇒ 按节点自述登记一份（见 `offListSessions`）；查得到就以清单为准，
    // 顺手把旧登记清掉，避免一条过期自述盖住后来的清单。
    // 登记键用**选中的 id**（而不是里的 `item.id`）：本次选中的是谁由地址末段决定，
    // 两者不一致时以地址为准——否则一条不匹配的登记会静默失效，面板又退回「新对话」。
    if (node) {
      const item = sessionListItemOf(node)
      if (item) {
        if (list.value.some((s) => s.id === id)) delete offListSessions.value[id]
        else offListSessions.value[id] = { ...item, id }
      }
    }
    activeId.value = id
    // 同步最近使用目录（仅作新建默认）。
    const wd = activeWorkdir.value
    if (wd) {
      setLastWorkdir(wd)
      return
    }
    // 兜底：该会话从未绑定 workdir（早期会话）时，若存在可用上下文（最近使用目录）
    // 则自动补绑定并持久化，避免"选择已有会话卡在引导选择工作区"。
    //
    // ⚠️ 只对**清单里的会话**做：子会话（不在清单里）是父会话派出去的一段执行记录，
    // 给它补绑一个「最近使用目录」既没有语义，也等于在用户没要求时改写它的 metadata
    // （真事故：点开子会话却把它的 workdir 改成了上一次用过的工作区）。
    if (!activeSessionListed.value) return
    const fallback = lastUsedWorkdir.value ?? getLastWorkdir()
    if (fallback) {
      try {
        await setActiveWorkdir(fallback)
      } catch (e) {
        logger.warn('[sessions]', `为会话 ${id} 兜底补绑 workdir 失败`, e)
      }
    }
  }

  /**
   * 删除会话（连同其全部消息）。
   *
   * 写入入口是 **VDFS**：`delete(<A>)`（`services/session.ts::deleteSession`
   * 只是它的具名包装）。后端 provider 的 `delete` 与曾经的 `session/clear` 路由
   * 共用同一份实现，因此这是一次入口替换，不是第二种删除方式。
   *
   * 「删除前先中止在途轮次」同样走地址：`action(<A>, "abort")`——**不再是**
   * 全局路由 `chat/abort`（那条路由恒落在根实例上，对子空间的会话是个空操作，
   * 还会在根实例里留下一个幽灵状态）。
   *
   * 本地清单的移除由 `removeSessionLocal` 完成（乐观收敛），后端 `deleted` 变更
   * 随后到达、各订阅方幂等收敛——两条路径行为一致。
   */
  async function deleteSession(id: string) {
    const target = list.value.find(s => s.id === id)
    if (!target) return
    const mountDir = mountDirOf(id)
    const addr = mountDir ? vdfsSessionAddr(mountDir, id) : ''

    // 删除前先 abort 活跃任务（地址动作；回执 `ok:false` = 本来就没在跑，无需处理）
    if (isWorkingStatus(target.status) && addr) {
      try {
        const resp = await runVdfsAction(addr, VDFS_ACTION_ABORT)
        if (!resp.ok) {
          logger.warn('[sessions]', `abort 未生效：${resp.message}`)
          useToast().showToast('error', `中止运行中任务失败（${resp.message || '未知原因'}），任务可能仍在后台运行`)
        }
      } catch (e) {
        logger.warn('[sessions]', 'abort 失败', e)
        useToast().showToast('error', '中止运行中任务失败，任务可能仍在后台运行')
      }
    }

    try {
      await apiDeleteSession(id, mountDir)
    } catch (e) {
      logger.error('[sessions]', 'deleteSession 失败', e)
      throw e
    }

    removeSessionLocal(id)

    // 前端模式通知：以同构载荷即时告知其他页面（工作台清单等），不等后端事件往返；
    // 信封没有操作枚举——无载荷变更，消费端回读 `NotFound` 即删除；
    // 后端事件随后到达，各订阅方幂等收敛
    if (addr) publishVdfsChangedLocal({ path: addr })
  }

  /**
   * 本地移除会话（前端模式乐观更新）：清单项、标题缓存、in-memory 状态、
   * 活跃选中（被删的是当前会话时回退到列表首项）。供 deleteSession 与
   * 后端 deleted 事件订阅共用，保证两条路径行为一致。
   */
  function removeSessionLocal(id: string) {
    touchSessionState(id)
    deletedSessionIds.add(id)
    list.value = list.value.filter(s => s.id !== id)
    delete titles.value[id]
    // 清理 in-memory 状态
    dropSessionState(id)
    // 会话级**纯 UI 状态**（输入草稿 / 阅读位置 / 渲染窗口条数）随会话一起丢弃：
    // 放在此处而不是 deleteSession 里，因为这里是「本地移除」的唯一实现——
    // 删除命令与后端 deleted 事件两条路径都经过它。
    useSessionUiStateStore().forget(id)
    const snext = { ...sessionSeq.value }
    delete snext[id]
    sessionSeq.value = snext
    // 清理寻址镜像（会话没了，它的空间归属也就没有意义）
    if (sessionMounts.value[id]) {
      const mnext = { ...sessionMounts.value }
      delete mnext[id]
      sessionMounts.value = mnext
    }

    if (activeId.value === id) {
      activeId.value = list.value[0]?.id ?? null
      if (activeId.value) {
        const nextWd = activeWorkdir.value
        if (nextWd) setLastWorkdir(nextWd)
      }
    }
  }

  /**
   * 设置当前 active 会话的工作目录。
   * 同步写后端 metadata + 本地缓存 + 全局 workdir。
   */
  async function setActiveWorkdir(workdir: string) {
    if (!activeId.value) return
    const id = activeId.value
    // 1. 写后端
    try {
      await updateSession(id, { workdir }, undefined, mountDirOf(id))
    } catch (e) {
      logger.error('[sessions]', 'setActiveWorkdir 失败', e)
      throw e
    }
    // 2. 更新本地 list 条目
    const idx = list.value.findIndex(s => s.id === id)
    if (idx >= 0) {
      const cur = list.value[idx]
      list.value[idx] = {
        ...cur,
        metadata: { ...(cur.metadata || {}), workdir }
      }
    }
    // 3. 更新最近使用目录（新建默认）
    setLastWorkdir(workdir)
    lastUsedWorkdir.value = workdir
  }

  /** 读取指定会话的工作目录（编辑器发送/恢复时用它，而非"全局目录"） */
  function getSessionWorkdir(id: string): string | undefined {
    return list.value.find((s) => s.id === id)?.metadata?.workdir as string | undefined
  }

  async function rename(id: string, title: string) {
    try {
      await updateSession(id, { title }, title, mountDirOf(id))
    } catch (e) {
      logger.error('[sessions]', 'rename 失败', e)
      throw e
    }
    titles.value[id] = title
    const idx = list.value.findIndex(s => s.id === id)
    if (idx >= 0) {
      const cur = list.value[idx]
      list.value[idx] = {
        ...cur,
        metadata: { ...(cur.metadata || {}), title }
      }
    }
  }

  /** 主动设置会话的运行状态（来自事件通道）：同步 list 项与 sessionStatuses 两处镜像。
   *
   * 入参是**节点状态**（`VDFS_STATUS_*`）而非布尔——「忙不忙」由
   * `isWorkingStatus()` 派生，这里只负责把状态值落到两处镜像上。 */
  function setSessionStatus(id: string, status?: string) {
    touchSessionState(id)
    const idx = list.value.findIndex(s => s.id === id)
    if (idx >= 0) {
      list.value[idx] = { ...list.value[idx], status }
    } else {
      // 列表里还没有该会话（极少见，比如刚收到状态事件），补一个
      list.value.unshift({
        id,
        message_count: 0,
        updated_at: Math.floor(Date.now() / 1000),
        status,
        metadata: {}
      })
    }
    // 同步到 sessionStatuses
    putStatus(id, { status })
  }

  /**
   * 加载（并缓存）会话消息到 store。
   *
   * ## 读入口是 VDFS，不是专用协议
   *
   * 转写是**列表**（`<根>/session/<id>/message`），而会话叶子
   * `<根>/session/<id>` 的内容就是整份会话文档（含 `messages`）——因此
   * **一次 `vdfs/read`** 就能拿到全部历史：既省掉一条专用协议，又让前端与
   * LLM 在**同一地址**上读同一份数据（`session/get_messages` 自此不再是
   * 前端的读入口）。
   *
   * 增量由 `stores/sessionTranscriptSync`（VDFS 变更消费端）补上；整份读取返回时，
   * 快照铺历史基线，读取期间发生冲突的节点由实时新事实接管。
   *
   * 修复（CHAT_FLOW_ANALYSIS E-13）：失败时**抛出错误**而不是 swallow，
   * 让 ChatMainPanel 能显示错误状态 + 提供重试按钮。
   */
  async function loadMessages(id: string): Promise<ChatNode[]> {
    const request = (transcriptLoadSequences.get(id) ?? 0) + 1
    transcriptLoadSequences.set(id, request)
    const localAtStart = { ...(sessionMessages.value[id] ?? {}) }
    const mutationsAtStart = new Map(transcriptMutations.get(id))
    const msgs = await readSessionTranscript(id, mountDirOf(id))
    if (request !== transcriptLoadSequences.get(id)) return getSessionMessages(id)

    // 快照负责历史基线；读取期间被实时改写或删除的 id 由本地新事实接管。
    // 只冲突节点让位，避免冷启动先到一条增量时把整份旧历史一起丢掉。
    const localNow = sessionMessages.value[id] ?? {}
    const mutationsNow = transcriptMutations.get(id) ?? new Map<string, number>()
    const changedDuringRead = new Set(
      [...new Set([
        ...Object.keys(localAtStart),
        ...Object.keys(localNow),
        ...mutationsNow.keys(),
        ...msgs.map((message) => message.id),
      ])].filter((mid) =>
        localAtStart[mid] !== localNow[mid] || mutationsAtStart.get(mid) !== mutationsNow.get(mid),
      ),
    )
    const merged = [
      ...msgs.filter((message) => !changedDuringRead.has(message.id)),
      ...Object.values(localNow).filter((message) => changedDuringRead.has(message.id)),
    ]
    hydrateFromHistory(id, merged)
    // 同步 list message_count / updated_at
    const idx = list.value.findIndex(s => s.id === id)
    if (idx >= 0) {
      const now = Math.floor(Date.now() / 1000)
      list.value[idx] = { ...list.value[idx], message_count: merged.length, updated_at: now }
    }
    return getSessionMessages(id)
  }

  /**
   * 从前端局部状态中精确移除一批消息（id 由后端 `chat/delete_message`
   * 返回的 `deleted_ids` 决定：目标消息 + 其后所有消息）。
   */
  function removeMessages(sessionId: string, ids: string[]) {
    if (ids.length === 0) return
    markTranscriptMutations(sessionId, ids)
    updateMessages(sessionId, (cur) => {
      for (const id of ids) delete cur[id]
    })
  }

  /**
   * 从某条消息起**截断到列表末尾**：移除「目标 + 其后全部」。
   *
   * 区间判据在 `sessionTranscript.truncateIdsFrom`（与后端 `drain(i..)` 同源）。
   * 锚点不在本地（会话没加载 / 已被别处删掉）时**什么都不删**并返回空数组——
   * 绝不拿一个并不存在的锚点去截断整个列表。
   *
   * @returns 实际被移除的消息（调用方据此回滚 / 记日志）
   */
  function removeFrom(sessionId: string, messageId: string): ChatNode[] {
    if (!sessionId || !messageId) return []
    const cur = sessionMessages.value[sessionId]
    if (!cur || !cur[messageId]) return []

    const ids = truncateIdsFrom(getSessionMessages(sessionId), messageId)
    if (ids.length === 0) return []

    const removed: ChatNode[] = []
    updateMessages(sessionId, (rest) => {
      for (const id of ids) {
        const m = rest[id]
        if (!m) continue
        delete rest[id]
        removed.push(m)
      }
    })
    if (removed.length === 0) return []
    markTranscriptMutations(sessionId, removed.map((message) => message.id))
    return removed
  }

  /** 把一批消息放回局部状态（`removeFrom` 的回滚口，仅在写后端失败时使用） */
  function restoreMessages(sessionId: string, msgs: ChatNode[]) {
    if (msgs.length === 0) return
    markTranscriptMutations(sessionId, msgs.map((message) => message.id))
    updateMessages(sessionId, (cur) => {
      for (const m of msgs) cur[m.id] = m
    })
  }

  /**
   * 删除单条会话消息（连同其后续所有消息）。
   *
   * 前端**自己**做这段级联（`removeFrom`，判据与后端同源），而不是等后端把被删的
   * 每一条逐个通知回来：UI 立即收敛，且不依赖任何一条通知的送达。
   * 随后用后端返回的权威 `deleted_ids` 做一次幂等对齐——本地推算若因锚点缺失等原因
   * 偏窄，这里补齐。写后端失败则回滚本地改动，保持「没落库就不显示已删除」。
   */
  async function deleteMessage(sessionId: string, messageId: string): Promise<void> {
    const removed = removeFrom(sessionId, messageId)
    syncMessageCount(sessionId)
    try {
      const res = await apiDeleteMessage(sessionId, messageId, mountDirOf(sessionId))
      removeMessages(sessionId, res.deleted_ids)
    } catch (e) {
      logger.error('[sessions]', 'deleteMessage 失败', e)
      restoreMessages(sessionId, removed)
      syncMessageCount(sessionId)
      throw e
    }
    syncMessageCount(sessionId)
  }

  /**
   * 更新单条会话消息（手工编辑 / 标错重试等）。
   *
   * 调用方传的是**完整消息**（`{ ...msg, content: 新正文 }`），因此本地落地就是
   * 一次帧应用——与转写实时流同一条路径（[`applyTranscriptMessage`]），不再有
   * 第二种合并语义。
   * - 先应用前端局部状态
   * - 再调用后端 `chat/update_message` 持久化
   */
  async function updateMessage(
    sessionId: string,
    message: ChatNode
  ): Promise<void> {
    if (!message.id) return
    applyTranscriptMessage(sessionId, message)
    try {
      await apiUpdateMessage(sessionId, message, mountDirOf(sessionId))
    } catch (e) {
      logger.error('[sessions]', 'updateMessage 失败', e)
      throw e
    }
  }

  /** 同步 list 中某会话的 message_count / updated_at（删除后调用） */
  function syncMessageCount(sessionId: string) {
    const idx = list.value.findIndex((s) => s.id === sessionId)
    if (idx >= 0) {
      const count = Object.keys(sessionMessages.value[sessionId] || {}).length
      const now = Math.floor(Date.now() / 1000)
      list.value[idx] = { ...list.value[idx], message_count: count, updated_at: now }
    }
  }

  // ---- helpers ----

  // ===== 收件箱（排队中的用户消息）的 VDFS 变更 → 待发送气泡 =====
  //
  // 订阅**不在本工厂里**：`stores/sessionInboxSync.ts` 是那条接线，由应用外壳
  // （`MainLayout`）显式 `startSessionInboxSync(store)` 启动——本 store 只提供
  // 收敛动作，不自己挂监听器，因此可被独立构造与测试。
  //
  // 三个动作分别对应后端发的三种东西：入队（带节点视图的变更）、出队 / 取消 /
  // 清空（无载荷变更）、整份重列（resync / 打开会话）。

  /** 该会话当前排队中的条目（供聊天面板渲染「待发送」气泡） */
  function getInboxItems(id: string): InboxEntry[] {
    return inboxItems.value[id] ?? []
  }

  /**
   * 入队（或更新）一条待发送消息。
   *
   * 按 `id` upsert 并**保持到达顺序**：队列本身就是 FIFO，气泡的上下顺序就是
   * 它被消费的先后顺序——打乱顺序会让「第二条先跑」在界面上看起来像 bug。
   * 已存在的 id 只更新文案（后端重发同一帧时幂等），不挪位置。
   */
  function applyInboxItem(sessionId: string, entry: InboxEntry): void {
    if (!sessionId || !entry?.id) return
    inboxRemovedIds.get(sessionId)?.delete(entry.id)
    inboxLiveRevisions.set(sessionId, (inboxLiveRevisions.get(sessionId) ?? 0) + 1)
    const cur = inboxItems.value[sessionId] ?? []
    const idx = cur.findIndex((e) => e.id === entry.id)
    const next = idx >= 0 ? cur.map((e, i) => (i === idx ? entry : e)) : [...cur, entry]
    inboxItems.value = { ...inboxItems.value, [sessionId]: next }
  }

  /** 出队 / 取消 / 清空一条（回读确认已不在队列后才调到这里） */
  function removeInboxItem(sessionId: string, itemId: string): void {
    const removed = inboxRemovedIds.get(sessionId) ?? new Set<string>()
    removed.add(itemId)
    inboxRemovedIds.set(sessionId, removed)
    inboxLiveRevisions.set(sessionId, (inboxLiveRevisions.get(sessionId) ?? 0) + 1)
    const cur = inboxItems.value[sessionId]
    if (!cur || cur.length === 0) return
    const next = cur.filter((e) => e.id !== itemId)
    if (next.length === cur.length) return
    inboxItems.value = { ...inboxItems.value, [sessionId]: next }
  }

  /** 整份替换（权威收敛：resync / 打开会话时的补列） */
  function setInboxItems(sessionId: string, entries: InboxEntry[]): void {
    inboxItems.value = { ...inboxItems.value, [sessionId]: entries }
  }

  /**
   * 补列某个会话的收件箱（打开会话 / resync 时调用）。
   *
   * 补的是**冷启动窗口**：应用起来之前就排在队里的消息没有入队帧可收（见
   * `sessionInboxSync` 模块头的「已知代价」）。列一次目录即权威清单——
   * 与实时帧幂等（同样按 id upsert，这里直接替换）。
   *
   * 失败**不抛**：队列读不到只是没有气泡，转写照样能加载（调用方在打开会话的
   * 关键路径上，不该被一条可选的可视化带崩）。
   */
  async function refreshInbox(sessionId: string): Promise<void> {
    const request = (inboxLoadSequences.get(sessionId) ?? 0) + 1
    inboxLoadSequences.set(sessionId, request)
    const revision = inboxLiveRevisions.get(sessionId) ?? 0
    const mountDir = mountDirOf(sessionId)
    try {
      const scheme = await ensureSessionScheme(mountDir)
      const resp = await listVdfs(
        READBACK_REASON.LIST_REFRESH,
        vdfsInboxAddr(scheme, sessionId),
      )
      const entries: InboxEntry[] = (resp.items ?? [])
        .filter((n) => n.name)
        .map((n) => ({
          id: n.name,
          label: (typeof n.description === 'string' && n.description.trim()) || '待发送',
        }))
      if (request !== inboxLoadSequences.get(sessionId)) return
      const merged = new Map(entries.map((entry) => [entry.id, entry]))
      if (revision !== (inboxLiveRevisions.get(sessionId) ?? 0)) {
        for (const entry of inboxItems.value[sessionId] ?? []) merged.set(entry.id, entry)
      }
      for (const id of inboxRemovedIds.get(sessionId) ?? []) merged.delete(id)
      setInboxItems(sessionId, [...merged.values()])
    } catch (e) {
      logger.warn('[sessions]', `补列收件箱失败：${sessionId}`, e)
    }
  }

  // ===== 会话节点的 VDFS 变更 → 侧栏清单同步 =====
  //
  // 订阅**不在本工厂里**：`stores/sessionNodeSync.ts` 是那条接线，由应用外壳
  // （`MainLayout`）显式 `startSessionNodeSync(store)` 启动——本 store 只提供
  // 收敛动作（`removeSessionLocal` / `refreshList`），不自己挂监听器，
  // 因此可被独立构造与测试。
  //
  // **运行态在这条链路上**：`<sid>` 的变更由 `sessionNodeSync` 收敛；
  // 带视图直接落地，无视图回读完整节点，`NotFound` 即时删除。
  // 同一批变更另做防抖重拉清单，两条路径幂等且同源。

  /**
   * 应用一帧**会话运行态**（带全量节点视图，幂等）：
   * 状态 / 结局 / 错误 / 告警 / 标题就地收敛。
   *
   * ## 零回读（本函数存在的理由）
   *
   * 帧里带的是**全量节点视图**，所以这里**不需要**再发一次 `vdfs/stat`。
   * 一次状态迁移一次 IPC 恰恰是最不该省的那一步——状态迁移是最需要即时的路径。
   *
   * ## 为什么可以断言「这一帧到达时本轮转写已完整」
   *
   * 顺序是**节点属性**：显示顺序由 `ChatNode.seq` 决定，与到达
   * 顺序无关；「会话离开 `working`」不再被用来推出「本轮消息帧都已到达」——
   * 增量是否到齐由变更通道本身保证（满通道 → resync → 整份重读）。
   *
   * ## 状态迁移是唯一驱动提示音的东西
   *
   * 只有 `working → 非 working` 的**迁移**才响（`refreshList` 的重复采样、
   * 标题更新、消息计数更新都不会误触发），音色取节点自述的 `outcome`。
   * 迁移判定放在 store 是因为**上一状态只有这里有**——它本来就是节点表的一部分，
   * 不是"上一条事件"。
   */
  function applySessionState(
    id: string,
    node: VdfsNode | (SessionListItem & { title?: string }),
    touchState = true,
  ): void {
    if (touchState) touchSessionState(id)
    const rt = sessionRuntimeOf(node)
    const prev = sessionStatuses.value[id]
    const wasWorking = isWorkingStatus(prev?.status)
    const nowWorking = isWorkingStatus(rt.status)

    // ① 清单条目就地收敛（不整表重拉）：补丁口径见 `sessionLive.listItemPatchOf`
    const title = typeof node.title === 'string' ? node.title : ''
    const idx = list.value.findIndex((s) => s.id === id)
    if (idx >= 0) {
      const next = listItemPatchOf(node, list.value[idx], rt.status)
      next.outcome = rt.outcome
      next.error = rt.error
      list.value[idx] = next
    }
    if (title) titles.value[id] = title

    // ② 运行态镜像：节点状态 / 结局直通；activity 只在迁移时改写（见 liveStatusPatchOf）
    putStatus(id, liveStatusPatchOf(rt, wasWorking, nowWorking, prev))

    // ③ 会话级错误 = 节点属性（覆盖「错误发生在任何消息节点创建之前」的场景）。
    //    新一轮开始（working）时节点不带 error ⇒ 自动清空上一轮的残留。
    setSessionError(id, rt.error ?? null)

    // ④ 提示音：状态迁移 + 结局选音色
    if (wasWorking && !nowWorking) {
      playCompletionChime(chimeKindOfOutcome(rt.outcome), id)
    }
  }

  return {
    // state
    list,
    activeId,
    // 空间维度：当前会话挂载目录 / 会话 → 空间的寻址镜像
    sessionSpace,
    sessionMounts,
    titles,
    loading,
    error,
    lastUsedWorkdir,
    // 多会话实时状态
    sessionMessages,
    transcriptVersion,
    sessionStatuses,
    // 排队中（入队未消费）的用户消息——「前端不是唯一发送方」的显示件
    inboxItems,
    // computed
    activeListItem,
    activeAddr,
    activeTitle,
    activeWorkdir,
    activeSessionListed,
    isActiveWorking,
    runningCount,
    // methods
    refreshList,
    createSession,
    selectSession,
    // 空间：由工作台按「当前目录能新建会话」声明（判据与挂载点识别同源）
    setSessionSpace,
    mountDirOf,
    deleteSession,
    // 后端 deleted 变更的落地口（与 deleteSession 的乐观移除同一实现，
    // 见 `sessionNodeSync`：两条路径行为一致）
    removeSessionLocal,
    setActiveWorkdir,
    getSessionWorkdir,
    rename,
    setSessionStatus,
    isSessionWorking,
    isSessionFailed,
    loadMessages,
    // 历史管理（删除 / 编辑）
    deleteMessage,
    updateMessage,
    // 多会话实时状态 helpers
    getSessionMessages,
    getSessionStatus,
    getSessionStaleReason,
    applyTranscriptMessage,
    applyTranscriptMessages,
    hasMessage,
    putStatus,
    applySessionState,
    getSessionError,
    setSessionError,
    dropSessionState,
    // 收件箱（排队中的用户消息）：入队 / 出队 / 整份重列。实时订阅由
    // `sessionInboxSync` 在 MainLayout 启动，这里只提供收敛动作。
    getInboxItems,
    applyInboxItem,
    removeInboxItem,
    setInboxItems,
    refreshInbox,
    hydrateFromHistory,
    // 批量移除（后端 `chat/delete_message` 的 `deleted_ids`；折叠骨架本地释放
    // 也走它——同一处「按 id 摘掉一批」的语义，不为惰性重取再开一条写路径）
    removeMessages,
    removeFrom,
    // 运行模式（auto / interactive）：写入统一走会话选项栏（metadata 补丁），
    // store 只提供读取 + 本地镜射，避免第二条写入路径。
    getSessionMode,
    // 新建模式（无 id 详情）懒创建：建会话 + 排队首条消息（原子），以及取出
    // 排队消息。邮箱本体（`pendingFirstMessage`）**不对外暴露**——唯一入口是
    // `createSessionWithFirstMessage`，否则「排队项的 id === 新建出来的 id」
    // 这条不变式又散回调用方。
    createSessionWithFirstMessage,
    consumePendingFirstMessage,
    // 执行风险等级（low / medium / high）：读取 + 「本会话放行」抬阈值
    getSessionRiskLevel,
    raiseSessionRiskLevel,
    // 会话 metadata 补丁的**唯一写入实现**（后端 `vdfs/write` + 本地镜射；
    // 选项栏与「本会话放行」都走它）
    patchSessionMetadata,
    // 会话选项栏：metadata 浅合并的本地镜射（供 `patchSessionMetadata` 与
    // 需要「只镜射不写」的少数调用方使用）
    applySessionMetadataPatch
  }
})
