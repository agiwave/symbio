import { beforeEach, describe, expect, it, vi } from 'vitest'

const { callPlugin } = vi.hoisted(() => ({ callPlugin: vi.fn() }))
vi.mock('@/services/plugin', () => ({ callPlugin }))

import { ROUTE_SANDBOX_GRANT } from '@/constants/routes.gen'
import { grantSandboxToolForever } from '../sandboxGrant'

describe('sandbox/grant 永久授权服务', () => {
  beforeEach(() => {
    callPlugin.mockReset()
  })

  it('使用审批卡 sandbox_adr 调用生成的 sandbox/grant 路由，并返回后端档案与清单', async () => {
    const response = {
      sandbox_adr: '@vfs/sandbox/strict',
      grants: { shell: 'high', vdfs_delete: 'medium' },
    }
    callPlugin.mockResolvedValueOnce(response)

    await expect(grantSandboxToolForever('s1', '@vfs/sandbox/strict', 'shell', 'high')).resolves.toEqual(response)

    expect(callPlugin).toHaveBeenCalledWith(
      ROUTE_SANDBOX_GRANT,
      { sandbox_adr: '@vfs/sandbox/strict', tool: 'shell', risk: 'high' },
      30_000,
      { agent_adr: 's1', origin: 'sandbox-grant' },
    )
    expect(ROUTE_SANDBOX_GRANT).toBe('sandbox/grant')
  })

  it.each(['', '   '])('空 sandbox_adr（%j）在发请求前失败，不回落 default', async (sandboxAdr) => {
    await expect(grantSandboxToolForever('s1', sandboxAdr, 'shell', 'high')).rejects.toThrow(
      '沙箱档案地址',
    )
    expect(callPlugin).not.toHaveBeenCalled()
  })
})
