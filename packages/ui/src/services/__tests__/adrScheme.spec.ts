/**
 * adrScheme —— 智能体地址方案的**运行期解析**
 *
 * 这三项以前是前端写死的常量（`VDFS_AGENT_DIR` / `VDFS_SEG_MESSAGES`），
 * 现在改成按数据认出来。本单测锁住「按什么认」：
 * - 挂载目录按 `new_type.ext = agent` 认（provider 的自述，不是名字）；
 * - 转写段按节点的场景语义 `seg = VDFS_SEG_VALUE_MESSAGES` 认（稳定协议词，不是展示名）；
 * - 收件箱段按 `seg = VDFS_SEG_VALUE_INBOX` 认（同款）。
 *
 * 之所以值得测：「认错」不报错，只会静默地把转写 / 发言写到错的地址上——
 * 那是灾难级且难查的失败。
 *
 * 另有一组锁**按挂载目录缓存**：智能体挂载不止一份（根空间 / 各子智能体空间各
 * 一棵完整子树），「住在哪个空间」是地址的一部分，缓存成一份全局的就会把
 * 子空间的智能体算到根空间头上。
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/utils/logger', () => ({
  logger: { error: vi.fn(), warn: vi.fn(), debug: vi.fn(), info: vi.fn() },
}))
const vdfs = vi.hoisted(() => ({ listAdr: vi.fn(), statAdr: vi.fn() }))
vi.mock('@/services/adr', () => ({ listAdr: vdfs.listAdr, statAdr: vdfs.statAdr }))

import {
  ensureAgentMountDir,
  ensureAgentScheme,
  ensureAdrAgentScheme,
  isAgentMountDir,
  resetAdrAgentScheme,
  agentSpaceOf,
  adrAgentScheme,
} from '../adrScheme'
import {
  VDFS_EXT_AGENT,
  VDFS_SEG_VALUE_INBOX,
  VDFS_SEG_VALUE_MESSAGES,
  type AdrNode,
} from '@/schemas/adr'
import { setAdrRoot } from '@/schemas/adrRoot'
// 回读理由是**词表**（独立模块，未被替身），断言按它取值——替身里不抄第二份
import { READBACK_REASON } from '../readback'

// 合成根：与根名无关（见 schemas/__tests__/adr.spec.ts 的说明）
setAdrRoot('@vfs')

function node(over: Partial<AdrNode> & { name: string }): AdrNode {
  return {
    path: over.name,
    title: over.name,
    kind: 'dir',
    status: 'active',
    access: 'l',
    ...over,
  }
}

/** 根清单：智能体挂载点靠 `new_type` 自述「可新建 agent」 */
function rootListing() {
  return [
    node({ name: 'model', new_type: { ext: 'model', title: '模型' } }),
    node({ name: 'agent', new_type: { ext: VDFS_EXT_AGENT, title: '智能体' } }),
  ]
}

/** 智能体清单：一个智能体叶子 */
function agentListing() {
  return [node({ name: 's1', kind: 'agent', ext: VDFS_EXT_AGENT })]
}

/** 智能体内部：两个集合段都靠 `kind` 认，与 `subagent` / `workdir` 并列 */
function agentChildren() {
  return [
    node({ name: 'message', seg: VDFS_SEG_VALUE_MESSAGES }),
    node({ name: 'inbox', seg: VDFS_SEG_VALUE_INBOX }),
    node({ name: 'subagent', kind: 'dir' }),
    node({ name: 'workdir', kind: 'dir' }),
  ]
}

describe('ensureAgentMountDir：按 new_type 认挂载点', () => {
  beforeEach(() => {
    resetAdrAgentScheme()
    vdfs.listAdr.mockReset()
    vdfs.statAdr.mockReset()
  })

  it('取「声明可新建 ext=agent」的那个子节点，而不是按名字', async () => {
    vdfs.listAdr.mockResolvedValueOnce({ path: '@vfs', node: node({ name: '' }), items: rootListing() })

    const mountDir = await ensureAgentMountDir()

    // 决定性的一点：名字若被改（比如注册成 conversations），这里照样认得出
    expect(mountDir).toBe('@vfs/agent')
    // 只给理由、不给路径 = 走 listAdr 的缺省参数（根锚点 adrRoot() = '@vfs'）
    expect(vdfs.listAdr).toHaveBeenCalledWith(READBACK_REASON.BOOTSTRAP)
  })

  it('幂等：第二次不再列目录（带缓存）', async () => {
    vdfs.listAdr.mockResolvedValueOnce({ path: '@vfs', node: node({ name: '' }), items: rootListing() })

    await ensureAgentMountDir()
    await ensureAgentMountDir()

    expect(vdfs.listAdr).toHaveBeenCalledTimes(1)
  })

  it('认不到挂载点时抛错（宁可报错，也不要订到拼错的地址上）', async () => {
    vdfs.listAdr.mockResolvedValueOnce({
      path: '@vfs',
      node: node({ name: '' }),
      items: [node({ name: 'model' })],
    })

    await expect(ensureAgentMountDir()).rejects.toThrow(/智能体挂载点未找到/)
  })
})

describe('ensureAgentScheme：按 seg 认两个集合段', () => {
  beforeEach(() => {
    resetAdrAgentScheme()
    vdfs.listAdr.mockReset()
    vdfs.statAdr.mockReset()
  })

  it('取智能体内部 kind = messages / inbox 的两个子目录（与子智能体 / 工作目录区分开）', async () => {
    vdfs.listAdr
      .mockResolvedValueOnce({ path: '@vfs', node: node({ name: '' }), items: rootListing() })
      .mockResolvedValueOnce({ path: '@vfs/agent', node: node({ name: 'agent' }), items: agentListing() })
      .mockResolvedValueOnce({ path: '@vfs/agent/s1', node: node({ name: 's1' }), items: agentChildren() })

    const scheme = await ensureAdrAgentScheme()

    expect(scheme).toEqual({
      mountDir: '@vfs/agent',
      messagesSeg: 'message',
      inboxSeg: 'inbox',
    })
    // 两个段**一次列目录同时取**：它们住在同一个父下，分两次解析就是两次 IPC
    expect(vdfs.listAdr).toHaveBeenCalledTimes(3)
    // 段目录在导航里是隐藏的 ⇒ 发现那一次调用必须带开关，否则认不出段名
    expect(vdfs.listAdr).toHaveBeenLastCalledWith(READBACK_REASON.BOOTSTRAP, '@vfs/agent/s1', {
      withHidden: true,
    })
  })

  it('展示名变了也认得出（这正是 kind 存在的理由）', async () => {
    vdfs.listAdr
      .mockResolvedValueOnce({ path: '@vfs', node: node({ name: '' }), items: rootListing() })
      .mockResolvedValueOnce({ path: '@vfs/agent', node: node({ name: 'agent' }), items: agentListing() })
      .mockResolvedValueOnce({
        path: '@vfs/agent/s1',
        node: node({ name: 's1' }),
        // 段名换成别的（后端改文案），kind 不变
        items: [
          node({ name: 'transcript', seg: VDFS_SEG_VALUE_MESSAGES }),
          node({ name: 'pending', seg: VDFS_SEG_VALUE_INBOX }),
          node({ name: 'subagent' }),
        ],
      })

    await expect(ensureAdrAgentScheme()).resolves.toEqual({
      mountDir: '@vfs/agent',
      messagesSeg: 'transcript',
      inboxSeg: 'pending',
    })
  })

  it('零智能体时抛错（集合段在智能体内部，推导不出来）', async () => {
    vdfs.listAdr
      .mockResolvedValueOnce({ path: '@vfs', node: node({ name: '' }), items: rootListing() })
      .mockResolvedValueOnce({ path: '@vfs/agent', node: node({ name: 'agent' }), items: [] })

    await expect(ensureAdrAgentScheme()).rejects.toThrow(/没有任何智能体可供推导/)
  })

  it('智能体内部没有 kind=messages 的子目录时抛错', async () => {
    vdfs.listAdr
      .mockResolvedValueOnce({ path: '@vfs', node: node({ name: '' }), items: rootListing() })
      .mockResolvedValueOnce({ path: '@vfs/agent', node: node({ name: 'agent' }), items: agentListing() })
      .mockResolvedValueOnce({
        path: '@vfs/agent/s1',
        node: node({ name: 's1' }),
        items: [node({ name: 'subagent' })],
      })

    await expect(ensureAdrAgentScheme()).rejects.toThrow(/没有 seg=messages/)
  })

  it('有转写段但没有收件箱段时也抛错（半个方案不能用：发言会写到错的地址）', async () => {
    vdfs.listAdr
      .mockResolvedValueOnce({ path: '@vfs', node: node({ name: '' }), items: rootListing() })
      .mockResolvedValueOnce({ path: '@vfs/agent', node: node({ name: 'agent' }), items: agentListing() })
      .mockResolvedValueOnce({
        path: '@vfs/agent/s1',
        node: node({ name: 's1' }),
        items: [node({ name: 'message', seg: VDFS_SEG_VALUE_MESSAGES }), node({ name: 'workdir' })],
      })

    await expect(ensureAdrAgentScheme()).rejects.toThrow(/没有 seg=inbox/)
  })
})

describe('按挂载目录缓存：子智能体空间是另一份方案', () => {
  beforeEach(() => {
    resetAdrAgentScheme()
    vdfs.listAdr.mockReset()
    vdfs.statAdr.mockReset()
  })

  it('传挂载目录 = 解析那个空间那份；与默认那份互不覆盖', async () => {
    const SUB = '@vfs/subagent/reviewer/agent'
    // 子空间的智能体内部：段名与根空间**可以不同**（都是展示名）
    vdfs.listAdr
      .mockResolvedValueOnce({
        path: SUB,
        node: node({ name: 'agent' }),
        items: [node({ name: 'sub-1', kind: 'agent', ext: VDFS_EXT_AGENT })],
      })
      .mockResolvedValueOnce({
        path: `${SUB}/sub-1`,
        node: node({ name: 'sub-1' }),
        items: [
          node({ name: 'transcript', seg: VDFS_SEG_VALUE_MESSAGES }),
          node({ name: 'pending', seg: VDFS_SEG_VALUE_INBOX }),
        ],
      })

    const sub = await ensureAgentScheme(SUB)

    expect(sub).toEqual({ mountDir: SUB, messagesSeg: 'transcript', inboxSeg: 'pending' })
    // 只列了子空间那两处，没有去碰根清单
    expect(vdfs.listAdr.mock.calls.map((c) => c[1])).toEqual([SUB, `${SUB}/sub-1`])
    // 子空间那份缓存住了：`adrAgentScheme(SUB)` 同步读得到
    expect(adrAgentScheme(SUB)).toEqual(sub)
    // 而**默认**那份还没解析过，仍不可用（不会被子空间那份顶替）
    expect(adrAgentScheme()).toBeNull()
  })
})

describe('地址拼接：后端两种口径都不能拼重', () => {
  beforeEach(() => {
    resetAdrAgentScheme()
    vdfs.listAdr.mockReset()
    vdfs.statAdr.mockReset()
  })

  it('path 已是全路径时直接用（曾拼成 <根>/<根>/agent ⇒ 读取转写 404）', async () => {
    vdfs.listAdr.mockResolvedValueOnce({
      path: '@vfs',
      node: node({ name: '' }),
      // 真实口径：根清单里挂载点的 path 就是展示全路径
      items: [
        node({ name: 'agent', path: '@vfs/agent', new_type: { ext: VDFS_EXT_AGENT, title: '智能体' } }),
      ],
    })

    await expect(ensureAgentMountDir()).resolves.toBe('@vfs/agent')
  })

  it('path 是段名时按父地址拼', async () => {
    vdfs.listAdr.mockResolvedValueOnce({
      path: '@vfs',
      node: node({ name: '' }),
      items: [
        node({ name: 'agent', path: 'agent', new_type: { ext: VDFS_EXT_AGENT, title: '智能体' } }),
      ],
    })

    await expect(ensureAgentMountDir()).resolves.toBe('@vfs/agent')
  })

  it('智能体节点的 path 是全路径时不再拼挂载目录', async () => {
    vdfs.listAdr
      .mockResolvedValueOnce({ path: '@vfs', node: node({ name: '' }), items: rootListing() })
      .mockResolvedValueOnce({
        path: '@vfs/agent',
        node: node({ name: 'agent' }),
        items: [node({ name: 's1', path: '@vfs/agent/s1', kind: 'agent', ext: VDFS_EXT_AGENT })],
      })
      .mockResolvedValueOnce({ path: '@vfs/agent/s1', node: node({ name: 's1' }), items: agentChildren() })

    await expect(ensureAdrAgentScheme()).resolves.toEqual({
      mountDir: '@vfs/agent',
      messagesSeg: 'message',
      inboxSeg: 'inbox',
    })
    // 列智能体内部用的是智能体自己的全路径，不是把它再挂到挂载目录下
    expect(vdfs.listAdr.mock.calls[2][1]).toBe('@vfs/agent/s1')
  })
})

describe('adrAgentScheme：同步读（事件回调用）', () => {
  beforeEach(() => {
    resetAdrAgentScheme()
    vdfs.listAdr.mockReset()
    vdfs.statAdr.mockReset()
  })

  it('未解析时返回 null —— 引导窗口内事件不路由，而不是拿错的段名去拼', () => {
    expect(adrAgentScheme()).toBeNull()
  })

  it('两者都就绪后才返回方案', async () => {
    vdfs.listAdr
      .mockResolvedValueOnce({ path: '@vfs', node: node({ name: '' }), items: rootListing() })
      .mockResolvedValueOnce({ path: '@vfs/agent', node: node({ name: 'agent' }), items: agentListing() })
      .mockResolvedValueOnce({ path: '@vfs/agent/s1', node: node({ name: 's1' }), items: agentChildren() })

    // 只解析挂载目录时，完整方案仍不可用（转写段还不知道）
    await ensureAgentMountDir()
    expect(adrAgentScheme()).toBeNull()

    await ensureAdrAgentScheme()
    expect(adrAgentScheme()).toEqual({
      mountDir: '@vfs/agent',
      messagesSeg: 'message',
      inboxSeg: 'inbox',
    })
  })
})

/**
 * `isAgentMountDir` —— 判断「这个地址是不是智能体挂载目录」。
 *
 * 它存在的理由是一类**地址形态混淆**：智能体节点自己的 `ext` 也是 `agent`
 * （所以都归智能体渲染器），但只有挂载目录的 `new_type.ext` 是 `agent`。
 * 把这个判据写错，前端就会拿 `<挂载目录>/<id>`（甚至 `<id>/subagent`）当空间，
 * 后续每次寻址都按 `<那个地址>/<id>/…` 拼，得到一串
 * 「智能体内部不存在该路径」「没有 kind=messages 的子节点」。
 */
describe('isAgentMountDir：按父目录自述分辨挂载目录与智能体叶子', () => {
  beforeEach(() => {
    resetAdrAgentScheme()
    vdfs.listAdr.mockReset()
    vdfs.statAdr.mockReset()
  })

  it('声明 new_type.ext = agent 的目录 = 挂载目录', async () => {
    vdfs.statAdr.mockResolvedValue(
      node({ name: 'agent', new_type: { ext: VDFS_EXT_AGENT, title: '智能体' } }),
    )

    await expect(isAgentMountDir('@vfs/agent')).resolves.toBe(true)
    expect(vdfs.statAdr).toHaveBeenCalledWith(READBACK_REASON.BOOTSTRAP, '@vfs/agent')
  })

  it('智能体节点（ext = agent 但不是目录）与子智能体清单都不是挂载目录', async () => {
    // 智能体叶子：ext 撞了，但没有 new_type（new_type 是「这里能新建什么」的声明）
    vdfs.statAdr.mockResolvedValueOnce(node({ name: 's1', kind: 'agent', ext: VDFS_EXT_AGENT }))
    await expect(isAgentMountDir('@vfs/agent')).resolves.toBe(false)

    // 子智能体清单：kind 自成一类，同样没有 new_type
    vdfs.statAdr.mockResolvedValueOnce(node({ name: 'subagent', kind: 'subagent' }))
    await expect(isAgentMountDir('@vfs/agent/s1/subagent')).resolves.toBe(false)
  })

  it('自述读不到时返回 null（不否决）—— 一次 IPC 抖动不该把正常智能体判成不可用', async () => {
    vdfs.statAdr.mockResolvedValueOnce(null)
    await expect(isAgentMountDir('@vfs/agent')).resolves.toBeNull()
  })

  it('已解析过的挂载不必再 stat（根空间那份 / 各子空间那份都在缓存里）', async () => {
    vdfs.listAdr.mockResolvedValueOnce({ path: '@vfs', node: node({ name: '' }), items: rootListing() })
    await ensureAgentMountDir()

    await expect(isAgentMountDir('@vfs/agent')).resolves.toBe(true)
    expect(vdfs.statAdr).not.toHaveBeenCalled()
  })
})

/**
 * `agentSpaceOf` —— 一个智能体条目**属于哪个空间**。
 *
 * 这是「子智能体打不开」的修复点：子智能体的地址是
 * `<挂载目录>/<父智能体>/subagent/<子>`，比普通智能体多嵌两段。若拿父目录当空间
 * （`parseAdrAgentAddr` 的机械切分就是这样），后续每一次寻址都按一个不存在的
 * 空间拼，得到「智能体内部不存在该路径」「没有 kind=messages 的子节点」。
 *
 * 判据必须只靠**节点自述**（`new_type` 只有挂载目录才有）——前端不认识
 * `subagent` 这个段名，也不该认识。
 */
describe('agentSpaceOf：从条目向上认它所属的智能体空间', () => {
  beforeEach(() => {
    resetAdrAgentScheme()
    vdfs.listAdr.mockReset()
    vdfs.statAdr.mockReset()
  })

  it('普通智能体：父目录就是挂载目录（一次 stat 即可）', async () => {
    vdfs.statAdr.mockResolvedValueOnce(
      node({ name: 'agent', new_type: { ext: VDFS_EXT_AGENT, title: '智能体' } }),
    )

    await expect(agentSpaceOf('@vfs/agent/s1')).resolves.toBe('@vfs/agent')
    expect(vdfs.statAdr).toHaveBeenCalledTimes(1)
    expect(vdfs.statAdr).toHaveBeenCalledWith(READBACK_REASON.BOOTSTRAP, '@vfs/agent')
  })

  it('子智能体：越过 `subagent` 与父智能体两层，落到挂载目录', async () => {
    // 第一跳：子智能体清单目录（没有 new_type ⇒ 不是空间）
    vdfs.statAdr.mockResolvedValueOnce(node({ name: 'subagent', kind: 'subagent' }))
    // 第二跳：父智能体（ext = agent 但**没有** new_type，仍不是空间）
    vdfs.statAdr.mockResolvedValueOnce(
      node({ name: 'p1', kind: 'agent', ext: VDFS_EXT_AGENT }),
    )
    // 第三跳：挂载目录
    vdfs.statAdr.mockResolvedValueOnce(
      node({ name: 'agent', new_type: { ext: VDFS_EXT_AGENT, title: '智能体' } }),
    )

    await expect(agentSpaceOf('@vfs/agent/p1/subagent/s2')).resolves.toBe('@vfs/agent')
  })

  it('自述读不到 ⇒ null（调用方不得据此否决，见 isAgentMountDir 的约定）', async () => {
    vdfs.statAdr.mockResolvedValueOnce(null)
    await expect(agentSpaceOf('@vfs/agent/s1')).resolves.toBeNull()
  })

  it('一路到根都不是空间 ⇒ null（不无限向上）', async () => {
    vdfs.statAdr.mockResolvedValue(node({ name: 'x' }))
    await expect(agentSpaceOf('@vfs/a/b/c')).resolves.toBeNull()
  })
})
