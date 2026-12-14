/**
 * adr 服务 —— 节点动作（地址即 route + action）单测（node 环境）
 *
 * S10 新增的统一动作口：「测试连接」这类能力由 provider 自持，前端只转发标识。
 * 本单测锁定两件容易静默漂移的事：
 * 1. 地址与后端同一套口径（根锚点打头 = 系统资源，原样透传、零翻译）；
 * 2. 动作标识与载荷**原样**透传——前端不解释语义，也不擅自补字段。
 */

import { describe, expect, it, vi } from 'vitest'

vi.mock('@/services/plugin', () => ({ callPlugin: vi.fn(), connectPlugin: vi.fn() }))
// 日志模块依赖浏览器环境，这里只测透传逻辑，故整体替身
vi.mock('@/utils/logger', () => ({ logger: { error: vi.fn(), warn: vi.fn(), debug: vi.fn(), info: vi.fn() } }))

import { callPlugin } from '@/services/plugin'
import { VDFS_ACT_DELETE, adrJoin } from '@/schemas/adr'
import { setAdrRoot } from '@/schemas/adrRoot'

// 合成根：与根名无关（见 schemas/__tests__/adr.spec.ts 的说明）
setAdrRoot('@vfs')
import {
  arrayBufferToBase64,
  base64ToBytes,
  listAdr,
  readAdr,
  runAction,
  statAdr,
  walkAdr,
} from '../adr'
import { READBACK_REASON } from '../readback'
import { adrChangeInScope } from '../eventBus'
import { logger } from '@/utils/logger'

/** 最近一次插件调用（route 路径 + 载荷 + 动作标记） */
function lastCall(): { route: string; body: Record<string, unknown>; action?: string } {
  const calls = vi.mocked(callPlugin).mock.calls
  const last = calls[calls.length - 1]
  const options = last[3] as { metadata?: { action?: string } } | undefined
  return {
    route: last[0] as string,
    body: (last[1] ?? {}) as Record<string, unknown>,
    action: options?.metadata?.action,
  }
}

describe('runAction（adr + action）', () => {
  it('地址进 route 路径、动作进 metadata、标识与载荷原样透传', async () => {
    vi.mocked(callPlugin).mockResolvedValueOnce({
      action: 'test',
      ok: true,
      message: '校验通过',
    })
    const path = adrJoin(adrJoin('@vfs', 'model'), 'openai-gpt4o')
    const r = await runAction(path, 'test')

    expect(r.ok).toBe(true)
    expect(r.message).toBe('校验通过')
    expect(lastCall().route).toBe('@vfs/model/openai-gpt4o')
    expect(lastCall().action).toBe('test')
    expect(lastCall().body).toEqual({})
  })

  it('无载荷时不发送 payload 字段（后端按 Option 处理）', async () => {
    vi.mocked(callPlugin).mockResolvedValueOnce({ action: 'test', ok: false, message: '失败' })
    await runAction(adrJoin(adrJoin('@vfs', 'mcp'), 'github'), 'test')

    expect(lastCall().route).toBe('@vfs/mcp/github')
    expect(lastCall().body).toEqual({})
  })

  it('有载荷时原样透传（前端不解释其内容）', async () => {
    vi.mocked(callPlugin).mockResolvedValueOnce({ action: 'test', ok: true, message: 'ok' })
    await runAction(adrJoin(adrJoin('@vfs', 'mcp'), 'github'), 'test', { verbose: true })

    expect(lastCall().action).toBe('test')
    expect(lastCall().body).toEqual({ payload: { verbose: true } })
  })

  it('无回执载荷的动作（vdfs.delete）成功回 Data(null) → 归一为 ok:true', async () => {
    // 删除契约没有 Outcome；把空值读成失败会让「删除成功」也弹「执行失败」。
    vi.mocked(callPlugin).mockResolvedValueOnce(null)
    const r = await runAction(adrJoin(adrJoin('@vfs', 'agent'), 's1'), VDFS_ACT_DELETE)

    expect(r).toEqual({ ok: true, message: '' })
  })
})

describe('base64 编解码（文件载荷的两个方向）', () => {
  it('arrayBufferToBase64 与标准 base64 一致（含分块边界）', () => {
    const bytes = new Uint8Array(0x8000 + 5) // 跨过 32KB 分块
    for (let i = 0; i < bytes.length; i++) bytes[i] = i % 251
    expect(arrayBufferToBase64(bytes.buffer)).toBe(Buffer.from(bytes).toString('base64'))
  })

  it('base64ToBytes 与 arrayBufferToBase64 互逆（导出落地的字节必须原样）', () => {
    const bytes = new Uint8Array(0x8000 + 5)
    for (let i = 0; i < bytes.length; i++) bytes[i] = i % 251
    const b64 = arrayBufferToBase64(bytes.buffer)
    expect(Array.from(base64ToBytes(b64))).toEqual(Array.from(bytes))
  })
})

/**
 * 变更订阅的作用域判定 —— VDFS 是唯一频道，「哪一类资源」全靠路径前缀分流。
 * 判错的后果是**静默漏事件**（该刷新的不刷新），故直接测谓词本身。
 */
describe('adrChangeInScope（按展示地址前缀分流）', () => {
  const AGENTS = adrJoin('@vfs', 'agent')

  it('前缀本身与子树内的变更都算命中', () => {
    expect(adrChangeInScope({ prefix: AGENTS }, AGENTS)).toBe(true)
    expect(adrChangeInScope({ prefix: AGENTS }, `${AGENTS}/abc`)).toBe(true)
    expect(adrChangeInScope({ prefix: AGENTS }, `${AGENTS}/abc/message/m1`)).toBe(true)
  })

  it('别人的路径不算命中（前缀必须整段匹配，不是字符串前缀）', () => {
    expect(adrChangeInScope({ prefix: AGENTS }, adrJoin('@vfs', 'model/openai'))).toBe(false)
    expect(adrChangeInScope({ prefix: AGENTS }, '@vfs/agent-templates/x')).toBe(false)
  })

  it('directChildren 只放行直接子项（智能体叶子），挡住更深的区段', () => {
    const scope = { prefix: AGENTS, directChildren: true }
    expect(adrChangeInScope(scope, `${AGENTS}/abc`)).toBe(true)
    expect(adrChangeInScope(scope, `${AGENTS}/abc/message/m1`)).toBe(false)
    // 前缀自身不是「子项」
    expect(adrChangeInScope(scope, AGENTS)).toBe(false)
  })

  it('尾部斜杠不影响判定', () => {
    expect(adrChangeInScope({ prefix: `${AGENTS}/` }, `${AGENTS}/abc`)).toBe(true)
  })
})

/**
 * 读 / 列入口的**失败口径**：吞错返兜底（`services/fallback.ts` 的 `withFallback`）。
 *
 * 这一组是在把三处手写 `try/catch → logger → 兜底` 收进原语之后补的——原语化是
 * 行为保持的重构，但**没有测试就证明不了"保持"**：兜底值（空目录 vs `null`）、
 * 日志级别（error vs debug）都是可陈述的口径，必须逐条钉住。
 */
describe('listAdr / statAdr / readAdr 的失败口径', () => {
  const mocked = vi.mocked(callPlugin)
  const logError = vi.mocked(logger.error)
  const logDebug = vi.mocked(logger.debug)

  it('listAdr 失败 → 形状合法的空目录（页面照常渲染），日志 error', async () => {
    mocked.mockReset()
    logError.mockReset()
    mocked.mockRejectedValueOnce(new Error('ipc down'))
    const r = await listAdr(READBACK_REASON.VDFS_BROWSER, adrJoin('@vfs', 'agent'))
    // 关键：不是 null，而是**同型**的空列表——调用方无需分支。
    // 地址只落在列表自身与条目上：目录节点 `node` 是纯自述，不带 `path`。
    expect(r).toEqual({
      path: adrJoin('@vfs', 'agent'),
      node: expect.objectContaining({ name: adrJoin('@vfs', 'agent') }),
      items: [],
    })
    expect(logError).toHaveBeenCalled()
  })

  it('listAdr 后端返回 falsy → 同样给空目录（不是把 undefined 透出去）', async () => {
    mocked.mockReset()
    mocked.mockResolvedValueOnce(null)
    const r = await listAdr(READBACK_REASON.VDFS_BROWSER, adrJoin('@vfs', 'agent'))
    expect(r.items).toEqual([])
    expect(r.path).toBe(adrJoin('@vfs', 'agent'))
  })

  it('listAdr 成功 → 摊平读回包的 children 面（不掺兜底）', async () => {
    mocked.mockReset()
    // 线上是读回包：三面装在一个信封里，条目在 `children.items`。
    mocked.mockResolvedValueOnce({
      path: '/p',
      node: { path: '/p' },
      children: { items: [{ path: '/p/a' }] },
    })
    const r = await listAdr(READBACK_REASON.VDFS_BROWSER, '/p')
    expect(r.path).toBe('/p')
    expect(r.items).toEqual([{ path: '/p/a' }])
    // 只取子项面：探目录不该顺手要正文
    expect(lastCall().body).toEqual({ parts: ['children'] })
    expect(lastCall().action).toBe('vdfs.read')
  })

  it('statAdr 失败 → null，且降为 **debug**（节点不存在是预期内的失败）', async () => {
    mocked.mockReset()
    logDebug.mockReset()
    logError.mockReset()
    mocked.mockRejectedValueOnce(new Error('not found'))
    await expect(statAdr(READBACK_REASON.VDFS_BROWSER, '/nope')).resolves.toBeNull()
    expect(logDebug).toHaveBeenCalled()
    // 预期内的失败不得记 error——否则日志失去信噪比，盖住真正的故障
    expect(logError).not.toHaveBeenCalled()
  })

  it('readAdr 失败 → null，日志 error（读不到正文不是预期内的事）', async () => {
    mocked.mockReset()
    logError.mockReset()
    mocked.mockRejectedValueOnce(new Error('boom'))
    await expect(readAdr(READBACK_REASON.VDFS_BROWSER, '/p')).resolves.toBeNull()
    expect(logError).toHaveBeenCalled()
  })
})

/**
 * `walkAdr` 的**下钻判据**：`l` 位（可列），不是 `t` 位（树模式自述）。
 *
 * 资源条目的类别目录绝大多数只带 `l`（`t` 是左栏画树的自述）；拿 `t` 当闸门
 * 会让类别原地止步、子层条目永远取不到——命令面板因此只剩命令、资源一条不中
 * （实测踩过）。这一组把判据钉在 `l` 上。
 */
describe('walkAdr（子树遍历按 `l` 位下钻）', () => {
  const mocked = vi.mocked(callPlugin)

  const dirItem = (path: string, access: string) => ({
    path,
    name: path.slice(path.lastIndexOf('/') + 1),
    access,
  })

  it('只带 `l` 的类别目录照样下钻，子层条目进清单', async () => {
    mocked.mockReset()
    mocked.mockImplementation(async (route: unknown) => {
      const addr = route as string
      if (addr === '@vfs') {
        // 类别目录：可列（l）、**不可树**（无 t）——旧闸门在这里止步
        return {
          path: addr,
          node: { name: addr, access: 'l' },
          children: { items: [dirItem('@vfs/agent', 'l')] },
        }
      }
      if (addr === '@vfs/agent') {
        return {
          path: addr,
          node: { name: addr, access: 'l' },
          children: { items: [dirItem('@vfs/agent/s1', 'rw')] },
        }
      }
      return { path: addr, node: { name: addr, access: 'rw' }, children: { items: [] } }
    })

    const resp = await walkAdr(READBACK_REASON.PALETTE_SEARCH, '@vfs', { depth: 2 })
    expect(resp.nodes.map((n) => n.path)).toEqual(['@vfs/agent', '@vfs/agent/s1'])
    expect(resp.truncated).toBe(false)
  })

  it('depth 用尽后仍留着目录 ⇒ truncated 说出「清单不完整」', async () => {
    mocked.mockReset()
    mocked.mockResolvedValue({
      path: '@vfs',
      node: { name: '@vfs', access: 'l' },
      children: { items: [dirItem('@vfs/agent', 'l')] },
    })

    const resp = await walkAdr(READBACK_REASON.PALETTE_SEARCH, '@vfs', { depth: 1 })
    expect(resp.nodes.map((n) => n.path)).toEqual(['@vfs/agent'])
    expect(resp.truncated).toBe(true)
  })
})
