import { afterEach, describe, expect, it, vi } from 'vitest'
import { formatLocation } from '../systemLocation'

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('运行环境模型', () => {
  it('local 只给路径本身，不再叠加「当前 Server」前缀（入口已有文案）', () => {
    vi.stubGlobal('window', {})
    expect(formatLocation({ kind: 'local', localPath: '/server/home/me' }))
      .toBe('/server/home/me')
    expect(formatLocation({ kind: 'local', localPath: '' })).toBe('默认位置')
  })
})
