/**
 * useChatConnection — 智能体连接（发起动作 + 消息树派生）单测
 *
 * 本 composable 不订阅任何通道、不写 store 权威状态——它只做三件事：
 * **发起动作**（send / abort / resume）、**乐观置位**、**从 store 派生消息树**。
 * 因此这里全部用桩：store、VDFS 出站（`runAction`）都是可断言的假实现。
 *
 * 钉住的约定：
 * 1. **消息树**：空内容叶子（流式的占位空 body / notice）不渲染，
 *    但**带子节点的容器必须保留**；`removeMessage` 是**本地覆盖**、不污染 store；
 *    parent 不可见的悬挂节点升为根（不丢消息）。
 * 2. **乐观置位**：send 立刻置 working 并清智能体级错误——这是「零回读」的前提，
 *    随后由后端节点状态覆盖。
 * 2b. **不做乐观回显**：发言是对**智能体地址**发一次 `message.post`，落库发生在
 *    "被消费那一刻"。前端抢先生成节点会让"已发出"与"已处理"在界面上无法区分，
 *    因此 "消息出现在流里"只能由后端的权威帧说了算。
 * 2c. **输入面只有完整地址，没有内部地址拼接**（本文件的核心约定）：三个动作
 *    都落在智能体地址 `<A>` 本身；恢复 / 展开 / 切换用载荷里的 `message_id` 指向
 *    目标消息。「住在哪个空间」由地址承载——这正是子智能体空间里发消息不再跑到
 *    父智能体的原因（路由是 address-less 的，恒落在根实例上）。
 * 3. **失败收敛**：send 失败置 failed；仅当**没有在途消息**承载错误时才落智能体级
 *    错误（否则根级节点与智能体级会重复报错）。
 * 4. **跨智能体保护**：resume 的目标是别的智能体时，**不动本智能体状态**
 *    （子智能体的工具调用不能误改父智能体的「处理中」）。
 * 5. **agent_busy 是现状不是失败**：回落 `active`，绝不置 `failed`
 *    ——否则会显示一个并不存在的失败终态，且重试按钮不消失。
 *
 * 6. `send` 的 `onSendComplete` 在**成功与失败**两条路径都触发（名字是 complete），
 *    上层可据此复位发送态，不会在成功时卡住。
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import type { ChatNode } from '@/schemas/chat_node'
import {
  NODE_STATUS_STREAMING,
  NODE_STATUS_WAITING_USER_ACTION,
  NODE_KIND_BODY,
  NODE_KIND_SKELETON,
  NODE_KIND_TYPING,
} from '@/schemas/chat_node'
import { typingIdOf } from '@/registry/messageTypes'
import {
  VDFS_STATUS_ACTIVE,
  VDFS_STATUS_FAILED,
  VDFS_STATUS_WORKING,
  ADR_ACTION_ABORT,
  ADR_ACTION_CLEAR,
  ADR_ACTION_EXPAND_SKELETON,
  ADR_ACTION_SWITCH_BRANCH,
} from '@/schemas/adr'

/** 本智能体的完整地址（地址即身份） */
const ADDR = '/root/agent/s1'

const hoisted = vi.hoisted(() => {
  return {
    /** writeAdr 的调用记录（连接层不应再写地址，断言保持为空） */
    writes: [] as Array<{ path: string; text: string; opts?: unknown }>,
    /** runAction 的调用记录 */
    actions: [] as Array<{ path: string; action: string; payload?: unknown; ctx?: unknown }>,
    /** postToAgent 的调用记录（发言走契约的请求体形状，不套节点） */
    sends: [] as Array<{ agentAdr: string; request: unknown; ctx?: unknown }>,
    writeAdr: vi.fn(),
    runAction: vi.fn(),
    postToAgent: vi.fn(),
    showToast: vi.fn(),
    store: {} as Record<string, unknown>,
    /** useReleasedSkeletonsStore 的桩：本文件只关心 expandSkeleton 会摘除释放标记 */
    released: {} as Record<string, unknown>,
    /** logger 的桩（判据 5 的告警断言走它） */
    logger: { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() },
  }
})

vi.mock('@/services/adr', () => ({
  writeAdr: hoisted.writeAdr,
  runAction: hoisted.runAction,
}))
// 只替掉发请求那一跳：`messagePostOf` 保持真实实现——本文件的断言要的是
// **线上形状**（平字段），不是界面节点。
vi.mock('@/services/agent', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/services/agent')>()
  return { ...actual, postToAgent: hoisted.postToAgent }
})
vi.mock('@/stores/agents', () => ({ useAgentsStore: () => hoisted.store }))
vi.mock('@/composables/useToast', () => ({ useToast: () => ({ showToast: hoisted.showToast }) }))
// 纯函数（subtreeOf / statsOf / forgetAgent）保持真实实现——断言要的就是
// 它们的真实产物；被桩掉的只有 store（useReleasedSkeletonsStore）。
vi.mock('@/stores/skeletonLazy', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/stores/skeletonLazy')>()
  return { ...actual, useReleasedSkeletonsStore: () => hoisted.released }
})
vi.mock('@/utils/logger', () => ({ logger: hoisted.logger }))

import { useChatConnection, type UseChatConnectionOptions } from '../useChatConnection'

function makeStore(over: Record<string, unknown> = {}) {
  return {
    getAgentMessages: vi.fn(() => [] as ChatNode[]),
    isAgentWorking: vi.fn(() => false),
    applyTranscriptMessage: vi.fn(),
    applyTranscriptMessages: vi.fn(),
    removeMessages: vi.fn(),
    putStatus: vi.fn(),
    setAgentError: vi.fn(),
    setAgentStatus: vi.fn(),
    getAgentMode: vi.fn(() => 'interactive'),
    getAgentRiskLevel: vi.fn(() => 'medium'),
    getAgentWorkdir: vi.fn(() => '/work'),
    ...over,
  }
}

/** 建一个连接（默认就是本智能体；测别的智能体时显式覆盖） */
function conn(over: Partial<UseChatConnectionOptions> = {}) {
  return useChatConnection({ agentAdr: ADDR, ...over })
}

function msg(over: Partial<ChatNode> = {}): ChatNode {
  return { id: 'm1', type: NODE_KIND_BODY, content: 'hi', seq: 1, ...over }
}

beforeEach(() => {
  hoisted.writes.length = 0
  hoisted.actions.length = 0
  hoisted.sends.length = 0
  hoisted.writeAdr.mockReset()
  hoisted.runAction.mockReset()
  hoisted.postToAgent.mockReset()
  hoisted.showToast.mockReset()
  hoisted.logger.warn.mockReset()
  hoisted.logger.error.mockReset()
  hoisted.writeAdr.mockImplementation(async (path: string, text: string, opts?: unknown) => {
    hoisted.writes.push({ path, text, opts })
    return { created: true }
  })
  hoisted.runAction.mockImplementation(
    async (path: string, action: string, payload?: unknown, ctx?: unknown) => {
      hoisted.actions.push({ path, action, payload, ctx })
      return { action, ok: true, message: 'ok' }
    },
  )
  hoisted.postToAgent.mockImplementation(
    async (agentAdr: string, request: unknown, ctx?: unknown) => {
      hoisted.sends.push({ agentAdr, request, ctx })
      return { id: "x" }
    },
  )
  hoisted.store = makeStore()
  hoisted.released = { markExpanded: vi.fn(), markReleased: vi.fn(), isReleased: vi.fn(() => false), summaryOf: vi.fn() }
})

describe('messageTree — 从 store 派生', () => {
  it('空地址 → 空树（不查 store）', () => {
    const c = conn({ agentAdr: '' })
    expect(c.messageTree.value).toEqual([])
  })

  it('按 parent_id 组装成树，子节点按 seq 排序', () => {
    hoisted.store = makeStore({
      getAgentMessages: vi.fn(() => [
        msg({ id: 'root', seq: 1 }),
        msg({ id: 'b', parent_id: 'root', seq: 3 }),
        msg({ id: 'a', parent_id: 'root', seq: 2 }),
      ]),
    })
    const c = conn()
    const tree = c.messageTree.value
    expect(tree).toHaveLength(1)
    expect(tree[0].children?.map((m) => m.id)).toEqual(['a', 'b'])
    // 子节点的 parent 引用要挂上（渲染树上溯要用）
    expect(tree[0].children?.[0].parent?.id).toBe('root')
  })

  it('parent 不可见的悬挂节点升为根（不丢消息）', () => {
    hoisted.store = makeStore({
      getAgentMessages: vi.fn(() => [msg({ id: 'orphan', parent_id: 'gone', seq: 1 })]),
    })
    const c = conn()
    expect(c.messageTree.value.map((m) => m.id)).toEqual(['orphan'])
  })

  it('空内容叶子被过滤（流式的占位空节点）', () => {
    hoisted.store = makeStore({
      getAgentMessages: vi.fn(() => [
        msg({ id: 'blank', type: NODE_KIND_BODY, content: '\n\n', seq: 1 }),
        msg({ id: 'real', seq: 2 }),
      ]),
    })
    const c = conn()
    expect(c.messageTree.value.map((m) => m.id)).toEqual(['real'])
  })

  it('带子节点的空内容容器**保留**（它是容器不是占位）', () => {
    hoisted.store = makeStore({
      getAgentMessages: vi.fn(() => [
        msg({ id: 'skel', type: NODE_KIND_SKELETON, content: '', seq: 1 }),
        msg({ id: 'child', parent_id: 'skel', content: 'x', seq: 2 }),
      ]),
    })
    const c = conn()
    expect(c.messageTree.value.map((m) => m.id)).toEqual(['skel'])
  })

  it('非正文 / 折叠叶的空内容节点不过滤（如空骨架有意义）', () => {
    hoisted.store = makeStore({
      getAgentMessages: vi.fn(() => [msg({ id: 'tool', type: NODE_KIND_SKELETON, content: '', seq: 1 })]),
    })
    const c = conn()
    expect(c.messageTree.value.map((m) => m.id)).toEqual(['tool'])
  })

  it('removeMessage 是本地覆盖：树里消失，store 不被改', () => {
    const get = vi.fn(() => [msg({ id: 'a', seq: 1 }), msg({ id: 'b', seq: 2 })])
    hoisted.store = makeStore({ getAgentMessages: get })
    const c = conn()
    expect(c.messageTree.value).toHaveLength(2)
    c.removeMessage('a')
    expect(c.messageTree.value.map((m) => m.id)).toEqual(['b'])
    // store 未被动过：不写一个删除语义到权威状态里
    expect(hoisted.store.applyTranscriptMessage).not.toHaveBeenCalled()
  })

  it('按智能体隔离：另一智能体的删除不影响本智能体', () => {
    hoisted.store = makeStore({
      getAgentMessages: vi.fn(() => [msg({ id: 'a', seq: 1 })]),
    })
    const c1 = conn()
    const c2 = conn({ agentAdr: '/root/agent/s2' })
    c1.removeMessage('a')
    expect(c1.messageTree.value).toHaveLength(0)
    expect(c2.messageTree.value).toHaveLength(1)
  })
})

describe('typing 占位合成（端到端：合成挂进 messageTree）', () => {
  // 根级、正在 streaming 的骨架就是 typing 的宿主（形状判据：无父 + skeleton）
  const runHost = (status: ChatNode['status']): ChatNode => ({
    id: 'run1',
    type: NODE_KIND_SKELETON,
    status,
    seq: 1,
  })

  it('streaming 空骨架 → 树里出现一条 typing 子', () => {
    hoisted.store = makeStore({
      getAgentMessages: vi.fn(() => [runHost(NODE_STATUS_STREAMING)]),
    })
    const tree = conn().messageTree.value
    expect(tree).toHaveLength(1)
    expect(tree[0].children?.map((c) => c.id)).toEqual([typingIdOf('run1')])
    expect(tree[0].children?.[0].type).toBe(NODE_KIND_TYPING)
  })

  it('真实子到达 → typing 让位（替换），不再合成', () => {
    hoisted.store = makeStore({
      getAgentMessages: vi.fn(() => [
        runHost(NODE_STATUS_STREAMING),
        msg({ id: 'txt', parent_id: 'run1', seq: 2, status: NODE_STATUS_STREAMING }),
      ]),
    })
    const tree = conn().messageTree.value
    expect(tree[0].children?.map((c) => c.id)).toEqual(['txt'])
  })

  it('骨架收束 → typing 消失（父收束）', () => {
    hoisted.store = makeStore({
      getAgentMessages: vi.fn(() => [runHost('completed')]),
    })
    const tree = conn().messageTree.value
    expect(tree[0].children ?? []).toHaveLength(0)
  })
})

describe('派生状态 — isLoading / isWaitingApproval', () => {
  it('空地址一律 false', () => {
    const c = conn({ agentAdr: '' })
    expect(c.isLoading.value).toBe(false)
    expect(c.isWaitingApproval.value).toBe(false)
  })

  it('isLoading 跟随 store.isAgentWorking', () => {
    hoisted.store = makeStore({ isAgentWorking: vi.fn(() => true) })
    expect(conn().isLoading.value).toBe(true)
  })

  it('有等待许可的消息 → isWaitingApproval', () => {
    hoisted.store = makeStore({
      getAgentMessages: vi.fn(() => [msg({ status: NODE_STATUS_WAITING_USER_ACTION })]),
    })
    expect(conn().isWaitingApproval.value).toBe(true)
  })

  it('isConnected 恒为 true（连接状态由全局消费端收敛）', () => {
    expect(conn().isConnected.value).toBe(true)
  })
})

describe('send — 智能体地址上的 message.post + 乐观置位', () => {
  it('动作落在完整智能体地址，载荷是那条消息，ctx 带 workdir', async () => {
    const c = conn()
    // 返回值 = 是否真的入队成功：输入区据此决定要不要恢复草稿
    await expect(c.send(msg({ id: 'u1', content: '你好' }))).resolves.toBe(true)
    expect(hoisted.sends).toHaveLength(1)
    const a = hoisted.sends[0]
    // 落点就是智能体地址本身；线上是契约的平字段（节点不上线）
    expect(a.agentAdr).toBe(ADDR)
    expect(a.request).toEqual({ id: 'u1', text: '你好' })
    // workdir 走调用上下文：后端把它作为 start_turn 回退链的第一档
    expect(a.ctx).toEqual({ workdir: '/work', agent_adr: ADDR })
    // 不再写任何内部地址
    expect(hoisted.writes).toHaveLength(0)
  })

  it('子智能体空间的智能体：动作落在它**自己那个空间**的地址（不落回根空间）', async () => {
    const subAddr = '/root/agent/reviewer/agent/sub-1'
    const c = conn({ agentAdr: subAddr })
    await c.send(msg({ id: 'u1' }))
    expect(hoisted.sends[0].agentAdr).toBe(subAddr)
    expect((hoisted.sends[0].ctx as Record<string, unknown>).agent_adr).toBe(subAddr)
  })

  it('乐观置位：置 working + 清智能体级错误，但**不写消息**', async () => {
    const c = conn()
    await c.send(msg({ id: 'u1' }))
    expect(hoisted.store.putStatus).toHaveBeenCalledWith(
      ADDR,
      expect.objectContaining({ status: VDFS_STATUS_WORKING }),
    )
    expect(hoisted.store.setAgentError).toHaveBeenCalledWith(ADDR, null)
    expect(hoisted.store.setAgentStatus).toHaveBeenCalledWith(ADDR, VDFS_STATUS_WORKING)
    // 发言只是入队：消息何时出现在流里由**后端消费**决定（权威帧），前端不抢先生成
    expect(hoisted.store.applyTranscriptMessage).not.toHaveBeenCalled()
  })

  it('缺智能体地址 → 不发请求，如实置 failed + 智能体级错误', async () => {
    const onSendComplete = vi.fn()
    const c = conn({ agentAdr: '', onSendComplete })
    await expect(c.send(msg({ id: 'u1' }))).resolves.toBe(false)
    expect(hoisted.sends).toHaveLength(0)
    expect(hoisted.store.setAgentError).toHaveBeenCalledWith(
      '',
      expect.stringContaining('缺少完整智能体地址'),
    )
    expect(onSendComplete).toHaveBeenCalled()
  })

  it('失败 → 置 failed；无在途消息时落智能体级错误', async () => {
    hoisted.postToAgent.mockRejectedValueOnce(new Error('IPC 断了'))
    const onSendComplete = vi.fn()
    const c = conn({ onSendComplete })
    await expect(c.send(msg({ id: 'u1' }))).resolves.toBe(false)
    expect(hoisted.store.putStatus).toHaveBeenCalledWith(
      ADDR,
      expect.objectContaining({ status: VDFS_STATUS_FAILED }),
    )
    expect(hoisted.store.setAgentError).toHaveBeenCalledWith(ADDR, expect.stringContaining('IPC 断了'))
    expect(onSendComplete).toHaveBeenCalled()
  })

  it('失败但有在途消息 → 不落智能体级错误（避免根级节点与智能体级重复报错）', async () => {
    hoisted.postToAgent.mockRejectedValueOnce(new Error('IPC 断了'))
    hoisted.store = makeStore({
      getAgentMessages: vi.fn(() => [msg({ id: 'streaming', status: NODE_STATUS_STREAMING })]),
    })
    const c = conn()
    await c.send(msg({ id: 'u1' }))
    // putStatus(failed) 仍要有，但 setAgentError 只在最后一次（null）与失败时区分
    const errorCalls = (hoisted.store.setAgentError as ReturnType<typeof vi.fn>).mock.calls
    expect(errorCalls.every((args) => args[1] === null)).toBe(true)
  })

  it('onSendComplete 在成功路径也触发（名字是 complete，不是 failed）', async () => {
    const onSendComplete = vi.fn()
    const c = conn({ onSendComplete })
    await expect(c.send(msg({ id: 'u1' }))).resolves.toBe(true)
    expect(onSendComplete).toHaveBeenCalledTimes(1)
  })
})

describe('abort — 两个动作，都作用在智能体地址上', () => {
  it('中止在途轮次 + 清空排队（成对，缺一个就会「点了停止它又跑起来」）', async () => {
    const c = conn()
    await c.abort()
    const [abortCall, clearCall] = hoisted.actions
    expect(abortCall.path).toBe(ADDR)
    expect(abortCall.action).toBe(ADR_ACTION_ABORT)
    expect(clearCall.path).toBe(ADDR)
    expect(clearCall.action).toBe(ADR_ACTION_CLEAR)
    expect((abortCall.ctx as Record<string, unknown>).agent_adr).toBe(ADDR)
    expect(c.isStopping.value).toBe(false)
    expect(c.stopNotice.value).toEqual({ tone: 'success', text: '已停止当前请求' })
  })

  it('子智能体空间：两个动作都打在子空间地址上', async () => {
    const subAddr = '/root/agent/reviewer/agent/sub-1'
    const c = conn({ agentAdr: subAddr })
    await c.abort()
    expect(hoisted.actions.map((a) => a.path)).toEqual([subAddr, subAddr])
  })

  it('出站失败不抛出（abort 是尽力而为）', async () => {
    hoisted.runAction.mockRejectedValue(new Error('x'))
    const c = conn()
    await expect(c.abort()).resolves.toBeUndefined()
    expect(hoisted.runAction).toHaveBeenCalled()
  })

  it('一个失败不影响另一个发出（停在途 / 清排队互不依赖）', async () => {
    hoisted.runAction
      .mockRejectedValueOnce(new Error('abort 失败'))
      .mockResolvedValueOnce({ action: 'clear', ok: true, message: 'ok' })
    const c = conn()
    await c.abort()
    expect(hoisted.runAction.mock.calls.map((call) => call[1])).toEqual([ADR_ACTION_ABORT, ADR_ACTION_CLEAR])
  })

  it('★ 连点 / 重复 Esc 在请求期和权威终态帧到达前都只发一次', async () => {
    const working = ref(true)
    hoisted.store = makeStore({ isAgentWorking: vi.fn(() => working.value) })
    let release!: () => void
    const gate = new Promise<void>((resolve) => { release = resolve })
    hoisted.runAction.mockImplementation(
      async (path: string, action: string, payload?: unknown, ctx?: unknown) => {
        hoisted.actions.push({ path, action, payload, ctx })
        await gate
        return { action, ok: true, message: 'ok' }
      },
    )
    const c = conn()

    const first = c.abort()
    await c.abort() // 第一个调用已置 stopping，第二个调用必须被同步 latch 拦下
    expect(c.isStopping.value).toBe(true)
    expect(c.stopNotice.value?.text).toContain('正在停止')
    await vi.waitFor(() => expect(hoisted.actions).toHaveLength(2))

    release()
    await first
    expect(hoisted.actions).toHaveLength(2)
    // IPC 已回执但 store 仍 working ⇒ 权威状态帧未到，仍不允许再发一对请求。
    expect(c.isStopping.value).toBe(true)
    await c.abort()
    expect(hoisted.actions).toHaveLength(2)

    working.value = false
    expect(c.isStopping.value).toBe(false)
  })

  it('缺智能体地址 → 不发动作，持久状态与 assertive toast 都说明无法定位', async () => {
    const c = conn({ agentAdr: '' })
    await c.abort()
    expect(hoisted.actions).toHaveLength(0)
    expect(c.isStopping.value).toBe(false)
    expect(c.stopNotice.value).toMatchObject({ tone: 'error', text: expect.stringContaining('无法定位智能体地址') })
    expect(hoisted.showToast).toHaveBeenCalledWith('error', expect.stringContaining('无法定位智能体地址'))
  })

  it('abort 失败 → 明确提示当前请求未能中止，clear 仍照发', async () => {
    hoisted.runAction.mockRejectedValueOnce(new Error('IPC 断了'))
    const c = conn()
    await expect(c.abort()).resolves.toBeUndefined()
    expect(hoisted.runAction.mock.calls.map((call) => call[1])).toEqual([ADR_ACTION_ABORT, ADR_ACTION_CLEAR])
    expect(c.stopNotice.value).toMatchObject({ tone: 'error', text: expect.stringContaining('当前请求未能中止') })
    expect(hoisted.showToast).toHaveBeenCalledWith('error', '当前请求未能中止，请重试')
  })

  it('clear 失败（拒绝）→ 单独提示排队消息未能清除', async () => {
    hoisted.runAction
      .mockResolvedValueOnce({ action: 'abort', ok: true, message: 'ok' })
      .mockRejectedValueOnce(new Error('IPC 断了'))
    const c = conn()
    await c.abort()
    expect(c.stopNotice.value).toMatchObject({ tone: 'error', text: expect.stringContaining('排队消息未能清除') })
    expect(hoisted.showToast).toHaveBeenCalledWith('error', '排队消息未能清除，请重试')
  })

  it('clear 回执 ok:false → 也报错，不把「停了」冒充成完整成功', async () => {
    hoisted.runAction
      .mockResolvedValueOnce({ action: 'abort', ok: true, message: 'ok' })
      .mockResolvedValueOnce({ action: 'clear', ok: false, message: '队列被占用' })
    const c = conn()
    await c.abort()
    expect(c.stopNotice.value).toMatchObject({ tone: 'error', text: expect.stringContaining('队列被占用') })
    expect(hoisted.showToast).toHaveBeenCalledWith('error', '排队消息未能清除：队列被占用')
  })

  it('没有在途轮次不是失败，但也给出明确的已停止反馈', async () => {
    hoisted.runAction.mockResolvedValueOnce({
      action: 'abort', ok: false, message: '智能体没有在途轮次',
    })
    const c = conn()
    await c.abort()
    expect(c.stopNotice.value).toEqual({ tone: 'success', text: '已停止：当前没有正在运行的请求' })
    expect(hoisted.showToast).not.toHaveBeenCalled()
  })

  it('终态状态帧只更新消息树，不重复停止 toast / 提示', async () => {
    const messages = ref<ChatNode[]>([])
    hoisted.store = makeStore({ getAgentMessages: vi.fn(() => messages.value) })
    const c = conn()
    await c.abort()
    const notice = c.stopNotice.value
    messages.value = [msg({ id: 'run', status: 'aborted' })]
    expect(c.messageTree.value).toHaveLength(1)
    messages.value = [msg({ id: 'run', status: 'aborted', error: '终态补帧' })]
    expect(c.messageTree.value).toHaveLength(1)
    expect(c.stopNotice.value).toEqual(notice)
    expect(hoisted.showToast).not.toHaveBeenCalled()
  })
})

describe('resume — 智能体恢复', () => {
  it('缺省目标 = options.agentAdr，动作落在智能体地址并携带 message_id', async () => {
    const c = conn()
    expect(await c.resume({ targetId: 't1', action: 'retry' })).toBe(true)
    expect(hoisted.actions).toHaveLength(1)
    const a = hoisted.actions[0]
    expect(a.path).toBe(ADDR)
    // 动作词就是 ResumeAction 的线上词形，不另造一套
    expect(a.action).toBe('agent.retry')
    expect(a.payload).toEqual({
      message_id: 't1',
      args: null,
      reason: null,
      answer: null,
      mode: 'interactive',
      risk_level: 'medium',
    })
    // 恢复不是入队：它用 message_id 指向当时那条消息的锚点
    expect(hoisted.writes).toHaveLength(0)
  })

  it('payload 的 args / reason / answer 原样带给后端', async () => {
    const c = conn()
    await c.resume({
      targetId: 't1',
      action: 'supply',
      args: { q: 1 },
      reason: '不对',
      answer: { a: 2 },
    })
    expect(hoisted.actions[0].payload).toMatchObject({
      args: { q: 1 },
      reason: '不对',
      answer: { a: 2 },
    })
  })

  it('指定 targetAgentAdr → 原样作为动作地址，载荷携带 message_id', async () => {
    const c = conn()
    const targetAdr = '@vfs/space-a/agents/child-1'
    await c.resume({ targetId: 't1', action: 'approve', targetAgentAdr: targetAdr })
    expect(hoisted.actions[0].path).toBe(targetAdr)
    expect(hoisted.actions[0].ctx).toMatchObject({ agent_adr: targetAdr })
    expect(hoisted.actions[0].payload).toMatchObject({ message_id: 't1' })
  })

  it('跨智能体恢复**不动本智能体状态**（子智能体工具调用不误改父智能体）', async () => {
    const c = conn()
    await c.resume({
      targetId: 't1',
      action: 'approve',
      targetAgentAdr: '@vfs/space-a/agents/child-1',
    })
    expect(hoisted.store.putStatus).not.toHaveBeenCalled()
    expect(hoisted.store.setAgentStatus).not.toHaveBeenCalled()
  })

  it('同智能体恢复：乐观置 working 并清错误', async () => {
    const c = conn()
    await c.resume({ targetId: 't1', action: 'retry_subtree' })
    expect(hoisted.store.putStatus).toHaveBeenCalledWith(
      ADDR,
      expect.objectContaining({ status: VDFS_STATUS_WORKING }),
    )
    expect(hoisted.store.setAgentError).toHaveBeenCalledWith(ADDR, null)
  })

  it('空目标地址或后端拒绝时返回 false，不冒充已受理', async () => {
    const unavailable = conn({ agentAdr: '' })
    expect(await unavailable.resume({ targetId: 't1', action: 'retry' })).toBe(false)
    expect(hoisted.actions).toHaveLength(0)

    hoisted.runAction.mockResolvedValueOnce({ action: 'retry', ok: false, message: '目标已不存在' })
    expect(await conn().resume({ targetId: 't1', action: 'retry' })).toBe(false)
  })

  it('agent_busy 回落 active，绝不置 failed（它是现状不是失败）', async () => {
    hoisted.runAction.mockResolvedValueOnce({
      action: 'retry',
      ok: false,
      message: '智能体正在处理中，无法 retry',
      data: { agent_adr: '@vfs/agent/s1', status: 'agent_busy' },
    })
    const c = conn()
    expect(await c.resume({ targetId: 't1', action: 'retry' })).toBe(false)
    expect(hoisted.store.putStatus).toHaveBeenLastCalledWith(
      ADDR,
      expect.objectContaining({ status: VDFS_STATUS_ACTIVE }),
    )
    const failedCalls = (hoisted.store.putStatus as ReturnType<typeof vi.fn>).mock.calls.filter(
      (args) => (args[1] as { status?: string })?.status === VDFS_STATUS_FAILED,
    )
    expect(failedCalls).toHaveLength(0)
  })

  it('出站失败 → 同智能体置 failed，跨智能体不置', async () => {
    hoisted.runAction.mockRejectedValueOnce(new Error('x'))
    const c = conn()
    expect(await c.resume({ targetId: 't1', action: 'retry' })).toBe(false)
    expect(hoisted.store.putStatus).toHaveBeenLastCalledWith(
      ADDR,
      expect.objectContaining({ status: VDFS_STATUS_FAILED }),
    )
  })
})

describe('expandSkeleton — 折叠骨架按需重取（只读）', () => {
  it('动作落在智能体地址，payload 带 message_id 与 depth，拿回的子树走唯一落地口装回转写', async () => {
    hoisted.runAction.mockResolvedValueOnce({
      action: 'expand_skeleton',
      ok: true,
      message: 'ok',
      data: { agent_adr: '@vfs/agent/s1', root: 't1', nodes: [{ id: 'c1', parent_id: 't1' }] },
    })
    const c = conn()
    await c.expandSkeleton('t1', 'all')
    // mockResolvedValueOnce 会替换掉记录用的基础实现，故从 mock.calls 取调用参数
    const [path, action, payload] = hoisted.runAction.mock.calls[0] as [
      string,
      string,
      Record<string, unknown>,
    ]
    expect(path).toBe(ADDR)
    expect(action).toBe(ADR_ACTION_EXPAND_SKELETON)
    expect(payload).toEqual({ message_id: 't1', depth: 'all' })
    // 只读：不动运行态
    expect(hoisted.store.putStatus).not.toHaveBeenCalled()
    expect(hoisted.store.setAgentStatus).not.toHaveBeenCalled()
    // 装回转写 + 摘除释放标记
    expect(hoisted.store.applyTranscriptMessages).toHaveBeenCalledWith(ADDR, [
      { id: 'c1', parent_id: 't1' },
    ])
    expect(hoisted.released.markExpanded).toHaveBeenCalledWith(ADDR, 't1')
  })

  it('未生效（ok:false 或无 nodes）→ 不装回、不摘标记', async () => {
    hoisted.runAction.mockResolvedValueOnce({
      action: 'expand_skeleton',
      ok: false,
      message: '骨架已不在',
    })
    const c = conn()
    await c.expandSkeleton('ghost')
    expect(hoisted.store.applyTranscriptMessages).not.toHaveBeenCalled()
    expect(hoisted.released.markExpanded).not.toHaveBeenCalled()
  })

  it('出站异常不抛出（尽力而为）', async () => {
    hoisted.runAction.mockRejectedValueOnce(new Error('IPC 断了'))
    const c = conn()
    await expect(c.expandSkeleton('t1')).resolves.toBeUndefined()
  })

  it('判据 5（反向）：取回 0 条而账本记着 N>0 ⇒ 保持释放态 + 告警', async () => {
    hoisted.runAction.mockResolvedValueOnce({
      action: 'expand_skeleton',
      ok: true,
      message: 'ok',
      data: { agent_adr: '@vfs/agent/s1', root: 't1', nodes: [] },
    })
    hoisted.released.summaryOf = vi.fn(() => ({ count: 3, byType: { body: 3 }, running: 0 }))
    const c = conn()
    await c.expandSkeleton('t1')
    // 不装回（本来也没有节点）、**不摘标记**——保持折叠态，用户可重试
    expect(hoisted.store.applyTranscriptMessages).not.toHaveBeenCalled()
    expect(hoisted.released.markExpanded).not.toHaveBeenCalled()
    expect(hoisted.logger.warn).toHaveBeenCalledWith(
      'useChatConnection',
      expect.stringContaining('取回 0 条，但账本记着 3 条'),
    )
  })

  it('取回 0 条而账本计数也是 0 ⇒ 正常的「本来就没子节点」，照常摘标记', async () => {
    hoisted.runAction.mockResolvedValueOnce({
      action: 'expand_skeleton',
      ok: true,
      message: 'ok',
      data: { agent_adr: '@vfs/agent/s1', root: 't1', nodes: [] },
    })
    hoisted.released.summaryOf = vi.fn(() => ({ count: 0, byType: {}, running: 0 }))
    const c = conn()
    await c.expandSkeleton('t1')
    expect(hoisted.released.markExpanded).toHaveBeenCalledWith(ADDR, 't1')
  })
})

describe('skeletonLazy — 折叠释放 / 展开重取（[] 前端半写侧）', () => {
  /** 一棵已完成骨架带两个后代（一个流式中） */
  const flat = (): ChatNode[] => [
    { id: 'skel', type: NODE_KIND_SKELETON, status: 'completed', seq: 1 },
    { id: 'c1', parent_id: 'skel', type: NODE_KIND_BODY, status: 'completed', seq: 2 },
    { id: 'c2', parent_id: 'skel', type: NODE_KIND_BODY, status: NODE_STATUS_STREAMING, seq: 3 },
  ]

  it('收起已终态骨架 ⇒ 摘掉后代（留 root）、账本记 stats', () => {
    hoisted.store = makeStore({ getAgentMessages: vi.fn(() => flat()) })
    const c = conn()
    c.skeletonLazy.onCollapse('skel', false)
    expect(hoisted.store.removeMessages).toHaveBeenCalledWith(ADDR, ['c1', 'c2'])
    expect(hoisted.released.markReleased).toHaveBeenCalledWith(ADDR, 'skel', {
      count: 2,
      byType: { body: 2 },
      running: 1,
    })
  })

  it('流式 / 待审批中的骨架**不释放**（不丢流式态）', () => {
    for (const status of [NODE_STATUS_STREAMING, NODE_STATUS_WAITING_USER_ACTION]) {
      hoisted.store = makeStore({
        getAgentMessages: vi.fn(() => [
          { id: 'skel', type: NODE_KIND_SKELETON, status, seq: 1 },
          { id: 'c1', parent_id: 'skel', type: NODE_KIND_BODY, seq: 2 },
        ]),
      })
      conn().skeletonLazy.onCollapse('skel', false)
      expect(hoisted.store.removeMessages).not.toHaveBeenCalled()
      expect(hoisted.released.markReleased).not.toHaveBeenCalled()
    }
  })

  it('无后代的骨架收起 ⇒ 不入账（没什么可释放）', () => {
    hoisted.store = makeStore({
      getAgentMessages: vi.fn(() => [{ id: 'skel', type: NODE_KIND_SKELETON, seq: 1 }]),
    })
    conn().skeletonLazy.onCollapse('skel', false)
    expect(hoisted.released.markReleased).not.toHaveBeenCalled()
  })

  it('展开时账本说释放着 ⇒ 触发按需重取；未释放 ⇒ 不发请求', async () => {
    hoisted.released.isReleased = vi.fn((_sid: string, mid: string) => mid === 'skel')
    const c = conn()
    c.skeletonLazy.onCollapse('skel', true)
    await vi.waitFor(() => expect(hoisted.runAction).toHaveBeenCalledTimes(1))
    expect(hoisted.runAction.mock.calls[0][1]).toBe(ADR_ACTION_EXPAND_SKELETON)

    hoisted.runAction.mockClear()
    c.skeletonLazy.onCollapse('other', true)
    await Promise.resolve()
    expect(hoisted.runAction).not.toHaveBeenCalled()
  })

  it('isReleased / summaryOf 按本智能体地址问账本（组件不持智能体地址）', () => {
    const c = conn()
    c.skeletonLazy.isReleased('skel')
    expect(hoisted.released.isReleased).toHaveBeenCalledWith(ADDR, 'skel')
    c.skeletonLazy.summaryOf('skel')
    expect(hoisted.released.summaryOf).toHaveBeenCalledWith(ADDR, 'skel')
  })
})

// ==================== 分支（ 并存两支 + 一个选中态）====================

/** 一条成员根：`selected` 决定它进不进可见集。 */
function branchRoot(id: string, candidates: string[], index: number, selected: boolean): ChatNode {
  return msg({
    id,
    seq: index + 1,
    type: NODE_KIND_SKELETON,
    content: '',
    meta: {
      branch: { group: candidates[0], candidates, index, total: candidates.length, selected },
    },
  })
}

describe('可见集 — 未选中支连同子树不渲染，但一条都没少', () => {
  /** 交出去的树上**所有**可见 id（根 + 逐层子），排序后好比对。 */
  const visibleIds = (tree: ChatNode[]): string[] =>
    tree.flatMap(m => [m.id, ...visibleIds(m.children ?? [])]).sort()

  /** 两支并存：t1（旧，未选中）带一条结果，t2（新，在读）带一条结果。 */
  function twoBranches(): ChatNode[] {
    return [
      msg({ id: 'u1', seq: 0, parent_id: undefined }),
      branchRoot('t1', ['t1', 't2'], 0, false),
      msg({ id: 'r1', seq: 2, parent_id: 't1', content: '第一次的答复' }),
      branchRoot('t2', ['t1', 't2'], 1, true),
      msg({ id: 'r2', seq: 4, parent_id: 't2', content: '重试的答复' }),
    ]
  }

  it('只画在读的那一支（含它的子孙）；共同祖先留着', () => {
    hoisted.store = makeStore({ getAgentMessages: vi.fn(twoBranches) })
    expect(visibleIds(conn().messageTree.value)).toEqual(['r2', 't2', 'u1'])
  })

  it('切过来之后画另一支——**数据一条没少**：藏的是可见集，不是 store', () => {
    const all = twoBranches()
    // 后端换的是标注（选择事实落库后重发组内帧），前端只是重算可见集
    const flipped = all.map(m => {
      const b = (m.meta as Record<string, any>)?.branch
      if (!b) return m
      return { ...m, meta: { ...m.meta, branch: { ...b, selected: m.id === 't1' } } }
    })
    hoisted.store = makeStore({ getAgentMessages: vi.fn(() => flipped) })
    expect(visibleIds(conn().messageTree.value)).toEqual(['r1', 't1', 'u1'])
    // 「看不见」≠「不存在」：集合本身一条没少，也没有谁被摘掉
    expect(flipped).toHaveLength(5)
    expect(hoisted.store.removeMessages).not.toHaveBeenCalled()
  })

  it('没有分支的智能体：可见集与原来一致（收敛排在空壳叶子之前不能改变它）', () => {
    const flat = [msg({ id: 'u1', seq: 0 }), msg({ id: 't1', seq: 1, parent_id: 'u1' })]
    hoisted.store = makeStore({ getAgentMessages: vi.fn(() => flat) })
    expect(visibleIds(conn().messageTree.value)).toEqual(['t1', 'u1'])
  })
})

describe('switchBranch — 一个动作，不动运行态', () => {
  it('落在智能体地址，载荷携带 message_id 与 {to}（目标候选 id 原样交回后端）', async () => {
    await conn().switchBranch('t2', 't1')
    expect(hoisted.actions).toHaveLength(1)
    const a = hoisted.actions[0]
    expect(a.path).toBe(ADDR)
    expect(a.action).toBe(ADR_ACTION_SWITCH_BRANCH)
    expect(a.payload).toEqual({ message_id: 't2', to: 't1' })
    expect(a.ctx).toEqual({ workdir: '/work', agent_adr: ADDR })
  })

  it('不置 working / failed：换个读法不是跑了一轮', async () => {
    const c = conn()
    await c.switchBranch('t2', 't1')
    expect(hoisted.store.putStatus).not.toHaveBeenCalled()
    expect(hoisted.store.setAgentStatus).not.toHaveBeenCalled()
    expect(hoisted.store.setAgentError).not.toHaveBeenCalled()
    expect(c.isLoading.value).toBe(false)
    // 也不经 `apply`：改的是选择格，不是任何一条消息
    expect(hoisted.store.applyTranscriptMessage).not.toHaveBeenCalled()
    expect(hoisted.writes).toHaveLength(0)
  })

  it('后端说没改成 ⇒ 出声（跨组被拒时界面停在原来那一支，只有这句话能补上差异）', async () => {
    hoisted.runAction.mockResolvedValueOnce({
      action: 'switch_branch',
      ok: false,
      message: 'm3 与 m1 不在同一分支组',
    })
    await conn().switchBranch('m1', 'm3')
    expect(hoisted.logger.warn).toHaveBeenCalled()
  })

  it('出站异常不抛出（尽力而为）', async () => {
    hoisted.runAction.mockRejectedValueOnce(new Error('IPC 断了'))
    await expect(conn().switchBranch('t2', 't1')).resolves.toBeUndefined()
    expect(hoisted.logger.error).toHaveBeenCalled()
  })
})
