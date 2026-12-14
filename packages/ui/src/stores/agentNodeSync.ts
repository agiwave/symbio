/**
 * agentNodeSync — 智能体节点的 VDFS 变更 → 智能体清单收敛
 *
 * ## 它原先长在哪儿
 *
 * 这段订阅原先写在 `stores/agents.ts` 工厂函数的**尾部**：store 一被创建就订阅，
 * 既不能停、也不显式。后果有两个：
 *
 * 1. 订阅是**隐式副作用**——读代码的人看不到「清单为什么会变」，只能翻到文件末尾；
 * 2. HMR / 测试里每次建 store 都叠一层监听器（同一次变更被处理 N 次）。
 *
 * 现在它与 `agentTranscriptSync` 同构：由**应用外壳**（`MainLayout`）显式启动，
 * 落地目标（sink）注入进来。于是 store 只有状态与动作，订阅是可启停的独立接线。
 * 启动即「先停旧订阅再挂新的」（进程内天然单订阅，无需额外守卫标记）。
 *
 * ## 它负责什么，不负责什么
 *
 * 地址形状是 `<根>/agent/<aid>`——**恰一段**，即智能体节点自身。它下面的东西
 * （`<aid>/<集合段>/<项 id>`）一概不进本模块：订阅作用域 `directChildren = true`
 * 就把它们挡在门外了（智能体是容器，其下是若干并列的集合：消息 / 子智能体 / 记忆 /
 * 工作目录，后续还会有任务列表、请求队列——各自有各自的消费端）。
 *
 * | 智能体节点上变的东西 | 收敛方式 |
 * |---|---|
 * | **运行态**（`working` / 终态 / 结局 / 警告 / 错误） | 随 `data` 的全量节点视图 → `applyAgentState` **零回读**就地落定 |
 * | **资源**（创建 / 删除 / 改名 / 标题 / metadata） | 无载荷 ⇒ 回读 `stat`，存在则落地完整视图，缺失则移除；另防抖重拉清单 |
 *
 * ## 载荷怎么用：视图帧就地落定，无载荷回读完整视图
 *
 * 信封没有操作枚举，分派只看载荷形状。运行态帧随 `data` 带节点视图
 * （后端与 `stat` 同一构造点构造，不是缓存副本）⇒ 直接落地，一次状态迁移
 * **零 IPC**。资源信号是无载荷变更，回读 `stat` 取得同一构造点的完整视图：
 * 存在就落地，`NotFound` 就移除。每条路径独立代际，旧回包不能覆盖新视图帧。
 *
 * 智能体节点归本模块，转写模块只认集合项；两者不在同一路径上重复回读。
 *
 * ## 清单同步的双模式
 *
 * - **后端消息模式**（本订阅）：后端增删改智能体节点 → `vdfs_notify_change`（唯一的
 *   `vdfs` 频道）→ 此处收敛（跨窗口一致的唯一事实源）。对智能体节点而言变更只有
 *   `path` + 载荷两个有意义的字段，所以有视图就落定、没视图就回读 + 防抖重拉。
 * - **前端模式**（乐观更新）：store 的 `createAgent` / `deleteAgent` 已直接改
 *   本地 list，并经 `publishAdrChangedLocal` 以同构载荷即时通知其他页面，
 *   不等事件往返；后端事件随后幂等收敛。
 */

import { subscribeAdrChanged } from '@/services/eventBus'
import { ensureAgentMountDir } from '@/services/adrScheme'
import type { AdrNode } from '@/schemas/adr'
import { statAdr } from '@/services/adr'
import { READBACK_REASON } from '@/services/readback'
import { logger } from '@/utils/logger'

/** 变更的落地目标（由外壳注入真实 store；本模块不认识 Pinia） */
export interface AgentNodeSink {
  /** 整表重拉（资源信号的收敛口） */
  refreshList(): void | Promise<void>
  /** 本地即时移除（回读 `NotFound` 的落地口） */
  removeAgentLocal(id: string): void
  /** 智能体节点状态迁移（运行态帧随 `data` 带全量节点视图，零回读） */
  applyAgentState(id: string, node: AdrNode): void
}

/**
 * 已登记的智能体挂载目录。
 *
 * **不只一份**：子智能体空间（`agent/<id>/…`）是一棵完整子树，内部有自己的
 * `agent` 挂载。只订根那一份会让子空间的智能体节点变更**根本收不到**——
 * 它的地址是 `<根>/subagent/<id>/agent/<aid>`，匹配不上根挂载的前缀。
 * 「智能体住在哪个空间」是地址的一部分，订阅因此按挂载目录逐份登记。
 */
const _mounts = new Set<string>()
let _sink: AgentNodeSink | null = null
let _unsubs: Array<() => void> = []
let _subscribedMounts = new Set<string>()
let _generation = 0
const _readGenerations = new Map<string, number>()
let _listRefreshTimer: ReturnType<typeof setTimeout> | null = null

/** 防抖重拉：只给地址的无载荷资源变更，用于收敛排序与完整字段 */
function scheduleListRefresh(sink: AgentNodeSink): void {
  if (_listRefreshTimer) clearTimeout(_listRefreshTimer)
  _listRefreshTimer = setTimeout(() => {
    _listRefreshTimer = null
    void Promise.resolve(sink.refreshList()).catch((err: unknown) =>
      logger.warn('[agent-node-sync]', '资源变更触发清单刷新失败', err),
    )
  }, 800)
}

/**
 * 登记一个智能体挂载目录（幂等）。
 *
 * 进入子智能体空间、或选中该空间里的智能体时调用——那棵子树的 `agent` 挂载
 * 到此才进入视野。已登记的目录重复调用是空操作。
 */
export async function registerAgentMount(mountDir: string): Promise<boolean> {
  if (!mountDir || _mounts.has(mountDir)) return false
  _mounts.add(mountDir)
  if (_sink) attachMount(mountDir, _sink)
  logger.info('[agent-node-sync]', '登记智能体挂载目录', mountDir)
  return true
}

/** 停止智能体节点同步（重复启动 / HMR / 测试时调用；无订阅则空操作） */
export function stopAgentNodeSync(): void {
  _generation += 1
  for (const u of _unsubs) u()
  _unsubs = []
  _subscribedMounts.clear()
  _readGenerations.clear()
  if (_listRefreshTimer) {
    clearTimeout(_listRefreshTimer)
    _listRefreshTimer = null
  }
  _sink = null
}

function attachMount(mountDir: string, sink: AgentNodeSink): void {
  if (_subscribedMounts.has(mountDir)) return
  _subscribedMounts.add(mountDir)
  _unsubs.push(subscribeMount(mountDir, sink))
}

/** 为一个挂载目录挂订阅（每个目录一份：前缀不同，登记也不同） */
function subscribeMount(mountDir: string, sink: AgentNodeSink): () => void {
  return subscribeAdrChanged(
    { prefix: mountDir, directChildren: true },
    (change) => {
      // 智能体身份就是**完整地址**（store 的唯一键），不从末段提取裸 id。
      const agentAdr = change.path.replace(/\/+$/, '')
      if (!agentAdr) return
      // 信封没有操作枚举，语义按载荷形状分派：
      //
      // ① `data` = 全量节点视图（与 `stat` 同源构造）⇒ **零回读**就地落定
      //    状态 / 标题 / 计数——运行态是最需要即时的路径，一次状态迁移一次 IPC
      //    恰恰是最不该省的那一步。删除不在这条分支上：已删的智能体取不到视图。
      // ② `data` 缺失（资源信号 / 删除）⇒ 回读 `stat` 取完整视图；缺失即删除。
      //    代际守卫确保旧回包不会覆盖新视图帧或更新一次的回包。
      const view = change.data
      const generation = (_readGenerations.get(change.path) ?? 0) + 1
      _readGenerations.set(change.path, generation)
      if (view != null && typeof view === 'object') {
        sink.applyAgentState(agentAdr, view as AdrNode)
        return
      }
      void statAdr(READBACK_REASON.RESOURCE_SIGNAL, change.path)
        .then((node) => {
          if (_readGenerations.get(change.path) !== generation) return
          if (node) sink.applyAgentState(agentAdr, node)
          else sink.removeAgentLocal(agentAdr)
        })
        .catch((err: unknown) =>
          logger.warn('[agent-node-sync]', `回读智能体节点失败：${change.path}`, err),
        )
      scheduleListRefresh(sink)
    },
    // 重同步：后端通道曾满 / 连接曾断开，本端可能漏了智能体节点的资源变更（漏掉删除
    // 信号会让侧栏留下一个已经不存在的智能体）。清单是幂等全量视图，整表重拉即权威收敛。
    () => scheduleListRefresh(sink),
  )
}

/**
 * 启动智能体节点同步（先停旧订阅再挂新的 → 进程内天然单订阅）。
 *
 * 与 `startTranscriptSync` 同构：重复启动不叠加监听器，而是替换。
 */
export async function startAgentNodeSync(sink: AgentNodeSink): Promise<void> {
  stopAgentNodeSync()
  _sink = sink
  const generation = _generation

  // 挂载目录是运行期数据（按「可新建 ext=agent 的挂载点」认出来），不是常量
  let mountDir: string
  try {
    mountDir = await ensureAgentMountDir()
  } catch (err) {
    // 解析不到就不订阅：宁可没有订阅，也不要订到一个拼错的 prefix 上
    // （那样侧栏会静默不更新，比报错难查）。
    logger.error('[agent-node-sync]', '智能体挂载目录解析失败，订阅未启动', err)
    return
  }
  if (generation !== _generation || _sink !== sink) return
  if (!_mounts.has(mountDir)) _mounts.add(mountDir)
  for (const m of _mounts) attachMount(m, sink)
}
