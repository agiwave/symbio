/**
 * agent 服务 —— 智能体清单映射 + 全部写入落点单测（node 环境）
 *
 * `listAgents()` 走 `vdfs.read`：读 `<根>/agent` 的目录内容。
 * 本单测锁定「AdrNode → AgentListItem」的映射口径：
 * 智能体侧栏的标题 / 工作目录 / 运行中状态全部依赖它，一旦后端字段名或前端取值
 * 方式漂移，表现为**静默退化**（侧栏拿不到 workdir、停止按钮失效），很难肉眼发现。
 *
 * 另锁定**全部四个写入落点**——它们曾经各有专用路由（`agent/clear` /
 * `agent/update` / `chat/update_message` / `chat/delete_message`），
 * 2026-09-18 起全部并入 VDFS（`agent/update` 于 2026-09-23 最后一条退役，
 * 智能体与消息的 CRUD 至此全在 VDFS 上）：
 *
 * | 操作 | 落点 |
 * |---|---|
 * | 删除智能体 | `vdfs.delete(<根>/agent/<id>)` |
 * | 改 metadata / 标题 | `vdfs.write(<根>/agent/<id>)` |
 * | 改写某条消息 | `vdfs.write(…/message/<mid>)` |
 * | 删该条及其后 | `action(…/message/<mid>, "agent.truncate")` |
 *
 * 「清空历史」（`chat/clear_messages` → `action(…/message, "agent.clear")`）
 * 不在表内：它与「删除智能体」重叠，已整体下线。
 *
 * 若哪天有人把路由改回去，这里会红。断言**地址**而不只是"调用了某个函数"：
 * 地址拼错（比如少了智能体 id）在真实环境里表现为删错智能体，是灾难级的。
 */

import { describe, expect, it, vi } from 'vitest'

/**
 * 协议夹具：挂载目录 + 转写段（与后端 provider 的现实取值一致）。
 *
 * `vi.hoisted` 是必须的：`vi.mock` 的工厂会被提升到 import 之前执行，
 * 直接引用模块顶层的 `const` 会撞 TDZ。
 */
const { SCHEME } = vi.hoisted(() => ({
  SCHEME: { mountDir: '@vfs/agent', messagesSeg: 'message', inboxSeg: 'inbox' },
}))

// 服务层依赖 HTTP  transport 与本地存储，这里只测映射逻辑，故整体替身
vi.mock('@/services/plugin', () => ({ callPlugin: vi.fn() }))
vi.mock('@/services/adr', () => ({
  listAdr: vi.fn(),
  deleteAdr: vi.fn(),
  writeAdr: vi.fn(),
  runAction: vi.fn(),
}))
// 地址方案是**运行期数据**（列目录认出来）；单测不去列目录，直接注入协议夹具。
// 夹具本身是断言的一部分：它把「删除/写入落在哪个地址」钉成字面量。
// `ensureAgentScheme(mountDir?)` 省略参数 = 默认挂载目录那份（与
// `ensureAgentMountDir()` 同源），传参 = 那个空间那份——两种都返回夹具。
vi.mock('@/services/adrScheme', () => ({
  ensureAgentMountDir: vi.fn(async () => SCHEME.mountDir),
  ensureAgentScheme: vi.fn(async () => SCHEME),
  adrAgentScheme: vi.fn(() => SCHEME),
}))

import { callPlugin } from '@/services/plugin'
import { deleteAdr, listAdr, runAction, writeAdr } from '@/services/adr'
// 回读理由是**词表**（独立模块，未被替身），断言按它取值——替身里不抄第二份
import { READBACK_REASON } from '../readback'
import {
  ADR_ACTION_TRUNCATE,
  isWorkingStatus,
  adrJoin,
  type AdrItem,
} from '@/schemas/adr'
import { setAdrRoot } from '@/schemas/adrRoot'

// 合成根：与根名无关（见 schemas/__tests__/adr.spec.ts 的说明）
setAdrRoot('@vfs')
import {
  deleteMessage,
  deleteAgent,
  listAgents,
  messagePostOf,
  postToAgent,
  updateMessage,
  updateAgent,
  type AgentMessage,
} from '../agent'

/** 构造一个智能体**条目**（`path` + 节点自述；attributes 为 flatten 的场景字段） */
function agentItem(over: Partial<AdrItem> = {}): AdrItem {
  return {
    path: adrJoin('@vfs/agent', 'abc'),
    name: 'abc',
    title: '智能体标题',
    kind: 'agent',
    status: 'active',
    access: 'rw',
    ext: 'agent',
    updated_at: 1_700_000_000,
    ...over,
  }
}

function mockList(items: AdrItem[]) {
  vi.mocked(listAdr).mockResolvedValueOnce({
    path: adrJoin('@vfs', 'agent'),
    node: agentItem({ name: 'agent', title: '智能体' }),
    items,
  })
}

describe('listAgents（<根>/agent → AgentListItem）', () => {
  it('请求智能体挂载点根，并映射全部字段', async () => {
    mockList([
      agentItem({
        message_count: 12,
        metadata: { workdir: '/tmp/demo', title: 'T' },
        meta_tags: ['demo', '12 条'],
      }),
    ])

    const out = await listAgents()

    expect(vi.mocked(listAdr)).toHaveBeenCalledWith(
      READBACK_REASON.LIST_REFRESH,
      adrJoin('@vfs', 'agent')
    )
    expect(out).toHaveLength(1)
    expect(out[0]).toMatchObject({
      agent_adr: adrJoin('@vfs/agent', 'abc'),
      name: '智能体标题',
      message_count: 12,
      updated_at: 1_700_000_000,
      status: 'active',
      metadata: { workdir: '/tmp/demo', title: 'T' },
    })
  })

  it('节点 status 原样透传（不压缩成布尔）；缺省字段回落空态', async () => {
    mockList([agentItem({ status: 'working', updated_at: undefined })])

    const [first] = await listAgents()

    // 运行态就是节点 status 的一个取值，边界上不折算成 is_working
    expect(first.status).toBe('working')
    expect(isWorkingStatus(first.status)).toBe(true)
    expect(first.updated_at).toBe(0)
    expect(first.message_count).toBe(0)
    expect(first.metadata).toEqual({})
  })

  it('空清单返回空数组（不抛错、不造占位项）', async () => {
    mockList([])
    await expect(listAgents()).resolves.toEqual([])
  })

  // 上下文水位是**后端在交付出口排好的读数**（`stats_reading.rs::context_reading_of`），
  // 形状就是宿主方言的一格 `ReadingSection`（行 + 可选 `bar` 几何）——前端不认业务键，
  // 只按结构收口（`readingSectionOf`）。
  // 这条钉的是「键名一漂就静默没有水位条」：侧栏看不到水位不会被当成 bug 报上来。
  it('context_watermark 收成方言的一格读数；畸形载荷收成缺省（不抛错）', async () => {
    const reading = {
      rows: [{ label: '已用', value: '45k / 128k' }],
      bar: { level: 0.35, marks: [0.7], tone: 'normal' },
    }
    mockList([
      agentItem({ context_watermark: reading }),
      agentItem({ name: 'no-wm' }),
      agentItem({ name: 'broken', context_watermark: { rows: '不是数组', bar: { level: 0.5 } } }),
      agentItem({ name: 'also-broken', context_watermark: '一个字符串' }),
    ])

    const out = await listAgents()

    expect(out[0].context_watermark).toEqual(reading)
    // 行才是这一格的必填项：`rows` 不成形就整条作废，**不留**一个「有条没字」的半截读数
    expect(out[1].context_watermark).toBeUndefined()
    expect(out[2].context_watermark).toBeUndefined()
    expect(out[3].context_watermark).toBeUndefined()
  })

  // 有界列表是**可选能力**：不传参时请求形状必须与从前逐字节一致。
  // 曾经 `listAgents()` 默认就带 `{ limit: 100 }`，既有断言（上面那条
  // toHaveBeenCalledWith(path)）因此失败——这条把这个契约钉死。
  it('只有显式传 limit 才带窗口参数；不传时请求形状不变', async () => {
    mockList([])
    await listAgents()
    expect(vi.mocked(listAdr)).toHaveBeenCalledWith(
      READBACK_REASON.LIST_REFRESH,
      adrJoin('@vfs', 'agent')
    )

    mockList([])
    await listAgents(50)
    expect(vi.mocked(listAdr)).toHaveBeenCalledWith(
      READBACK_REASON.LIST_REFRESH,
      adrJoin('@vfs', 'agent'),
      { limit: 50 }
    )
  })

  it('挂载根下与资源并列的配置文件不进清单（按 ext 判据，不按名字特判）', async () => {
    mockList([
      agentItem({ name: 'abc' }),
      // 本插件的配置文件：真实文件名 `PLUGIN.yml`，ext = form（见 ../../../../../docs/003-design/009-资源树规范.md §7）
      agentItem({ name: 'PLUGIN.yml', title: '智能体', ext: 'form' }),
    ])

    const out = await listAgents()

    expect(out).toHaveLength(1)
    expect(out[0].agent_adr).toBe('@vfs/agent/abc')
  })
})

describe('deleteAgent（智能体级删除 → vdfs/delete）', () => {
  it('删除智能体直接用完整地址，而不是旧 agent/clear 路由', async () => {
    // 删除**无回执载荷**（删哪儿是调用方自己说的），故只解一个 void
    vi.mocked(deleteAdr).mockResolvedValueOnce(undefined)

    await deleteAgent(`${SCHEME.mountDir}/abc`)

    // 地址必须带智能体 id：少了 id 就是删整个智能体挂载根（灾难级）
    expect(vi.mocked(deleteAdr)).toHaveBeenCalledWith('@vfs/agent/abc')
  })

  it('删除失败向上抛（调用方据此回滚本地清单）', async () => {
    vi.mocked(deleteAdr).mockRejectedValueOnce(new Error('NotFound'))
    await expect(deleteAgent('@vfs/agent/gone')).rejects.toThrow('NotFound')
  })
})

describe('updateAgent（智能体 metadata → vdfs/write）', () => {
  it('metadata 写入走智能体完整地址，载荷是 { metadata }', async () => {
    vi.mocked(writeAdr).mockResolvedValueOnce({
      created: false,
    })

    await updateAgent('@vfs/agent/abc', { workdir: '/w' })

    // 用 lastCall：mock 的 calls 跨用例累积，取 [0] 会读到上一条用例的调用
    const [addr, body] = vi.mocked(writeAdr).mock.lastCall!
    expect(addr).toBe('@vfs/agent/abc')
    // 载荷形状必须与后端 provider 的 `write` 约定一致（它只认 metadata / title）
    expect(JSON.parse(body as string)).toEqual({ metadata: { workdir: '/w' } })
  })

  it('title 与 metadata 同时给出时同帧写入（后端浅合并，两者互不覆盖）', async () => {
    vi.mocked(writeAdr).mockResolvedValueOnce({
      created: false,
    })

    await updateAgent('@vfs/agent/abc', { workdir: '/w' }, '新标题')

    const body = JSON.parse(vi.mocked(writeAdr).mock.lastCall![1] as string)
    expect(body).toEqual({ metadata: { workdir: '/w' }, title: '新标题' })
  })

  it('不给 title 时**不带**该键（否则后端会把标题清成空）', async () => {
    vi.mocked(writeAdr).mockResolvedValueOnce({
      created: false,
    })

    await updateAgent('@vfs/agent/abc', { workdir: '/w' })

    const body = JSON.parse(vi.mocked(writeAdr).mock.lastCall![1] as string)
    expect(body).not.toHaveProperty('title')
  })
})

describe('updateMessage（改写某条消息 → 智能体根动作）', () => {
  it('动作落在智能体地址，载荷携带 message_id 与原消息补丁', async () => {
    vi.mocked(runAction).mockResolvedValueOnce({
      ok: true,
      message: 'ok',
    })

    const patch: AgentMessage = { id: 'm1', content: '改过的' }
    await updateMessage('@vfs/agent/abc', patch)

    expect(vi.mocked(runAction)).toHaveBeenCalledWith(
      '@vfs/agent/abc',
      'agent.update_message',
      { message_id: 'm1', patch },
    )
  })
})

describe('deleteMessage（删该条及其后 → action("truncate")）', () => {
  it('动作落在智能体地址，载荷携带 message_id（不是 delete）', async () => {
    vi.mocked(runAction).mockResolvedValueOnce({
      ok: true,
      message: '已截断 2 条',
      data: ['m2', 'm3'],
    })

    await deleteMessage('@vfs/agent/abc', 'm2')

    expect(vi.mocked(runAction)).toHaveBeenCalledWith(
      '@vfs/agent/abc',
      ADR_ACTION_TRUNCATE,
      { message_id: 'm2' },
    )
  })

  it('回执原样透传：store 靠它做幂等对齐', async () => {
    vi.mocked(runAction).mockResolvedValueOnce({
      ok: true,
      message: '已截断 2 条',
      data: ['m2', 'm3'],
    })

    await expect(deleteMessage('@vfs/agent/abc', 'm2')).resolves.toEqual({
      deleted_ids: ['m2', 'm3'],
    })
  })

  it('data 里的非字符串被滤掉（不把脏数据当消息 id 用）', async () => {
    vi.mocked(runAction).mockResolvedValueOnce({
      ok: true,
      message: 'ok',
      data: [1, null, 'm3', { id: 'm4' }],
    })

    await expect(deleteMessage('@vfs/agent/abc', 'm1')).resolves.toEqual({ deleted_ids: ['m3'] })
  })

  it('data 缺失 ⇒ 空列表（目标不存在 = 什么都没删）', async () => {
    vi.mocked(runAction).mockResolvedValueOnce({
      ok: true,
      message: '目标消息不存在，未做任何修改',
    })

    await expect(deleteMessage('@vfs/agent/abc', 'gone')).resolves.toEqual({ deleted_ids: [] })
  })
})


describe('messagePostOf（本地节点 → 契约请求体）', () => {
  it('只取正文与对账 id：身份与时间戳不上线', () => {
    expect(messagePostOf({ id: 'm1', content: '你好' })).toEqual({ text: '你好', id: 'm1' })
  })

  it('data URL 图片拆成上传字节，文字与图同一条消息', () => {
    expect(
      messagePostOf({
        id: 'm2',
        content: [
          { type: 'text', text: '看图' },
          { type: 'image_url', image_url: { url: 'data:image/png;base64,iVBORw0KGgo=' } },
        ],
      }),
    ).toEqual({
      text: '看图',
      id: 'm2',
      images: [{ mime: 'image/png', b64: 'iVBORw0KGgo=' }],
    })
  })

  it('远程图片地址显式失败，不静默丢图', () => {
    expect(() =>
      messagePostOf({
        id: 'm3',
        content: [{ type: 'image_url', image_url: { url: 'https://example.com/a.png' } }],
      }),
    ).toThrow('远程图片地址无法投递')
  })
})

describe('postToAgent（智能体地址上的 message.post）', () => {
  it('动作落在完整智能体地址，载荷是契约的平字段', async () => {
    vi.mocked(callPlugin).mockResolvedValueOnce({ id: 'm1' })
    const receipt = await postToAgent('@vfs/agent/abc', { text: '你好', id: 'm1' }, {
      workdir: '/work',
      agent_adr: '@vfs/agent/abc',
    })

    const [path, payload, , options] = vi.mocked(callPlugin).mock.lastCall!
    expect(path).toBe('@vfs/agent/abc')
    expect(payload).toEqual({ text: '你好', id: 'm1' })
    // workdir 走调用上下文：后端把它作为 start_turn 回退链的第一档
    expect(options).toMatchObject({ workdir: '/work', metadata: { action: 'message.post' } })
    // 回执是契约的 `{id, seq?}`：智能体没有顺序锚，`seq` 恒缺
    expect(receipt).toEqual({ id: 'm1' })
  })
})
