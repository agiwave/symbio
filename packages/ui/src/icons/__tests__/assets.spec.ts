// @vitest-environment happy-dom
/**
 * `vap` 取图 —— 缓存 / 在途去重 / 失败结论
 *
 * 锁的是「一张图标在整个智能体里最多读一次」这条性质：侧栏 + 卡片 + 详情会同时
 * 问同一个地址，若每次重渲染都发一次 `vdfs.read`，一次滚动就是几十次请求。
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/services/adr', () => ({ readAdr: vi.fn() }))

import { readAdr } from '@/services/adr'
import { READBACK_REASON } from '@/services/readback'
import { ICON_VAP_PREFIX, clearIconCache, resolveIcon } from '../index'

/** 夹具同样经常量拼方案根——不写第二份根名（判据 S-010）。 */
const ADDR = `${ICON_VAP_PREFIX}model/icon.svg`
const SVG = '<circle cx="12" cy="12" r="10"/>'

const content = (text: string, binary = false) => ({ text, binary, size: text.length })

describe('resolveIcon：形态统一入口', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    clearIconCache()
  })

  it('svg / builtin 不发请求', async () => {
    await expect(resolveIcon('<path d="M1 1L2 2"/>')).resolves.toBe('<path d="M1 1L2 2"/>')
    await expect(resolveIcon('folder')).resolves.toBeTruthy()
    expect(readAdr).not.toHaveBeenCalled()
  })

  it('vap 地址读一次文件，内容按白名单重建', async () => {
    vi.mocked(readAdr).mockResolvedValue(content(SVG))

    await expect(resolveIcon(ADDR)).resolves.toBe(SVG)
    expect(readAdr).toHaveBeenCalledWith(READBACK_REASON.ICON_ASSET, ADDR)
  })

  it('同一地址命中缓存：多次解析只读一次', async () => {
    vi.mocked(readAdr).mockResolvedValue(content(SVG))

    await resolveIcon(ADDR)
    await resolveIcon(ADDR)
    await resolveIcon(ADDR)
    expect(readAdr).toHaveBeenCalledTimes(1)
  })

  it('并发解析同一地址只发一次请求（在途去重）', async () => {
    vi.mocked(readAdr).mockResolvedValue(content(SVG))

    const all = await Promise.all([resolveIcon(ADDR), resolveIcon(ADDR), resolveIcon(ADDR)])
    expect(all).toEqual([SVG, SVG, SVG])
    expect(readAdr).toHaveBeenCalledTimes(1)
  })

  it('文件内容非法 / 二进制 / 读不到 ⇒ 不画图标，且结论被缓存（不反复重试）', async () => {
    vi.mocked(readAdr).mockResolvedValue(content('<script>alert(1)</script>'))
    await expect(resolveIcon(ADDR)).resolves.toBeUndefined()

    vi.mocked(readAdr).mockResolvedValue(null)
    await expect(resolveIcon(`${ICON_VAP_PREFIX}other/icon.svg`)).resolves.toBeUndefined()
    await resolveIcon(`${ICON_VAP_PREFIX}other/icon.svg`)
    expect(readAdr).toHaveBeenCalledTimes(2)

    vi.mocked(readAdr).mockResolvedValue(content(SVG, true))
    await expect(resolveIcon(`${ICON_VAP_PREFIX}bin/icon.svg`)).resolves.toBeUndefined()
  })

  it('非法图标串不发请求；emoji 不需要取图（渲染件当文本画），同样不发请求', async () => {
    await expect(resolveIcon('agent')).resolves.toBeUndefined()
    // emoji 没有「图元片段」可返回——它是文本，由渲染件另一条分支画
    await expect(resolveIcon('💭')).resolves.toBeUndefined()
    expect(readAdr).not.toHaveBeenCalled()
  })

  it('clearIconCache 之后重新读（用户刚补上图标文件的情形）', async () => {
    vi.mocked(readAdr).mockResolvedValue(null)
    await resolveIcon(ADDR)

    clearIconCache()
    vi.mocked(readAdr).mockResolvedValue(content(SVG))
    await expect(resolveIcon(ADDR)).resolves.toBe(SVG)
    expect(readAdr).toHaveBeenCalledTimes(2)
  })
})
