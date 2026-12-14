/**
 * 统一事件总线 - 前端服务层
 *
 * 与后端 `core/event_bus` 插件通讯，建立单一长连接，
 * 接收后端推送的 `bus_event` 帧（`kind` + 载荷）。
 *
 * 设计：
 * - **单连接**：app 启动时只调用一次 `connectEventBus()`
 * - **类型安全**：`BusEvent.kind` 是字面量联合，可直接分发
 * - **订阅式**：`subscribe({ kind }, handler)` 注册回调
 * - **游标订阅**：连接建立即订阅，作用域随连接声明；后端按前缀投帧
 * - **自动重连**：连接断开时按指数退避重连
 *
 * 机制与协议的权威表述见
 * `../../../../docs/003-design/064-事件总线帧日志与游标订阅.md`。
 */

import { connectPlugin, type Connection, type ConnectEvent } from './plugin'
import { logger } from '@/utils/logger'
import { markConnected, markReconnecting, resetConnectionStatus } from './connectionStatus'
import { VDFS_BUS_RESYNC, VDFS_EVENT_KIND, type AdrChange } from '@/schemas/adr'
import { ROUTE_EVENT_BUS_SUBSCRIBE } from '@/constants/routes.gen'

/**
 * 从后端 `event_bus` 收到的统一事件结构
 *
 * 信封只有两层：外层 `type`，内层 `kind` + 业务载荷。业务身份一律在载荷自己的
 * 地址里（VDFS 变更的 `path`），信封不带主体字段——投递过滤是**连接级作用域**
 * 的事，不是逐帧字段的事。
 */
export interface BusEvent {
  type: 'bus_event'
  data: {
    // 闭集：'vdfs'（资源变更，业务身份在载荷的地址里）| 'system'（总线自身握手）
    kind: string
    data: unknown             // 原始业务数据（消费者按 kind 窄化类型）
  }
}

/**
 * 订阅过滤器：kind 必须匹配
 */
export interface BusSubscriptionFilter {
  kind: string
}

/**
 * 订阅句柄
 */
export interface BusSubscription {
  id: number
  filter: BusSubscriptionFilter
  handler: (event: BusEvent) => void
}

/**
 * 内部状态（globalThis 单例）。
 *
 * 为什么挂到 globalThis：Vite HMR / 模块热更新会重新执行本模块，
 * 模块级变量被重置后旧连接成为"孤儿"（后端订阅仍在、前端监听器仍在），
 * 再次订阅时会建立第二条连接 → 同一事件送达两次（流式消息叠字的温床）。
 * 把连接相关状态收敛到 globalThis 单例，模块重载后复用同一份状态，
 * 保证任何场景下前端与后端的事件总线**只有一条有效连接**。
 */
interface EventBusState {
  connection: Connection | null
  connectionPromise: Promise<Connection> | null
  subscribers: Set<BusSubscription>
  nextSubId: number
  reconnectTimer: ReturnType<typeof setTimeout> | null
  reconnectDelay: number
  /** 前端模式：页面间本地通知注册表（资源变更，与后端事件同构） */
  localAdrHandlers: Set<(change: AdrChange) => void>
  /**
   * 本端已登记的**订阅作用域前缀**（建连时随 `scopes` 一起声明给后端）。
   *
   * 后端按前缀投帧，因此这里只增不减地记着「本端关心哪些地址」——撤走最后一个
   * 订阅者时前缀移除，下一次建连不再声明它。作用域是**连接属性**，不是逐帧过滤：
   * 前端本地仍做一次 `adrChangeInScope` 双重过滤（幂等，防后端配置漂移）。
   */
  scopes: Set<string>
  /**
   * 当前连接**实际声明过**的作用域集合（建连时 `scopes` 载荷的快照）。
   *
   * 与 `S.scopes` 的差集 = 「连接期间新增的前缀」：作用域是连接属性（DE-064 §2），
   * 后端按建连时声明的前缀投帧，未声明的前缀帧会被直接过滤——不重连就永远收不到。
   */
  declaredScopes: Set<string>
  /**
   * 后端明示「你可能漏了变更」时（游标过期 / 缓冲溢出）要执行的重读动作。
   *
   * 为什么需要它：重同步指令是**兜底**，不是丢帧的常态处置。两个触发点都在后端
   * （游标落后超过缓冲容量、缓冲已滚过该游标），含义都是「按自己的作用域幂等重读」。
   *
   * 登记了本动作的作用域会整份重读，未登记者靠下一次变更或用户导航自愈
   * （幂等全量视图下这是安全的，只是慢一点）。
   */
  resyncHandlers: Set<() => void>
  /**
   * 是否**曾经**成功连接过。重连（`false → true` 之外的后续连接）才需要补重读：
   * 首次连接时各作用域还没有「本地视图可能落后」这回事，白重读一次只是浪费。
   */
  everConnected: boolean
}

const _G = globalThis as typeof globalThis & { __symEventBusState?: EventBusState }
const S: EventBusState = _G.__symEventBusState ?? (_G.__symEventBusState = {
  connection: null,
  connectionPromise: null,
  subscribers: new Set(),
  nextSubId: 1,
  reconnectTimer: null,
  reconnectDelay: 1000,
  localAdrHandlers: new Set(),
  scopes: new Set(),
  declaredScopes: new Set(),
  resyncHandlers: new Set(),
  everConnected: false,
})
// HMR：模块重载后复用旧 state 对象，后加的字段可能不存在——补齐而不是让它变成 undefined
S.everConnected ??= false
S.scopes ??= new Set()
S.declaredScopes ??= new Set()
const _maxReconnectDelay = 30000

/**
 * 测试专用：把总线状态复位（连接 / 重连判定 / 订阅与登记表）。
 *
 * 状态挂在 `globalThis` 上（HMR 复用），因此**跨 spec 文件也会存活**——「首连不补
 * 重读」这类断言必须从一个干净的初始态出发，否则会读到上一个文件留下的
 * `everConnected = true`，把首连误判成重连。
 */
export function _resetEventBusForTest(): void {
  if (scopeReconnectTimer) {
    clearTimeout(scopeReconnectTimer)
    scopeReconnectTimer = null
  }
  S.connection = null
  S.connectionPromise = null
  S.everConnected = false
  S.subscribers.clear()
  S.localAdrHandlers.clear()
  S.scopes.clear()
  S.declaredScopes.clear()
  S.resyncHandlers.clear()
  resetConnectionStatus()
}

/**
 * 启动（幂等）事件总线连接
 */
export async function connectEventBus(): Promise<Connection> {
  if (S.connection && S.connection.isConnected) {
    return S.connection
  }
  if (S.connectionPromise) {
    return S.connectionPromise
  }

  S.connectionPromise = (async () => {
    // 单连接保证：新连接建立前先关闭旧连接（连接超时误判失活 / HMR 残留等场景）。
    // 旧连接若不回收：前端 route/{id} 监听器与后端订阅都在 → 同一事件送达两次。
    if (S.connection) {
      const stale = S.connection
      S.connection = null
      try {
        await stale.close()
      } catch (e) {
        logger.warn('[event-bus]', 'Close stale connection failed:', e)
      }
    }
    // 作用域随连接声明：后端按前缀投帧（游标订阅，见 DE-064 §3.2）。
    // 一个前缀都没有 = 不限定（收全部业务帧）——CLI / telegram 等消费方就是这个形态。
    // 快照一份作为「本连接实际声明了什么」：握手期间新增的前缀不在载荷里，
    // 靠 `scheduleScopeReconnect` 的事后比对补一次重连。
    const scopesSnapshot = [...S.scopes]
    const conn = await connectPlugin(ROUTE_EVENT_BUS_SUBSCRIBE, { scopes: scopesSnapshot }, handleConnectionEvent, {})
    // 重连判定必须在赋值之前取：`handleConnectionEvent` 在断开时已把
    // `S.connection` 置空，事后看是分不出「首连」与「重连」的。
    const isReconnect = S.everConnected
    S.connection = conn
    S.declaredScopes = new Set(scopesSnapshot)
    S.everConnected = true
    S.reconnectDelay = 1000
    // 状态由**真实连接事件**给（`DE-020` 的判据要点）：首连与重连都算「通了」。
    markConnected()
    logger.info('[event-bus]', 'Event bus connected', conn.connectionId)

    // 重连成功 ⇒ 断开期间的变更可能已丢（后端游标过期时会补 resync，但那条指令
    // 走的是**新连接**，本端未必赶得上处理）。这里由本端补一次重读兜底。
    // **只对重连做**：首连时各作用域还没有「本地视图可能落后」这回事。
    if (isReconnect) {
      fireResync('重连成功')
    }

    // 监听 disconnect 事件以便触发重连
    // （connectPlugin 会在 onEvent('disconnected') 时调用）
    S.connectionPromise = null
    return conn
  })()

  try {
    return await S.connectionPromise
  } catch (e) {
    S.connectionPromise = null
    logger.error('[event-bus]', 'Failed to connect:', e)
    markReconnecting()
    scheduleReconnect()
    throw e
  }
}

/** 「连接期间新增前缀 ⇒ 防抖重连」的合并计时器（连续导航只重连一次） */
let scopeReconnectTimer: ReturnType<typeof setTimeout> | null = null

/**
 * 登记了本连接未声明过的前缀时，防抖重建连接让新前缀生效。
 *
 * 作用域是**连接属性**（DE-064 §2）：后端在注册订阅时固定前缀集合，连接期间新增的
 * 前缀不会被投递——不重连，这类订阅就静默失效（群聊房间「回复不落屏、必须手动
 * 刷新」就是这么来的）。重连后的新连接声明全部前缀，重连成功路径的 `fireResync`
 * 让各消费方幂等重读，状态收敛；期间丢的帧由重读兜底（§3.4 的既定语义）。
 *
 * 未连接 / 正在建连时不排队：下一次 `connectEventBus` 自然会带上全部前缀。
 */
function scheduleScopeReconnect(prefix: string): void {
  const busy = S.connectionPromise !== null || (S.connection?.isConnected ?? false)
  if (!busy || S.declaredScopes.has(prefix) || scopeReconnectTimer) return
  scopeReconnectTimer = setTimeout(() => {
    scopeReconnectTimer = null
    void reconnectForScopes()
  }, 150)
}

async function reconnectForScopes(): Promise<void> {
  // 防抖窗口内前缀可能又被撤走（导航离开即退订）——没有未声明前缀就无需重连
  const needsReconnect = () => [...S.scopes].some((p) => !S.declaredScopes.has(p))
  if (!needsReconnect()) return
  // 建连握手仍在进行：先等它落定——前缀若在快照之后登记，新连接不会带它，仍需重连
  if (S.connectionPromise) {
    try {
      await S.connectionPromise
    } catch {
      /* 连接失败由 connectEventBus 的 scheduleReconnect 接管 */
    }
    if (!needsReconnect()) return
  }
  if (!S.connection) return
  const stale = S.connection
  S.connection = null
  try {
    await stale.close()
  } catch (e) {
    logger.warn('[event-bus]', 'Close stale connection failed:', e)
  }
  try {
    await connectEventBus()
  } catch (e) {
    logger.error('[event-bus]', 'Scope-change reconnect failed:', e)
  }
}

/**
 * 订阅事件总线
 *
 * - `filter.kind` 必填（如 `VDFS_EVENT_KIND`）
 * - 首次订阅时会自动触发总线连接；连接是全局单例
 *
 * ## 投递过滤在**连接**上，不在这里
 *
 * 本函数只登记「本端关心哪个 kind」。地址维度的过滤是**连接级作用域**的事：
 * 建连时随 `scopes` 声明给后端，后端按前缀投帧。因此这里不做路径判定——
 * 需要按地址分流消费者走 [`subscribeAdrChanged`]（它同时登记作用域与本地通道）。
 *
 * @returns 取消订阅函数
 */
export function subscribe(
  filter: BusSubscriptionFilter,
  handler: (event: BusEvent) => void
): () => void {
  const sub: BusSubscription = {
    id: S.nextSubId++,
    filter: { kind: filter.kind },
    handler
  }
  S.subscribers.add(sub)

  // 第一次订阅时自动建立总线连接（fire-and-forget；连接失败时由 scheduleReconnect 处理）
  if (S.subscribers.size === 1) {
    connectEventBus().catch(e => {
      logger.error('[event-bus]', 'Auto-connect on first subscribe failed:', e)
    })
  }

  return () => {
    S.subscribers.delete(sub)
  }
}

// ===== 资源变更：唯一的变更频道 + 按路径前缀分流 =====
//
// VDFS 是唯一的资源协议，后端只发 `kind = VDFS_EVENT_KIND` 一条频道，载荷是
// `AdrChange { path, data? }`（`schemas/adr.ts`）。
// 「这条变更属于哪一类资源 / 哪一个智能体」由**展示地址前缀**表达，不再靠第二条频道。
//
// ## 信封没有操作枚举：`{path, data?}`，语义全在 `data` 的字段上
//
// `path` **恒为被变更节点自身的地址**：智能体是容器，其下是若干并列的集合（消息 /
// 子智能体 / 记忆 / 工作目录，后续还会有任务列表、请求队列……），集合项的形状统一为
// `<aid>/<集合段>/<项 id>`——消息的落点是 `<aid>/message/<mid>` 这个节点，**身份
// 就是地址末段**（与 `data.id` 同一事实，以地址为准）。`data` 是业务载荷：消息帧上
// 是 `ChatNode`（`delta` 追加 / `content` 替换 / `status = removed` 移除）、
// 智能体节点上是 `AdrNode` 全量视图；缺失 = 无载荷，回读收敛（资源删除回读
// `NotFound` 即删除）。这里曾有过 `created` / `updated` / `deleted` 操作枚举与
// 一张「按变更频率分配载荷宽度」的表，全部**没有生产性生产者**（或与载荷语义
// 重复），操作枚举整体退役——判据见 `schemas/adr.AdrChange`。
//
// 顺序敏感的实时面（智能体运行态 / 消息正文）**也在这条通道上**：
// 顺序是**节点属性**（`ChatNode.seq` 决定显示顺序），不靠到达顺序——消费端
// 的协调规则见 `stores/agentTranscriptSync.ts`。

/** 订阅作用域：按展示地址前缀分流（哪一类资源、哪个智能体） */
export interface AdrChangeScope {
  /** 资源前缀（如 `<根>/agent`）；前缀本身与其子树内的变更都算命中 */
  prefix: string
  /**
   * 只接收前缀的**直接子项**（`<根>/agent/<id>` 命中，
   * `<根>/agent/<id>/message/<mid>` 不命中）。
   * 缺省 = 整个子树。
   */
  directChildren?: boolean
}

/** 前缀规整：去尾部斜杠 */
function normPrefix(prefix: string): string {
  return prefix.replace(/\/+$/, '')
}

/** 变更路径是否落在订阅作用域内（导出以便单测直接验证判定本身） */
export function adrChangeInScope(scope: AdrChangeScope, path: string): boolean {
  const prefix = normPrefix(scope.prefix)
  if (!prefix) return true
  if (scope.directChildren) {
    // 只认「前缀 / 一段」；前缀自身不是自己的子项（智能体清单目录的变更
    // 不属于任何一个智能体叶子，落进来会凭空造出一个 id）
    if (!path.startsWith(`${prefix}/`)) return false
    return !path.slice(prefix.length + 1).includes('/')
  }
  return path === prefix || path.startsWith(`${prefix}/`)
}

/**
 * 订阅一类资源的变更（后端总线 + 前端本地通道共用同一作用域判定）。
 *
 * 本函数只做「作用域登记 + 前缀分流」两件事，**不解释变更语义**——哪些变更重拉、
 * 哪些变更就地应用，归消费者。
 *
 * ## 作用域是连接属性，随建连声明
 *
 * 后端事件总线按**连接级作用域前缀**过滤投递（帧日志 + 游标订阅，见
 * `docs/003-design/064-事件总线帧日志与游标订阅.md`）。本函数把前缀登记进
 * [`S.scopes`]，建连时随 `scopes` 一起声明给后端；作用域在建连时固定，
 * **连接期间新增的前缀后端不会投递**——因此登记时发现存在未声明的前缀会防抖
 * 重连（新连接声明全部前缀，重连成功后各消费方幂等重读收敛）。不重连，导航后
 * 才登记的订阅（如群聊房间）就会静默失效：页面开着却永远收不到帧。
 *
 * 作用域前缀为空 = 不限定（收全部业务帧）——CLI / telegram 等消费方靠单连接
 * 收全部帧，因此空作用域是合法且常见的形态。
 *
 * @returns 取消订阅函数
 */
export function subscribeAdrChanged(
  scope: AdrChangeScope,
  handler: (change: AdrChange) => void,
  onResync?: () => void
): () => void {
  const dispatch = (change: AdrChange) => {
    if (!change || typeof change.path !== 'string') return
    if (!adrChangeInScope(scope, change.path)) return
    handler(change)
  }

  // 前端模式通道：注册进本地注册表（publishAdrChangedLocal 的投递目标）
  S.localAdrHandlers.add(dispatch)
  // 后端「你漏了变更」指令的落地：由调用方决定怎么重读自己的作用域
  if (onResync) S.resyncHandlers.add(onResync)

  // 连接级作用域：登记前缀，建连时随 `scopes` 声明给后端
  const prefix = normPrefix(scope.prefix)
  if (prefix) {
    S.scopes.add(prefix)
    scheduleScopeReconnect(prefix)
  }

  // 后端消息通道：订阅事件总线的 vdfs 频道
  const unsub = subscribe({ kind: VDFS_EVENT_KIND }, (busEvent) => {
    dispatch(busEvent.data?.data as AdrChange)
  })

  let released = false
  return () => {
    if (released) return
    released = true
    unsub()
    S.localAdrHandlers.delete(dispatch)
    if (onResync) S.resyncHandlers.delete(onResync)
    if (prefix) S.scopes.delete(prefix)
  }
}

// ===== 前端模式：页面间本地通知（与后端事件同构） =====
//
// 清单同步有两种模式，同步器经同一订阅入口（subscribeAdrChanged）收敛：
// - 后端消息模式（主通道）：后端增删改节点 → `vdfs_notify_change` → 事件总线，
//   跨窗口一致的唯一事实源；
// - 前端模式（乐观更新）：操作发起方已本地变更数据（如 store 内直接改 list），
//   经 publishAdrChangedLocal 以**同构载荷**即时通知其他页面，不等事件往返；
//   后端事件随后到达，同步器幂等处理（防抖重拉收敛到服务端真相）。

/** 前端模式通知：本地发布一条资源变更（载荷与后端 `AdrChange` 同构，无载荷信封） */
export function publishAdrChangedLocal(change: AdrChange): void {
  for (const h of S.localAdrHandlers) {
    try {
      h(change)
    } catch (err) {
      logger.error('[eventBus]', 'local vdfs-changed handler 执行失败', err)
    }
  }
}

// ===== 内部 =====

/**
 * 触发全部已登记作用域的重读。
 *
 * `reason` 只进日志：它是几个触发点（后端游标过期指令 / 本端重连）在下游的同一条
 * 动作，但**发现者不同**——写到日志里，排查时才知道「这一轮重读是谁要求的」。
 */
function fireResync(reason: string): void {
  if (S.resyncHandlers.size === 0) return
  logger.warn('[event-bus]', `vdfs 重同步（${reason}）：重读全部已登记作用域`)
  for (const cb of S.resyncHandlers) {
    try {
      cb()
    } catch (e) {
      logger.error('[event-bus]', 'resync handler 执行失败:', e)
    }
  }
}

function handleConnectionEvent(event: ConnectEvent): void {
  // 1. 断开/错误：清理连接并触发重连
  if (event.type === 'disconnected' || event.type === 'error') {
    if (event.type === 'error') {
      logger.error('[event-bus]', 'Connection error:', event.data)
    } else {
      logger.warn('[event-bus]', 'Disconnected:', event.data)
    }
    S.connection = null
    markReconnecting()
    scheduleReconnect()
    return
  }

  // 2. 业务事件：派发给订阅者
  if (event.type === 'bus_event') {
    const busEvent = event as unknown as BusEvent
    if (!busEvent.data || typeof busEvent.data !== 'object') return

    const { kind } = busEvent.data
    if (!kind) return

    // 重同步指令先于订阅者派发处理掉。
    //
    // 它**不是一条变更**（没有 `path`），若放它进派发循环，消费者会把它当成
    // 「一条形状不对的变更」——`subscribeAdrChanged` 的 `dispatch` 恰好会忽略它，
    // 但裸 `subscribe` 的消费者不会。因此在这里一次性截断，语义边界才清晰。
    const payload = busEvent.data.data as { type?: string } | null | undefined
    if (payload?.type === VDFS_BUS_RESYNC) {
      fireResync('后端游标过期')
      return
    }

    for (const sub of S.subscribers) {
      if (sub.filter.kind !== kind) continue
      try {
        sub.handler(busEvent)
      } catch (e) {
        logger.error('[event-bus]', `Subscriber ${sub.id} threw:`, e)
      }
    }
  }
}

function scheduleReconnect(): void {
  if (S.reconnectTimer) return
  const delay = S.reconnectDelay
  logger.info('[event-bus]', `Reconnecting in ${delay}ms...`)
  S.reconnectTimer = setTimeout(async () => {
    S.reconnectTimer = null
    S.reconnectDelay = Math.min(S.reconnectDelay * 2, _maxReconnectDelay)
    try {
      await connectEventBus()
    } catch {
      // scheduleReconnect 已在 connectEventBus 中处理
    }
  }, delay)
}
