// @vitest-environment happy-dom
/**
 * agents store —— 清单收敛与运行态收敛
 *
 * 覆盖两条**互不重叠**的约定：
 *
 * 1. **智能体节点只认完整节点视图**：有载荷直接收敛；无载荷回读 `stat` 后同样
 *    收敛完整视图，`NotFound` 即时移除，并防抖重拉清单。
 * 2. **运行态统一走 `applyAgentState`**：状态 / 结局 / 错误 / 告警 / 提示音
 *    都在这里收敛；完整视图帧零回读、零整表重拉。
 */
import { describe, it, expect, beforeEach, vi } from 'vitest'
import { setActivePinia, createPinia } from 'pinia'
import { flushPromises } from '@vue/test-utils'
import { statsOf, useReleasedSkeletonsStore } from '../skeletonLazy'

/**
 * 智能体清单的订阅由 `startAgentNodeSync(store)` 建立（store 自己不挂监听器）；
 * 此处捕获作用域与回调以便直接投递事件。
 */
const captured = vi.hoisted(() => ({
  scopes: [] as Array<{ prefix: string; directChildren?: boolean }>,
  handlers: [] as Array<(e: unknown) => void>,
  unsubscribes: [] as Array<ReturnType<typeof vi.fn>>,
}))

vi.mock('@/services/eventBus', () => ({
  subscribeAdrChanged: (
    scope: { prefix: string; directChildren?: boolean },
    handler: (e: unknown) => void
  ) => {
    captured.scopes.push(scope)
    captured.handlers.push(handler)
    const unsubscribe = vi.fn()
    captured.unsubscribes.push(unsubscribe)
    return unsubscribe
  },
  publishAdrChangedLocal: vi.fn(),
}))

const adrApi = vi.hoisted(() => ({
  readAdr: vi.fn(),
  statAdr: vi.fn(),
  writeAdr: vi.fn(),
  runAction: vi.fn(async (): Promise<{ ok: boolean; data: unknown }> => ({ ok: true, data: [] })),
  listAdr: vi.fn(async (): Promise<{ items: Array<Record<string, unknown>> }> => ({ items: [] })),
  watchAdr: vi.fn(async () => {}),
  unwatchAdr: vi.fn(async () => {}),
}))

const agentApi = vi.hoisted(() => ({
  listAgents: vi.fn(async () => []),
  deleteMessage: vi.fn(),
  /** 智能体 metadata 的后端写口（`services/agent.updateAgent`） */
  updateAgent: vi.fn(async () => {}),
  /**
   * 读整份转写（门面 `services/agent.readAgentTranscript`）。
   *
   * 这里复用 `readAdr` 的桩实现同形状的解析——本文件的用例关心的是
   * **水合的合并语义**，不是文档解析；解析本身在 agent service 那一层。
   */
  readAgentTranscript: vi.fn(async (): Promise<unknown[]> => {
    const c = await adrApi.readAdr()
    const doc = JSON.parse(c?.text ?? '{}') as { messages?: unknown[] }
    return Array.isArray(doc.messages) ? doc.messages : []
  }),
}))
// 只替换有 I/O 的几项，其余（如 `agentListItemOf` 这类纯映射）取真实实现：
// 替身若把纯映射也写一份，测的就不是生产的那份映射了。
vi.mock('@/services/agent', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/services/agent')>()
  return {
    ...actual,
    listAgents: agentApi.listAgents,
    deleteAgent: vi.fn(),
    updateAgent: agentApi.updateAgent,
    readAgentTranscript: agentApi.readAgentTranscript,
    deleteMessage: agentApi.deleteMessage,
    updateMessage: vi.fn(),
  }
})
vi.mock('@/services/adr', () => ({
  readAdr: adrApi.readAdr,
  statAdr: adrApi.statAdr,
  writeAdr: adrApi.writeAdr,
  runAction: adrApi.runAction,
  listAdr: adrApi.listAdr,
  watchAdr: adrApi.watchAdr,
  unwatchAdr: adrApi.unwatchAdr,
}))
vi.mock('@/services/plugin', () => ({
  setLastWorkdir: vi.fn(),
  // 默认「没有最近使用目录」；个别用例要触发兜底补绑时再改返回值
  getLastWorkdir: vi.fn(() => ''),
  callPlugin: vi.fn(),
}))

// 提示音是**副作用**（会碰 Web Audio）：此处只断言"在正确的状态迁移上被调用"
const chime = vi.hoisted(() => ({ playCompletionChime: vi.fn() }))
vi.mock('@/services/completionChime', () => ({
  playCompletionChime: chime.playCompletionChime,
}))

// 地址方案：注入夹具，避免真去列目录。
// `ensureAgentScheme(mountDir?)` 忠实于生产契约：返回的 `mountDir` 就是请求的
// 那个（省略 = 默认挂载目录那份）。
vi.mock('@/services/adrScheme', () => ({
  ensureAgentMountDir: vi.fn(async () => SCHEME.mountDir),
  ensureAgentScheme: vi.fn(async (mountDir?: string) => ({
    ...SCHEME,
    mountDir: mountDir ?? SCHEME.mountDir,
  })),
  adrAgentScheme: vi.fn(() => SCHEME),
}))

import { getLastWorkdir } from '@/services/plugin'
import { useAgentsStore } from '../agents'
import { startAgentNodeSync, stopAgentNodeSync, registerAgentMount } from '../agentNodeSync'
import { VDFS_STATUS_WORKING } from '@/schemas/adr'
// 回读理由是**词表**（独立模块，未被替身），断言按它取值——替身里不抄第二份
import { READBACK_REASON } from '@/services/readback'

/**
 * 协议夹具：智能体挂载目录与两个集合段都是**运行期数据**（列目录认出来）。
 * 单测不去列目录，直接注入——断言仍把地址钉成字面量。
 *
 * `vi.hoisted`：`vi.mock` 工厂先于 import 执行，直接引用顶层 const 会撞 TDZ。
 */
const { SCHEME } = vi.hoisted(() => ({
  SCHEME: { mountDir: '@vfs/agent', messagesSeg: 'message', inboxSeg: 'inbox' },
}))

/** 投递一条变更（路径就是展示地址） */
function emit(change: Record<string, unknown>) {
  captured.handlers[0](change)
}

function agentNode(over: Record<string, unknown> = {}) {
  return {
    path: `${SCHEME.mountDir}/s1`,
    name: 's1',
    title: '解释一下 VDFS 的地址模型',
    kind: 'agent',
    status: 'active',
    access: 'rw',
    ...over,
  }
}

describe('agents store — VDFS 变更的清单收敛', () => {
  let store: ReturnType<typeof useAgentsStore>

  beforeEach(async () => {
    setActivePinia(createPinia())
    captured.scopes.length = 0
    captured.handlers.length = 0
    captured.unsubscribes.length = 0
    // 订阅现在由外壳显式建立（生产侧是 MainLayout）
    stopAgentNodeSync()
    store = useAgentsStore()
    await startAgentNodeSync(store)
    agentApi.listAgents.mockClear()
    chime.playCompletionChime.mockClear()
    adrApi.statAdr.mockReset()
    adrApi.statAdr.mockResolvedValue(agentNode())
    adrApi.writeAdr.mockReset()
    adrApi.readAdr.mockResolvedValue({ text: '{"messages":[]}' })
  })

  it('新建智能体 = 一次 vdfs/write 到智能体挂载根；完整 adr 由后端生成，前端不编造', async () => {
    // 访问层把后端生成的名字合成完整地址
    adrApi.writeAdr.mockResolvedValue({ adr: '@vfs/agent/s9', created: true })
    const store = useAgentsStore()

    const adr = await store.createAgent({ workdir: 'D:/work' })

    expect(adr).toBe('@vfs/agent/s9')
    expect(adrApi.writeAdr).toHaveBeenCalledTimes(1)
    const [path, body, opts] = adrApi.writeAdr.mock.calls[0] as [string, string, { create: boolean }]
    expect(path).toBe(SCHEME.mountDir)
    expect(opts).toEqual({ create: true })
    // 目标名不由前端给：智能体名字来自首条消息（display_title），此处只带 metadata
    expect(JSON.parse(body)).toEqual({ metadata: expect.objectContaining({ workdir: 'D:/work' }) })
    expect(store.list[0]?.agent_adr).toBe('@vfs/agent/s9')
    expect(store.activeAdr).toBe('@vfs/agent/s9')
  })

  it('后端没给出完整 adr 时报错，而不是插一条地址为空的智能体', async () => {
    adrApi.writeAdr.mockResolvedValue({ created: true })
    const store = useAgentsStore()
    await expect(store.createAgent()).rejects.toThrow()
    expect(store.list).toHaveLength(0)
  })

  // ── 懒创建握手：建智能体 + 排队首条消息 ──────────────────────────────
  //
  // 「队列项的 agentAdr === 新建出来的完整地址」是这条链路的**唯一不变式**，
  // 且它必须由 store 保证：此前是调用方先拿地址再赋值邮箱（两步），漏第二步
  // 就是静默丢首条消息。邮箱本体不对组件暴露，故这里只能经
  // `consumePendingFirstMessage` 观察——正因如此，下面这些断言同时也是
  // 「只有一扇门」的护栏。

  it('懒创建是原子操作：排队的首条消息归属于刚建出来的那个完整地址', async () => {
    adrApi.writeAdr.mockResolvedValue({ adr: '@vfs/agent/s9', created: true })
    const store = useAgentsStore()
    const img = { base64: 'AAA', mimeType: 'image/png', thumbnailUrl: 'blob:1' }

    const adr = await store.createAgentWithFirstMessage(
      { workdir: 'D:/work' },
      { text: '你好', images: [img] }
    )

    expect(adr).toBe('@vfs/agent/s9')
    expect(store.consumePendingFirstMessage('@vfs/agent/s9')).toEqual({
      agentAdr: '@vfs/agent/s9',
      text: '你好',
      images: [img],
    })
    // 取出即清除：邮箱不是可重复读的缓存，重复消费拿不到东西
    expect(store.consumePendingFirstMessage('@vfs/agent/s9')).toBeNull()
  })

  it('邮箱按完整地址匹配，别的智能体取不走属于本智能体的首条消息', async () => {
    adrApi.writeAdr.mockResolvedValue({ adr: '@vfs/agent/s9', created: true })
    const store = useAgentsStore()
    await store.createAgentWithFirstMessage(undefined, { text: 'hi' })

    expect(store.consumePendingFirstMessage('@vfs/agent/s10')).toBeNull()
    expect(store.consumePendingFirstMessage('@vfs/agent/s9')?.text).toBe('hi')
  })

  it('创建失败不留半截队列项，也不污染邮箱里原有的那条', async () => {
    adrApi.writeAdr.mockResolvedValue({ adr: '@vfs/agent/s9', created: true })
    const store = useAgentsStore()
    await store.createAgentWithFirstMessage(undefined, { text: '第一条' })

    // 第二次创建失败（后端没回完整 adr）
    adrApi.writeAdr.mockResolvedValue({ created: true })
    await expect(
      store.createAgentWithFirstMessage(undefined, { text: '第二条' })
    ).rejects.toThrow()

    // 邮箱仍是第一次排的那条：失败的那次没写进任何东西
    expect(store.consumePendingFirstMessage('@vfs/agent/s9')?.text).toBe('第一条')
  })

  it('后端复用既有工作区智能体（created: false）时：不插重复条目，首条消息落到既有地址', async () => {
    // 第一次建出新智能体
    adrApi.writeAdr.mockResolvedValueOnce({ adr: '@vfs/agent/s9', created: true })
    const store = useAgentsStore()
    await store.createAgentWithFirstMessage({ workdir: 'D:/work' }, { text: '第一条' })
    const countAfterFirst = store.list.length

    // 第二次同工作区：后端判定已有活跃智能体，直接交回既有完整地址
    adrApi.writeAdr.mockResolvedValueOnce({ adr: '@vfs/agent/s9', created: false })
    const adr = await store.createAgentWithFirstMessage(
      { workdir: 'D:/work' },
      { text: '第二条' }
    )

    expect(adr).toBe('@vfs/agent/s9')
    expect(store.list).toHaveLength(countAfterFirst)
    // 首条消息随地址落到既有智能体（不会丢）
    expect(store.consumePendingFirstMessage('@vfs/agent/s9')?.text).toBe('第二条')
  })

  it('订阅恰好建立一次，作用域 = 智能体叶子的直接子项', () => {
    expect(captured.handlers).toHaveLength(1)
    expect(captured.scopes[0]).toEqual({
      prefix: SCHEME.mountDir,
      directChildren: true,
    })
  })

  it('重复启动不再叠加订阅（幂等）', async () => {
    stopAgentNodeSync()
    captured.handlers.length = 0
    captured.unsubscribes.length = 0
    await startAgentNodeSync(store)
    await startAgentNodeSync(store)
    expect(captured.handlers).toHaveLength(2)
    expect(captured.unsubscribes[0]).toHaveBeenCalledTimes(1)
  })

  it('同一挂载目录只登记一次；停止时回收全部订阅', async () => {
    await expect(registerAgentMount(SCHEME.mountDir)).resolves.toBe(false)
    await expect(registerAgentMount('@vfs/sub/agent')).resolves.toBe(true)
    expect(captured.scopes.map((scope) => scope.prefix)).toEqual([
      SCHEME.mountDir,
      '@vfs/sub/agent',
    ])

    stopAgentNodeSync()

    expect(captured.unsubscribes).toHaveLength(2)
    for (const unsubscribe of captured.unsubscribes) expect(unsubscribe).toHaveBeenCalledTimes(1)
  })

  it('未启动订阅时 store 是纯状态容器（建 store 不产生任何监听器）', () => {
    stopAgentNodeSync()
    captured.handlers.length = 0
    setActivePinia(createPinia())
    useAgentsStore()
    expect(captured.handlers).toHaveLength(0)
  })

  it('无载荷变更 ⇒ 回读 stat 分辨删除 + 防抖重拉清单', async () => {
    vi.useFakeTimers()
    try {
      const store = useAgentsStore()
      store.list.push({ agent_adr: '@vfs/agent/s1', message_count: 0, updated_at: 0, status: 'active', metadata: {} } as never)

      emit({ path: '@vfs/agent/s1' })
      // 信封没有操作枚举：先回读 stat 分辨删除与否（NotFound ⇒ 本地即时移除）；
      // 理由随请求进 `metadata.origin`，路由留痕据此可判「这一次读是为什么」
      expect(adrApi.statAdr).toHaveBeenCalledWith(
        READBACK_REASON.RESOURCE_SIGNAL,
        '@vfs/agent/s1'
      )
      expect(agentApi.listAgents).not.toHaveBeenCalled()

      await vi.advanceTimersByTimeAsync(800)
      expect(agentApi.listAgents).toHaveBeenCalledTimes(1)
    } finally {
      vi.useRealTimers()
    }
  })

  it('无载荷信号回读到权威终态 ⇒ 就地恢复，不等页面刷新', async () => {
    const store = useAgentsStore()
    store.list.push({ agent_adr: '@vfs/agent/s1', message_count: 0, updated_at: 0, status: 'working', metadata: {} } as never)
    store.putStatus('@vfs/agent/s1', { status: 'working' })
    adrApi.statAdr.mockResolvedValue(agentNode({ status: 'failed', outcome: 'failed', error: '429' }))

    emit({ path: '@vfs/agent/s1' })
    await flushPromises()

    expect(store.list[0].status).toBe('failed')
    expect(store.getAgentStatus('@vfs/agent/s1').status).toBe('failed')
    expect(store.getAgentError('@vfs/agent/s1')).toBe('429')
  })

  it('无载荷 stat 的旧回包不能覆盖后续到达的权威视图', async () => {
    const store = useAgentsStore()
    store.list.push({ agent_adr: '@vfs/agent/s1', message_count: 0, updated_at: 0, status: 'working', metadata: {} } as never)
    let resolveStat!: (node: unknown) => void
    adrApi.statAdr.mockReturnValue(new Promise((resolve) => { resolveStat = resolve }))

    emit({ path: '@vfs/agent/s1' })
    emit({
      path: '@vfs/agent/s1',
      data: agentNode({ status: 'failed', outcome: 'failed', error: '新终态' }),
    })
    resolveStat(agentNode({ status: 'active', outcome: 'completed' }))
    await flushPromises()

    expect(store.list[0].status).toBe('failed')
    expect(store.getAgentError('@vfs/agent/s1')).toBe('新终态')
  })

  it('无载荷变更（新建）→ 防抖重拉清单（收敛排序与完整字段）', async () => {
    vi.useFakeTimers()
    try {
      const store = useAgentsStore()
      emit({ path: '@vfs/agent/newsid' })
      expect(agentApi.listAgents).not.toHaveBeenCalled()
      await vi.advanceTimersByTimeAsync(800)
      expect(agentApi.listAgents).toHaveBeenCalledTimes(1)
      expect(store.list).toEqual([])
    } finally {
      vi.useRealTimers()
    }
  })

  it('删除（回读 NotFound）→ 本地即时移除，不等重拉', async () => {
    const store = useAgentsStore()
    store.list.push({ agent_adr: '@vfs/agent/s1', message_count: 0, updated_at: 0, metadata: {} } as never)
    adrApi.statAdr.mockResolvedValue(null)

    emit({ path: '@vfs/agent/s1' })
    await flushPromises()

    expect(store.list).toHaveLength(0)
    expect(agentApi.listAgents).not.toHaveBeenCalled()
  })

  it('消息目录的变更帧在 directChildren 作用域之外：既不回读也不重拉', async () => {
    const store = useAgentsStore()
    store.list.push({ agent_adr: '@vfs/agent/s1', message_count: 0, updated_at: 0, metadata: {} } as never)

    emit({ path: '@vfs/agent/s1/message', data: { id: 'm1', delta: '半句' } })
    await flushPromises()

    expect(adrApi.statAdr).not.toHaveBeenCalled()
    expect(agentApi.listAgents).not.toHaveBeenCalled()
    expect(store.list).toHaveLength(1)
  })
})

/**
 * 删除的级联：**前端自己算区间**，不等后端把被删的每一条逐个通知回来。
 *
 * 后端 `chat/delete_message` 的语义是「在已排序列表里删掉目标及其之后的所有消息」；
 * 这里锁定前端与之同源（判据 `seq`）的实现，以及三条容易踩错的边界：
 * 锚点不存在时**不截断**、写后端失败要**回滚**、后端返回的权威列表更宽时**补齐**。
 */
describe('agents store — 删除消息的级联（目标 + 其后全部）', () => {
  const AID = '@vfs/agent/s1'

  /** 一段线性转写：u1 → t1 → a1 → u2 → t2 → a2（`seq` 即顺序，与后端同源） */
  function seed(store: ReturnType<typeof useAgentsStore>) {
    store.hydrateFromHistory(AID, [
      { id: 'u1', principal: { kind: 'person', principal_adr: "@vfs/person/local" }, type: 'body', seq: 1, content: '问题一' },
      { id: 't1', type: 'skeleton', seq: 2 },
      { id: 'a1', principal: { kind: 'agent', principal_adr: "@vfs/agent/main" }, type: 'body', seq: 3, content: '回答一' },
      { id: 'u2', principal: { kind: 'person', principal_adr: "@vfs/person/local" }, type: 'body', seq: 4, content: '问题二' },
      { id: 't2', type: 'skeleton', seq: 5 },
      { id: 'a2', principal: { kind: 'agent', principal_adr: "@vfs/agent/main" }, type: 'body', seq: 6, content: '回答二' },
    ] as never)
  }

  const ids = (store: ReturnType<typeof useAgentsStore>) =>
    store.getAgentMessages(AID).map((m) => m.id)

  beforeEach(() => {
    setActivePinia(createPinia())
    agentApi.deleteMessage.mockReset()
    // 声明当前空间（生产侧由工作台按「当前目录能新建智能体」声明）；资源操作
    // 直接使用完整 agent_adr，当前空间只用于清单刷新与新建。
    useAgentsStore().setAgentSpace(SCHEME.mountDir)
  })

  it('从用户消息起截断：它及其后的全部消失，之前的一条不动', () => {
    const store = useAgentsStore()
    seed(store)

    const removed = store.removeFrom(AID, 'u2')

    expect(ids(store)).toEqual(['u1', 't1', 'a1'])
    expect(removed.map((m) => m.id), '返回被移除的消息，供失败回滚').toEqual([
      'u2',
      't2',
      'a2',
    ])
  })

  it('从根级骨架起截断：该骨架及其全部子节点一并消失', () => {
    const store = useAgentsStore()
    seed(store)

    store.removeFrom(AID, 't1')

    expect(ids(store)).toEqual(['u1'])
  })

  it('删最后一条：只掉它自己', () => {
    const store = useAgentsStore()
    seed(store)

    store.removeFrom(AID, 'a2')

    expect(ids(store)).toEqual(['u1', 't1', 'a1', 'u2', 't2'])
  })

  it('锚点不在本地：什么都不删，也不返回任何 id', () => {
    const store = useAgentsStore()
    seed(store)

    expect(store.removeFrom(AID, '不存在')).toEqual([])
    expect(ids(store)).toHaveLength(6)

    // 智能体本身没加载（store 里连这张表都没有）同样不炸
    expect(store.removeFrom('别的智能体', 'u1')).toEqual([])
  })

  it('缺 seq 的旧数据按排序位置截断（不依赖 seq 一定存在）', () => {
    const store = useAgentsStore()
    // hydrate 会给缺 seq 的消息补一个递增游标，两者都必须落在同一顺序上
    store.hydrateFromHistory(AID, [
      { id: 'x1', content: '一' },
      { id: 'x2', content: '二' },
      { id: 'x3', content: '三' },
    ] as never)

    store.removeFrom(AID, 'x2')

    expect(ids(store)).toEqual(['x1'])
  })

  it('deleteMessage：本地先级联（不等后端返回），再用权威 deleted_ids 幂等对齐', async () => {
    const store = useAgentsStore()
    seed(store)
    // 后端这次删得比本地推算更宽（例如它把某个本地尚未见到的在途节点也删了）
    agentApi.deleteMessage.mockResolvedValue({ deleted: 4, deleted_ids: ['u2', 't2', 'a2', 'x9'] })

    await store.deleteMessage(AID, 'u2')

    expect(ids(store)).toEqual(['u1', 't1', 'a1'])
    // 叶子操作按**地址**寻址：智能体 id 之外还要带上它所在的挂载目录
    expect(agentApi.deleteMessage).toHaveBeenCalledWith(AID, 'u2')
  })

  it('deleteMessage：写后端失败则回滚本地改动（没落库就不显示已删除）', async () => {
    const store = useAgentsStore()
    seed(store)
    agentApi.deleteMessage.mockRejectedValue(new Error('IPC 断了'))

    await expect(store.deleteMessage(AID, 'u2')).rejects.toThrow('IPC 断了')

    expect(ids(store), '失败必须把消息放回去').toEqual(['u1', 't1', 'a1', 'u2', 't2', 'a2'])
  })
})

/**
 * `hydrateFromHistory` 的快照基线语义与 `loadMessages` 的在途冲突保护。
 *
 * 转写的权威副本在存储：没有实时冲突时，整份快照替换本地旧副本；读取期间
 * 被实时改写或删除的 id 才由本地新事实接管，其余历史仍从快照铺入。
 */
describe('agents store — 历史快照与在途冲突收敛', () => {
  const AID = '@vfs/agent/s1'
  const snapshot = (messages: unknown[]) => {
    adrApi.readAdr.mockResolvedValue({ text: JSON.stringify({ messages }) })
  }
  const ids = (store: ReturnType<typeof useAgentsStore>) =>
    store.getAgentMessages(AID).map((m) => m.id)

  beforeEach(() => {
    setActivePinia(createPinia())
    agentApi.listAgents.mockResolvedValue([])
  })

  it('快照即权威：本地不在快照里的节点不保留（在途节点由增量通道继续收敛）', async () => {
    const store = useAgentsStore()
    store.hydrateFromHistory(AID, [
      { id: 'u1', principal: { kind: 'person', principal_adr: "@vfs/person/local" }, type: 'body', seq: 1, content: '问题' },
    ] as never)
    store.applyTranscriptMessage(AID, {
      id: 'skel-live',
      type: 'skeleton',
      status: 'streaming',
      content: '半截',
    } as never)

    snapshot([{ id: 'u1', principal: { kind: 'person', principal_adr: "@vfs/person/local" }, type: 'body', seq: 1, content: '问题' }])
    await store.loadMessages(AID)

    expect(ids(store)).toEqual(['u1'])
  })

  it('终态且不在快照里的本地节点被丢弃（被删除的陈旧副本不得复活）', async () => {
    const store = useAgentsStore()
    store.applyTranscriptMessage(AID, { id: 'ghost', type: 'body', status: 'completed' } as never)

    snapshot([{ id: 'h1', type: 'body', seq: 1 }])
    await store.loadMessages(AID)

    expect(ids(store)).toEqual(['h1'])
  })

  it('快照里的节点整条替换：内容与状态都以快照为准', async () => {
    const store = useAgentsStore()
    store.applyTranscriptMessage(AID, {
      id: 'a1',
      type: 'body',
      status: 'streaming',
      content: '半截',
    } as never)

    snapshot([{ id: 'a1', type: 'body', seq: 3, status: 'completed', content: '完整' }])
    await store.loadMessages(AID)

    const [a1] = store.getAgentMessages(AID)
    expect(a1.content).toBe('完整')
    expect(a1.status).toBe('completed')
  })

  it('整份读取期间到达的实时消息保留，快照里的其余历史仍铺入', async () => {
    const store = useAgentsStore()
    let resolveRead!: (messages: unknown[]) => void
    agentApi.readAgentTranscript.mockReturnValueOnce(new Promise((resolve) => { resolveRead = resolve }))

    const pending = store.loadMessages(AID)
    store.applyTranscriptMessage(AID, { id: 'live', type: 'body', seq: 2, content: '实时消息' } as never)
    resolveRead([{ id: 'old', type: 'body', seq: 1, content: '旧快照' }])
    await pending

    expect(ids(store)).toEqual(['old', 'live'])
  })

  it('读取期间只保护发生冲突的节点：更新保留、删除不复活、未冲突旧节点被快照纠正', async () => {
    const store = useAgentsStore()
    store.hydrateFromHistory(AID, [
      { id: 'u1', type: 'body', seq: 1, content: '旧问题' },
      { id: 'u2', type: 'body', seq: 2, content: '待删除' },
      { id: 'stale', type: 'body', seq: 3, content: '本地陈旧' },
    ] as never)
    let resolveRead!: (messages: unknown[]) => void
    agentApi.readAgentTranscript.mockReturnValueOnce(new Promise((resolve) => { resolveRead = resolve }))

    const pending = store.loadMessages(AID)
    store.applyTranscriptMessage(AID, { id: 'u1', type: 'body', content: '实时更新' } as never)
    store.applyTranscriptMessage(AID, { id: 'u2', status: 'removed' } as never)
    store.applyTranscriptMessage(AID, { id: 'live', type: 'body', seq: 4, content: '实时新增' } as never)
    resolveRead([
      { id: 'u1', type: 'body', seq: 1, content: '旧快照' },
      { id: 'u2', type: 'body', seq: 2, content: '旧快照' },
      { id: 'stale', type: 'body', seq: 3, content: '快照纠正' },
      { id: 'history', type: 'body', seq: 5, content: '新历史' },
    ])
    await pending

    expect(ids(store)).toEqual(['u1', 'stale', 'live', 'history'])
    expect(store.getAgentMessages(AID).find((m) => m.id === 'u1')?.content).toBe('实时更新')
    expect(store.getAgentMessages(AID).find((m) => m.id === 'stale')?.content).toBe('快照纠正')
  })

  it('冷启动读取期间删除本地尚不存在的节点，旧快照不得将其复活', async () => {
    const store = useAgentsStore()
    let resolveRead!: (messages: unknown[]) => void
    agentApi.readAgentTranscript.mockReturnValueOnce(new Promise((resolve) => { resolveRead = resolve }))

    const pending = store.loadMessages(AID)
    store.applyTranscriptMessage(AID, { id: 'ghost', status: 'removed' } as never)
    resolveRead([
      { id: 'ghost', type: 'body', seq: 1, content: '已删除的旧快照' },
      { id: 'history', type: 'body', seq: 2, content: '仍应加载的历史' },
    ])
    await pending

    expect(ids(store)).toEqual(['history'])
  })

  it('两次整份读取乱序返回时，只有最新请求可以落地', async () => {
    const store = useAgentsStore()
    let resolveFirst!: (messages: unknown[]) => void
    let resolveSecond!: (messages: unknown[]) => void
    agentApi.readAgentTranscript
      .mockReturnValueOnce(new Promise((resolve) => { resolveFirst = resolve }))
      .mockReturnValueOnce(new Promise((resolve) => { resolveSecond = resolve }))

    const first = store.loadMessages(AID)
    const second = store.loadMessages(AID)
    resolveSecond([{ id: 'new', type: 'body', content: '新快照' }])
    await second
    resolveFirst([{ id: 'old', type: 'body', content: '旧快照' }])
    await first

    expect(ids(store)).toEqual(['new'])
  })
})

/**
 * 智能体节点状态收敛：**零回读**。
 *
 * 旧机制里有「终态丢失自愈」（对账回读）——那是对「变更通道不重放」的补丁层，
 * 已整体删除。现在唯一的数据链路是：智能体节点状态由变更载荷就地收敛；
 * 消息终态由后端保证落库，本地陈旧副本在下次快照直载（切换智能体 / 重开）时纠正。
 * 因此任何状态下都不回读——状态迁移是幂等的，后端权威节点视图会持续覆盖。
 */
describe('agents store — 智能体节点状态收敛（零回读）', () => {
  const AID = '@vfs/agent/s1'

  beforeEach(() => {
    setActivePinia(createPinia())
    captured.scopes.length = 0
    captured.handlers.length = 0
    stopAgentNodeSync()
    adrApi.readAdr.mockReset()
    adrApi.statAdr.mockReset()
    startAgentNodeSync(useAgentsStore())
  })

  it('智能体转空闲（含本地仍有 streaming 节点）→ 不回读，状态由载荷就地落定', async () => {
    const store = useAgentsStore()
    store.applyTranscriptMessage(AID, {
      id: 'tc1',
      type: 'skeleton',
      status: 'streaming',
      content: '{}',
    } as never)

    emit({ path: AID, data: agentNode({ name: AID, status: 'active' }) })
    await flushPromises()

    expect(adrApi.readAdr, '状态收敛零回读：对账自愈已删除').not.toHaveBeenCalled()
  })

  it('智能体仍在运行时同样零回读（在途节点是合法的）', async () => {
    const store = useAgentsStore()
    store.applyTranscriptMessage(AID, {
      id: 'tc1',
      type: 'skeleton',
      status: 'streaming',
    } as never)

    emit({ path: AID, data: agentNode({ name: AID, status: 'working' }) })
    await flushPromises()

    expect(adrApi.readAdr).not.toHaveBeenCalled()
    expect(store.getAgentMessages(AID)[0].status).toBe('streaming')
  })
})

/**
 * 存储号与本地号的关系：**权威号就地落定，不回读**。
 *
 * `seq` 是唯一的顺序锚点，但它有两套来源：未落库的节点拿到的是**本地游标**发的号
 * （`nextSeq`），落库后拿到的是**存储**分配的号。存储回包携带的权威号直接覆盖本地号
 * （幂等更新），顺序随之自动恢复——旧的「分叉标记 + 转空闲回读」是对账补丁，已删除。
 */
describe('agents store — 存储号就地落定，不回读', () => {
  const AID = '@vfs/agent/s1'

  beforeEach(() => {
    setActivePinia(createPinia())
    captured.scopes.length = 0
    captured.handlers.length = 0
    stopAgentNodeSync()
    adrApi.readAdr.mockReset()
    adrApi.statAdr.mockReset()
    startAgentNodeSync(useAgentsStore())
  })

  /** 把智能体节点状态推成「不忙」 */
  async function goIdle() {
    emit({ path: AID, data: agentNode({ name: AID, status: 'active' }) })
    await flushPromises()
  }

  it('本地号被存储号替换 ⇒ 就地覆盖（顺序随权威号恢复），不回读', async () => {
    const store = useAgentsStore()
    // 上一轮的产物：存储号 5 / 6，本地游标因此被抬到 6
    store.hydrateFromHistory(AID, [
      { id: 'h1', type: 'body', seq: 5, status: 'completed', content: '旧的' },
      { id: 'h2', type: 'body', seq: 6, status: 'completed', content: '旧的' },
    ] as never)
    // 用户发送：本地游标发号 7（此刻存储还没落库）
    store.applyTranscriptMessage(AID, {
      id: 'u1',
      principal: { kind: 'person', principal_adr: "@vfs/person/local" },
      type: 'body',
      status: 'completed',
      content: '问题',
    } as never)
    expect(store.getAgentMessages(AID).map((m) => m.id), '此刻它排在末尾').toEqual([
      'h1',
      'h2',
      'u1',
    ])

    // 存储回包：权威号是 4（截断 / 压缩后存储重排过号）⇒ 就地覆盖本地号
    store.applyTranscriptMessage(AID, {
      id: 'u1',
      principal: { kind: 'person', principal_adr: "@vfs/person/local" },
      type: 'body',
      seq: 4,
      status: 'completed',
      content: '问题',
    } as never)

    expect(store.getAgentMessages(AID).map((m) => m.id), '以存储号为锚点重排').toEqual([
      'u1',
      'h1',
      'h2',
    ])

    // 转空闲：零回读（对账已删除）
    await goIdle()
    expect(adrApi.readAdr).not.toHaveBeenCalled()
  })

  it('权威号与本地号一致 ⇒ 无变化（幂等）', async () => {
    const store = useAgentsStore()
    store.hydrateFromHistory(AID, [
      { id: 'h1', type: 'body', seq: 1, status: 'completed', content: '旧的' },
    ] as never)
    // 本地游标发号 2，随后存储也说是 2 —— 两套号没有分叉
    store.applyTranscriptMessage(AID, { id: 'u1', type: 'body', status: 'completed' } as never)
    store.applyTranscriptMessage(AID, {
      id: 'u1',
      type: 'body',
      seq: 2,
      status: 'completed',
    } as never)

    expect(store.getAgentMessages(AID).map((m) => m.id)).toEqual(['h1', 'u1'])

    await goIdle()
    expect(adrApi.readAdr).not.toHaveBeenCalled()
  })
})

/**
 * 实时状态（`agentStatuses`）的唯一变更通道。
 *
 * 收敛前有四处各自手写「展开 → 合并 → 整体替换」，其中最隐蔽的一处是**缺省值**：
 * 条目一旦存在，`getAgentStaleReason` 就会按 `last_event_at` 算「多久没消息了」，
 * 若某处把缺省值写成 0，刚建出来的条目会被立刻判成「状态已过期 N 分钟」——
 * 界面凭空报「连接已断开」，而没有任何测试会失败。
 * 这组用例锁的正是这些**不会报错的错**。
 */
describe('agents store — 实时状态的唯一变更通道', () => {
  const AID = '@vfs/agent/s1'

  beforeEach(() => {
    setActivePinia(createPinia())
    agentApi.listAgents.mockResolvedValue([])
  })

  it('putStatus：自动推进 last_event_at，并忽略调用方传入的时间戳', () => {
    const store = useAgentsStore()
    const t0 = Date.now()

    store.putStatus(AID, { last_event_at: 0, activity: '处理中…' })

    const st = store.getAgentStatus(AID)
    expect(st.activity).toBe('处理中…')
    expect(st.last_event_at, 'last_event_at 由通道统一维护').toBeGreaterThanOrEqual(t0)
  })

  it('消息落地写 last_preview 时同样推进时间戳（写入方不手动维护它）', () => {
    const store = useAgentsStore()
    const t0 = Date.now()

    store.applyTranscriptMessage(AID, {
      id: 'a1',
      principal: { kind: 'agent', principal_adr: "@vfs/agent/main" },
      type: 'body',
      content: '回答',
    } as never)

    const st = store.getAgentStatus(AID)
    expect(st.last_preview).toBe('回答')
    expect(st.last_event_at).toBeGreaterThanOrEqual(t0)
  })

  it('水合建出的状态条目**不会**被立刻判成过期（初值必须是当前时刻，不是 0）', () => {
    const store = useAgentsStore()
    // 空历史：这条路径必须仍然建出条目（否则下面的断言会因「没有条目」而假通过）
    store.hydrateFromHistory(AID, [])

    expect(store.getAgentStatus(AID).last_event_at).toBeGreaterThan(0)
    expect(store.getAgentStaleReason(AID)).toBeNull()
  })

  it('摘掉状态条目（删除智能体）后不再报过期，且消息一并清空', () => {
    const store = useAgentsStore()
    store.putStatus(AID, { status: VDFS_STATUS_WORKING })
    expect(store.getAgentStatus(AID).status).toBe(VDFS_STATUS_WORKING)

    store.dropAgentState(AID)

    // 条目没了 ⇒ 回到「从未有过事件」，而不是留下一条 last_event_at 很旧的陈旧状态
    expect(store.getAgentStaleReason(AID)).toBeNull()
    expect(store.getAgentMessages(AID)).toEqual([])
  })
})

describe('agents store — 清单刷新的权威收敛与竞态保护', () => {
  const AID = '@vfs/agent/s1'
  const serverItem = (status: string, extra: Record<string, unknown> = {}) => ({
    agent_adr: AID,
    message_count: 2,
    updated_at: 10,
    status,
    metadata: {},
    ...extra,
  })
  let store: ReturnType<typeof useAgentsStore>

  beforeEach(() => {
    setActivePinia(createPinia())
    store = useAgentsStore()
    store.list.push(serverItem('active') as never)
    chime.playCompletionChime.mockClear()
  })

  it.each([
    ['active', 'completed'],
    ['active', 'aborted'],
    ['failed', 'failed'],
  ])('清单 %s / %s 终态清掉陈旧 working，并同步错误与结局', async (status, outcome) => {
    store.putStatus(AID, { status: 'working' })
    store.list[0] = { ...store.list[0], status: 'working' }
    agentApi.listAgents.mockResolvedValue([
      serverItem(status, { outcome, ...(status === 'failed' ? { error: '上游 429' } : {}) }),
    ] as never)

    await store.refreshList()

    expect(store.list[0].status).toBe(status)
    expect(store.list[0].outcome).toBe(outcome)
    expect(store.getAgentStatus(AID).status).toBe(status)
    expect(store.isAgentWorking(AID)).toBe(false)
    expect(store.getAgentError(AID)).toBe(status === 'failed' ? '上游 429' : null)
    expect(chime.playCompletionChime).toHaveBeenCalledWith(outcome, AID)
  })

  it('已入队未开轮的 active 清单快照不推翻本地乐观 working（也不误响提示音）', async () => {
    store.setAgentStatus(AID, 'working')
    agentApi.listAgents.mockResolvedValue([serverItem('active')] as never)

    await store.refreshList()

    expect(store.list[0].status).toBe('working')
    expect(store.getAgentStatus(AID).status).toBe('working')
    expect(chime.playCompletionChime).not.toHaveBeenCalled()
  })

  it('清单读取期间新建智能体不会被旧快照丢掉', async () => {
    let resolve!: (items: never[]) => void
    agentApi.listAgents.mockImplementation(() => new Promise<never[]>((done) => { resolve = done }))
    const pending = store.refreshList()
    store.setAgentStatus('new', 'active')
    resolve([])

    await pending

    expect(store.list.map((it) => it.agent_adr)).toEqual(['new'])
  })

  it('旧清单回包不能打回请求期间新开始的发送 / 恢复', async () => {
    let resolve!: (items: never[]) => void
    agentApi.listAgents.mockImplementation(() => new Promise<never[]>((done) => { resolve = done }))
    const pending = store.refreshList()
    store.setAgentStatus(AID, 'working')
    resolve([serverItem('active')] as never)

    await pending

    expect(store.list[0].status).toBe('working')
    expect(store.getAgentStatus(AID).status).toBe('working')
  })

  it('旧清单回包不能覆盖请求期间更新的失败终态', async () => {
    let resolve!: (items: never[]) => void
    agentApi.listAgents.mockImplementation(() => new Promise<never[]>((done) => { resolve = done }))
    const pending = store.refreshList()
    store.applyAgentState(AID, agentNode({ status: 'failed', outcome: 'failed', error: 'boom' }) as never)
    resolve([serverItem('working')] as never)

    await pending

    expect(store.list[0].status).toBe('failed')
    expect(store.getAgentError(AID)).toBe('boom')
  })

  it('清单读取期间删除的智能体不会被旧快照复活', async () => {
    let resolve!: (items: never[]) => void
    agentApi.listAgents.mockImplementation(() => new Promise<never[]>((done) => { resolve = done }))
    const pending = store.refreshList()
    store.removeAgentLocal(AID)
    resolve([serverItem('active')] as never)

    await pending

    expect(store.list).toEqual([])
  })

  it('跨空间切换后，旧空间的清单回包不会写入新空间', async () => {
    store.agentSpace = '@vfs/agent'
    store.list = []
    let resolveOld!: (items: never[]) => void
    agentApi.listAgents
      .mockImplementationOnce(() => new Promise<never[]>((done) => { resolveOld = done }))
      .mockResolvedValueOnce([] as never)

    const oldRequest = store.refreshList()
    store.setAgentSpace('@vfs/sub/agent')
    resolveOld([serverItem('active')] as never)
    await oldRequest
    await flushPromises()

    expect(store.agentSpace).toBe('@vfs/sub/agent')
    expect(store.list).toEqual([])
  })
})

/**
 * 智能体运行态 —— 唯一来源是**智能体节点的变更帧**
 * （落地口 `applyAgentState`，全量节点视图 ⇒ 零回读）。
 *
 * 同一批变更还挂在 `agentNodeSync` 上做防抖重拉清单；两条收敛路径幂等且同源。
 */
describe('agents store — 智能体运行态（节点视图帧）', () => {
  const AID = '@vfs/agent/s1'

  let store: ReturnType<typeof useAgentsStore>

  beforeEach(() => {
    setActivePinia(createPinia())
    captured.scopes.length = 0
    captured.handlers.length = 0
    stopAgentNodeSync()
    store = useAgentsStore()
    store.list.push({ agent_adr: AID, message_count: 0, updated_at: 0, status: 'active', metadata: {} } as never)
    chime.playCompletionChime.mockClear()
    // 本组断言「这一帧不得触发整表重拉」，故调用计数必须从零起算
    // （前面的用例声明「当前空间」时会正常触发一次清单刷新）
    agentApi.listAgents.mockClear()
    adrApi.statAdr.mockReset()
    adrApi.readAdr.mockResolvedValue({ text: '{"messages":[]}' })
  })

  it('节点视图就地落 status / 标题 / 计数，零回读、零整表重拉', () => {
    store.titles[AID] = '新对话'
    store.list[0] = { ...store.list[0], metadata: { title: '新对话' } }

    store.applyAgentState(AID, agentNode({ status: 'working', message_count: 7 }) as never)

    // 状态是**节点属性**，随帧送达 ⇒ 不必也不能回读
    expect(adrApi.statAdr, '运行态帧带全量视图：不得回读').not.toHaveBeenCalled()
    expect(store.list[0].status).toBe('working')
    expect(store.list[0].message_count).toBe(7)
    expect(store.isAgentWorking(AID)).toBe(true)
    // 标题也随节点自述就地更新，不因为一次状态迁移把整张清单重拉一遍
    expect(store.titles[AID]).toBe('解释一下 VDFS 的地址模型')
    expect(store.list[0].metadata?.title).toBe('解释一下 VDFS 的地址模型')
    expect(agentApi.listAgents).not.toHaveBeenCalled()
  })

  it('failed 是独立的智能体状态，不是 active + 布尔标志', () => {
    store.applyAgentState(
      AID,
      agentNode({ status: 'failed', outcome: 'failed', error: '上游 429' }) as never,
    )

    expect(store.getAgentStatus(AID).status).toBe('failed')
    expect(store.isAgentFailed(AID)).toBe(true)
    expect(store.isAgentWorking(AID)).toBe(false)
    // 智能体级错误是**节点属性**（覆盖"错误发生在任何消息节点创建之前"的场景）
    expect(store.getAgentError(AID)).toBe('上游 429')
  })

  it('新一轮开始（working）时节点不带 error ⇒ 上一轮错误自动清空', () => {
    store.list[0] = { ...store.list[0], status: 'failed' }
    store.setAgentError(AID, '上一轮的错误')

    store.applyAgentState(AID, agentNode({ status: 'working' }) as never)

    expect(store.getAgentError(AID)).toBeNull()
    expect(store.isAgentFailed(AID)).toBe(false)
  })

  it('失败后直接恢复成功 ⇒ 错误与「错误」活动文字都清除', () => {
    store.applyAgentState(AID, agentNode({ status: 'working' }) as never)
    store.applyAgentState(
      AID,
      agentNode({ status: 'failed', outcome: 'failed', error: 'boom' }) as never,
    )
    expect(store.getAgentStatus(AID).activity).toBe('错误')

    store.applyAgentState(
      AID,
      agentNode({ status: 'active', outcome: 'completed' }) as never,
    )

    expect(store.getAgentError(AID)).toBeNull()
    expect(store.getAgentStatus(AID).activity).toBeUndefined()
    expect(store.getAgentStatus(AID).outcome).toBe('completed')
    expect(store.list[0].outcome).toBe('completed')
    expect(store.list[0].error).toBeUndefined()
  })

  it('提示音只在 working → 非 working 的**迁移**上响，音色取 outcome', () => {
    // ① 空闲 → 空闲：不是迁移，不响
    store.applyAgentState(AID, agentNode({ status: 'active' }) as never)
    expect(chime.playCompletionChime).not.toHaveBeenCalled()

    // ② 空闲 → 运行中：是迁移，但不是"结束"，不响
    store.applyAgentState(AID, agentNode({ status: 'working' }) as never)
    expect(chime.playCompletionChime).not.toHaveBeenCalled()

    // ③ 运行中 → 空闲（正常结束）：响 completed
    store.applyAgentState(AID, agentNode({ status: 'active', outcome: 'completed' }) as never)
    expect(chime.playCompletionChime).toHaveBeenCalledWith('completed', AID)

    // ④ 中止与失败各取自己的音色（结局是状态，不靠"谁先到"区分）
    store.applyAgentState(AID, agentNode({ status: 'working' }) as never)
    store.applyAgentState(AID, agentNode({ status: 'active', outcome: 'aborted' }) as never)
    expect(chime.playCompletionChime).toHaveBeenLastCalledWith('aborted', AID)

    store.applyAgentState(AID, agentNode({ status: 'working' }) as never)
    store.applyAgentState(
      AID,
      agentNode({ status: 'failed', outcome: 'failed', error: 'boom' }) as never,
    )
    expect(chime.playCompletionChime).toHaveBeenLastCalledWith('failed', AID)
    expect(chime.playCompletionChime).toHaveBeenCalledTimes(3)
  })

  it('状态未变时不覆盖消息节点派生的活动文字', () => {
    store.applyAgentState(AID, agentNode({ status: 'working' }) as never)
    store.putStatus(AID, { activity: '正在思考…' })

    // 同状态重复到达（如一轮里的多条运行态帧）：activity 原样保留
    store.applyAgentState(AID, agentNode({ status: 'working' }) as never)

    expect(store.getAgentStatus(AID).activity).toBe('正在思考…')
  })
})

/**
 * 惰性重取账本的回放（[] 前端半，`hydrateFromHistory` 的那一段）。
 *
 * 覆盖「跨刷新保留」的**后半句**：全量快照会把本地已释放的骨架子树带回来
 * （后端从不知道前端释放过），账本说它折叠着就得再摘一次——否则刷新后
 * 子树全须重新长出来，折叠 chip 的计数与实际持有对不上。
 * 顺带钉两条清偿：骨架已不在 ⇒ 摘条目；智能体删除 ⇒ 摘整段。
 */
describe('agents store — 惰性重取账本回放', () => {
  const AID = '@vfs/agent/s1'
  const LEDGER_KEY = 'symbio.releasedSkeletons'
  const tree = [
    { id: 'skel', type: 'skeleton', status: 'completed', seq: 1 },
    { id: 'a', parent_id: 'skel', type: 'body', status: 'completed', seq: 2 },
    { id: 'b', parent_id: 'a', type: 'notice', status: 'completed', seq: 3 },
    { id: 'keep', type: 'body', status: 'completed', seq: 4 },
  ]
  const ids = (store: ReturnType<typeof useAgentsStore>) =>
    store.getAgentMessages(AID).map((m) => m.id)

  beforeEach(() => {
    setActivePinia(createPinia())
    localStorage.clear()
    agentApi.listAgents.mockResolvedValue([])
  })

  it('账本说释放着 ⇒ 水合后再摘一次子树（root 与无关节点保留，条目不动）', () => {
    const store = useAgentsStore()
    const released = useReleasedSkeletonsStore()
    released.markReleased(AID, 'skel', statsOf(tree.slice(1) as never))

    store.hydrateFromHistory(AID, tree as never)

    expect(ids(store)).toEqual(['skel', 'keep'])
    // 条目**不摘**：下次水合（切走再切回）还要摘
    expect(released.isReleased(AID, 'skel')).toBe(true)
  })

  it('未释放的骨架不受回放影响（子树整棵留在 store）', () => {
    const store = useAgentsStore()
    store.hydrateFromHistory(AID, tree as never)
    expect(ids(store)).toEqual(['skel', 'a', 'b', 'keep'])
  })

  it('骨架已不在快照里 ⇒ 清偿条目（被截断的账不留在 localStorage）', () => {
    const store = useAgentsStore()
    const released = useReleasedSkeletonsStore()
    released.markReleased(AID, 'skel', statsOf(tree.slice(1) as never))
    released.markReleased(AID, 'still-here', statsOf([]))

    store.hydrateFromHistory(AID, [
      { id: 'still-here', type: 'skeleton', status: 'completed', seq: 1 },
      { id: 'x', parent_id: 'still-here', type: 'body', status: 'completed', seq: 2 },
    ] as never)

    expect(released.isReleased(AID, 'skel')).toBe(false)
    expect(released.isReleased(AID, 'still-here')).toBe(true)
    // 只清「骨架已不在」的那条；仍在的条目原样保留
    expect(Object.keys(JSON.parse(localStorage.getItem(LEDGER_KEY)!)[AID])).toEqual(['still-here'])
  })

  it('dropAgentState 同批清偿账本（智能体删除后条目永驻只会误判同 id 新智能体）', () => {
    const store = useAgentsStore()
    const released = useReleasedSkeletonsStore()
    released.markReleased(AID, 'skel', statsOf(tree.slice(1) as never))

    store.dropAgentState(AID)

    expect(released.isReleased(AID, 'skel')).toBe(false)
    expect(JSON.parse(localStorage.getItem(LEDGER_KEY)!)).toEqual({})
  })
})

/**
 * 「本智能体放行」——把智能体的执行阈值抬一档。
 *
 * 这条动作**不新增任何授权事实**：`authz.granted` 仍由用户对那一次调用的批准写，
 * 它只改智能体 metadata 里的一个字段（后端 `resolve_agent_params` 把它落成
 * `ctx[RISK_LEVEL]`）。所以判据全落在「写了什么 / 什么时候不写 / 写失败怎么办」
 * 三件事上。
 */
describe('agents store —「本智能体放行」只抬阈值', () => {
  const AID = '@vfs/agent/s1'
  let store: ReturnType<typeof useAgentsStore>

  beforeEach(() => {
    setActivePinia(createPinia())
    agentApi.updateAgent.mockClear()
    store = useAgentsStore()
    store.list.push({
      agent_adr: AID,
      message_count: 0,
      updated_at: 0,
      status: 'active',
      metadata: { risk_level: 'medium' },
    } as never)
  })

  it('抬到本次调用的风险档：一次 metadata 写 + 本地镜射', async () => {
    expect(await store.raiseAgentRiskLevel(AID, 'high')).toBe('high')

    expect(agentApi.updateAgent).toHaveBeenCalledWith(AID, { risk_level: 'high' })
    // 镜射进 store 的两处：清单项的 metadata（后端视角）与回填后的选择 map（UI 视角）
    expect(store.list[0].metadata?.risk_level).toBe('high')
    expect(store.getAgentRiskLevel(AID)).toBe('high')
  })

  it('已经是该档 ⇒ 不写（一次无意义的写会广播一次资源变更、白重拉清单）', async () => {
    await store.raiseAgentRiskLevel(AID, 'high')
    agentApi.updateAgent.mockClear()

    expect(await store.raiseAgentRiskLevel(AID, 'high')).toBe('high')
    expect(agentApi.updateAgent).not.toHaveBeenCalled()
  })

  it('只抬不降：更严的一档不写，返回当前实际档位', async () => {
    await store.raiseAgentRiskLevel(AID, 'high')
    agentApi.updateAgent.mockClear()

    expect(await store.raiseAgentRiskLevel(AID, 'low')).toBe('high')
    expect(agentApi.updateAgent).not.toHaveBeenCalled()
    expect(store.getAgentRiskLevel(AID)).toBe('high')
  })

  it('写失败不镜射：不会留下「界面已经改了、后端没改」的半截状态', async () => {
    agentApi.updateAgent.mockRejectedValueOnce(new Error('boom'))

    await expect(store.raiseAgentRiskLevel(AID, 'high')).rejects.toThrow('boom')
    expect(store.getAgentRiskLevel(AID)).toBe('medium')
    expect(store.list[0].metadata?.risk_level).toBe('medium')
  })
})

/**
 * 选中**不在本空间清单里**的智能体（子智能体）——面板要的自述从哪来。
 *
 * 子智能体住在父智能体内部的清单目录下（`<挂载目录>/<父智能体>/subagent/<子>`），
 * 后端清单只扫挂载目录的直接子目录，因此它**不会**出现在 `list` 里。可详情页
 * 选中它时，面板的 `activeWorkdir` / 标题 / 运行态全从「清单项」取：不登记那一份，
 * 面板就退化成「请先选工作目录」，转写明明读到了也不显示（用户报的「子智能体窗口
 * 打不开、没有内容」）。
 */
describe('agents store — 选中不在清单里的智能体（子智能体）', () => {
  let store: ReturnType<typeof useAgentsStore>

  /** 子智能体节点：`ext = agent`，但住在父智能体的 `subagent` 目录下 */
  function subAgentNode(over: Record<string, unknown> = {}) {
    return {
      path: `${SCHEME.mountDir}/p1/subagent/s2`,
      name: 's2',
      title: '子智能体 · 检索资料',
      kind: 'agent',
      ext: 'agent',
      status: 'active',
      access: 'rw',
      metadata: { workdir: 'D:/work/a' },
      ...over,
    } as never
  }

  beforeEach(() => {
    setActivePinia(createPinia())
    captured.scopes.length = 0
    captured.handlers.length = 0
    stopAgentNodeSync()
    store = useAgentsStore()
    startAgentNodeSync(store)
    agentApi.listAgents.mockResolvedValue([])
  })

  it('按节点自述补上 activeWorkdir / 标题，且**不往清单里塞**一条外来智能体', async () => {
    // 地址就是渲染器给的完整智能体地址（见 Agent.vue）
    await store.selectAgent(`${SCHEME.mountDir}/p1/subagent/s2`, subAgentNode())
    await flushPromises()

    expect(store.activeAdr).toBe('@vfs/agent/p1/subagent/s2')
    expect(store.activeWorkdir, '没有它，面板只显示「请先选工作目录」').toBe('D:/work/a')
    expect(store.activeTitle).toBe('子智能体 · 检索资料')
    expect(store.list, '清单仍是后端清单，不被外来智能体污染').toHaveLength(0)
  })

  it('清单里没有它 ⇒ activeAgentListed 为 false（面板据此跳过「请先选工作目录」）', async () => {
    await store.selectAgent(`${SCHEME.mountDir}/p1/subagent/s2`, subAgentNode())
    await flushPromises()

    expect(store.activeAgentListed, '不在清单里').toBe(false)
    expect(store.activeWorkdir, '但 workdir 仍取自节点自述').toBe('D:/work/a')
  })

  it('不给不在清单里的智能体兜底补绑 workdir（不偷偷改写它的 metadata）', async () => {
    // 「最近使用目录」有值 ⇒ 兜底补绑那条路本来是会被触发的
    vi.mocked(getLastWorkdir).mockReturnValue('D:/last-used')
    adrApi.writeAdr.mockClear()
    adrApi.writeAdr.mockResolvedValue({ created: false })

    // 节点自述里没有 workdir：这正是会掉进兜底分支的形状
    await store.selectAgent(`${SCHEME.mountDir}/p1/subagent/s2`, subAgentNode({ metadata: {} }))
    await flushPromises()

    expect(store.activeWorkdir).toBeUndefined()
    expect(
      adrApi.writeAdr,
      '子智能体是父智能体派出去的一段执行记录，不该被补绑一个「最近使用目录」',
    ).not.toHaveBeenCalled()
    vi.mocked(getLastWorkdir).mockReturnValue('')
  })

  it('清单里查得到时以清单为准（登记过的那份不会盖住后端数据）', async () => {
    // 先登记一份过期的自述（workdir = a）
    await store.selectAgent(`${SCHEME.mountDir}/p1/subagent/s2`, subAgentNode())
    expect(store.activeWorkdir).toBe('D:/work/a')

    // 同一个地址出现在清单里，且后端给的是新值（b）
    // ⚠️ 清单项的形状是 `AgentListItem`（`agent_adr` 是身份）——映射由
    // `services/agent.listAgents` 做，这里直接给映射后的结果。
    agentApi.listAgents.mockResolvedValue([
      {
        agent_adr: '@vfs/agent/p1/subagent/s2',
        name: '子智能体 · 检索资料',
        message_count: 0,
        updated_at: 0,
        status: 'active',
        metadata: { workdir: 'D:/work/b' },
      },
    ] as never)
    await store.refreshList()
    await store.selectAgent(`${SCHEME.mountDir}/p1/subagent/s2`, subAgentNode())
    await flushPromises()

    expect(store.list).toHaveLength(1)
    expect(store.activeWorkdir, '清单优先').toBe('D:/work/b')
  })
})

/**
 * 收件箱气泡的收敛动作（排队中的用户消息 → 「待发送」气泡）。
 *
 * `agentInboxSync` 把实时帧翻译成对 store 的四个 sink 调用；这里锁的是 sink 落地后的
 * 收敛语义。它们与清单 / 运行态互不重叠——不触发任何 vdfs 回读，是纯本地状态变更。
 * 顺序是核心：队列是 FIFO，气泡上下顺序就是消费顺序，打乱会让「第二条先跑」看着像 bug。
 */
describe('agents store — 收件箱气泡的收敛动作', () => {
  let store: ReturnType<typeof useAgentsStore>

  beforeEach(() => {
    setActivePinia(createPinia())
    store = useAgentsStore()
    adrApi.runAction.mockReset()
    adrApi.runAction.mockResolvedValue({ ok: true, data: [] })
  })

  it('applyInboxItem 按到达顺序追加，且空 id / 空 entry 不入账', () => {
    store.applyInboxItem('s1', { id: 'i1', label: '第一条' })
    store.applyInboxItem('s1', { id: 'i2', label: '第二条' })
    store.applyInboxItem('', { id: 'i3', label: '无智能体' })
    store.applyInboxItem('s1', { id: '', label: '无条目' })

    expect(store.getInboxItems('s1').map((e) => e.id)).toEqual(['i1', 'i2'])
  })

  it('applyInboxItem 对已存在的 id 只更新文案、不挪位置（后端重发帧幂等）', () => {
    store.applyInboxItem('s1', { id: 'i1', label: '旧' })
    store.applyInboxItem('s1', { id: 'i2', label: '第二' })
    store.applyInboxItem('s1', { id: 'i1', label: '新' })

    expect(store.getInboxItems('s1')).toEqual([
      { id: 'i1', label: '新' },
      { id: 'i2', label: '第二' },
    ])
  })

  it('removeInboxItem 只移除命中项，未命中 / 空队列是无操作', () => {
    store.applyInboxItem('s1', { id: 'i1', label: '一' })
    store.applyInboxItem('s1', { id: 'i2', label: '二' })

    store.removeInboxItem('s1', 'i1')
    expect(store.getInboxItems('s1').map((e) => e.id)).toEqual(['i2'])

    store.removeInboxItem('s1', '不存在')
    expect(store.getInboxItems('s1').map((e) => e.id)).toEqual(['i2'])
    store.removeInboxItem('s2', 'i2')
    expect(store.getInboxItems('s2')).toEqual([])
  })

  it('setInboxItems 整份替换，且不同智能体互不串扰', () => {
    store.applyInboxItem('s1', { id: 'old', label: '旧' })
    store.applyInboxItem('s2', { id: 'keep', label: '保留' })

    store.setInboxItems('s1', [{ id: 'new', label: '权威清单' }])

    expect(store.getInboxItems('s1')).toEqual([{ id: 'new', label: '权威清单' }])
    expect(store.getInboxItems('s2')).toEqual([{ id: 'keep', label: '保留' }])
  })

  it('补列期间实时新增保留、实时删除不会被旧快照复活', async () => {
    let resolveList!: (value: { ok: boolean; data: Array<Record<string, unknown>> }) => void
    adrApi.runAction.mockReturnValue(new Promise<{
      ok: boolean
      data: Array<Record<string, unknown>>
    }>((resolve) => { resolveList = resolve }))

    const pending = store.refreshInbox('s1')
    store.applyInboxItem('s1', { id: 'live', label: '实时新增' })
    store.removeInboxItem('s1', 'gone')
    resolveList({ ok: true, data: [{ id: 'gone', label: '旧快照' }] })
    await pending

    expect(adrApi.runAction).toHaveBeenCalledWith('s1', 'agent.list_inbox')
    expect(store.getInboxItems('s1')).toEqual([{ id: 'live', label: '实时新增' }])
  })
})
