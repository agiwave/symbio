/**
 * 连接期间新增作用域前缀 ⇒ 防抖重连声明 —— 锁一个静默失效
 *
 * 作用域是连接属性（DE-064 §2）：后端在注册订阅时固定前缀集合，连接期间新增的
 * 前缀帧被直接过滤。前端若只登记不重连，导航后才建立的订阅（群聊房间、类目页）
 * 就永远收不到帧——「回复不落屏、必须手动刷新」的根因。
 *
 * 判定点：①首连声明当次前缀；②连接已建立时新增前缀触发一次重连，且新连接声明
 * 全部前缀；③连续新增合并为一次重连；④未连接时不排队（下一次建连自然带上）。
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/services/plugin', () => ({ callPlugin: vi.fn(), connectPlugin: vi.fn() }))
vi.mock('@/utils/logger', () => ({
  logger: { error: vi.fn(), warn: vi.fn(), debug: vi.fn(), info: vi.fn() }
}))

import { connectPlugin, type Connection } from '@/services/plugin'
import { setAdrRoot } from '@/schemas/adrRoot'

setAdrRoot('@vfs')
import { _resetEventBusForTest, subscribeAdrChanged } from '../eventBus'

/** 已连接的桩：`isConnected` 为 true 才会走「连接期间新增前缀」分支 */
function stubConnectedConnect(): { close: ReturnType<typeof vi.fn> } {
  const close = vi.fn(async () => {})
  vi.mocked(connectPlugin).mockImplementation(
    async () =>
      ({
        connectionId: 'c-test',
        isConnected: true,
        close
      }) as unknown as Connection
  )
  return { close }
}

async function settle(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 0))
}

/** 等过防抖窗口（实现取 150ms）并完成重连握手 */
async function settleReconnect(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 250))
  await settle()
}

/** 第 n 次 connectPlugin 调用的 scopes 载荷 */
function scopesOfCall(n: number): string[] {
  const call = vi.mocked(connectPlugin).mock.calls[n]
  return (call?.[1] as { scopes: string[] }).scopes
}

beforeEach(() => {
  _resetEventBusForTest()
  vi.mocked(connectPlugin).mockReset()
  stubConnectedConnect()
})

describe('连接期间新增作用域前缀的防抖重连', () => {
  it('首连声明当次前缀，不触发额外重连', async () => {
    const off = subscribeAdrChanged({ prefix: '@vfs/agent' }, () => {})
    await settle()

    expect(connectPlugin).toHaveBeenCalledTimes(1)
    expect(scopesOfCall(0)).toEqual(['@vfs/agent'])

    off()
  })

  it('连接已建立时新增前缀 ⇒ 重连一次，新连接声明全部前缀', async () => {
    const offA = subscribeAdrChanged({ prefix: '@vfs/agent' }, () => {})
    await settle()
    expect(connectPlugin).toHaveBeenCalledTimes(1)

    const offB = subscribeAdrChanged({ prefix: '@vfs/chat/room-1' }, () => {})
    await settleReconnect()

    expect(connectPlugin).toHaveBeenCalledTimes(2)
    expect(scopesOfCall(1)).toEqual(['@vfs/agent', '@vfs/chat/room-1'])

    offA()
    offB()
  })

  it('连续新增多个前缀合并为一次重连', async () => {
    const offA = subscribeAdrChanged({ prefix: '@vfs/agent' }, () => {})
    await settle()

    const offB = subscribeAdrChanged({ prefix: '@vfs/chat/room-1' }, () => {})
    const offC = subscribeAdrChanged({ prefix: '@vfs/skill' }, () => {})
    await settleReconnect()

    expect(connectPlugin).toHaveBeenCalledTimes(2)
    expect(scopesOfCall(1)).toEqual(['@vfs/agent', '@vfs/chat/room-1', '@vfs/skill'])

    offA()
    offB()
    offC()
  })

  it('未连接时新增前缀不排队重连（下一次建连自然带上）', async () => {
    // 未连接的桩：首连后 `isConnected` 仍为 false，自动重连路径会带上全部前缀
    vi.mocked(connectPlugin).mockImplementation(
      async () =>
        ({
          connectionId: 'c-test',
          isConnected: false,
          close: vi.fn(async () => {})
        }) as unknown as Connection
    )
    const offA = subscribeAdrChanged({ prefix: '@vfs/agent' }, () => {})
    await settle()
    const offB = subscribeAdrChanged({ prefix: '@vfs/chat/room-1' }, () => {})
    await settleReconnect()

    expect(connectPlugin).toHaveBeenCalledTimes(1)

    offA()
    offB()
  })
})