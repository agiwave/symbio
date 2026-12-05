import { beforeEach, describe, expect, it, vi } from 'vitest'

const { callPlugin } = vi.hoisted(() => ({ callPlugin: vi.fn() }))
vi.mock('@/services/plugin', () => ({ callPlugin }))

import { VDFS_ACTION_SANDBOX_GRANT } from '@/schemas/vdfs'
import { adrRouteOf } from '@/schemas/vdfs'
import { grantSandboxToolForever } from '../sandboxGrant'

// grep-audit-allow S-010: 测试夹具的沙箱档案完整地址（与后端 sandbox_adr("strict") 同串）
const SANDBOX_ADR = 'vap://sandbox/strict'

describe('sandbox.grant 永久授权服务', () => {
  beforeEach(() => {
    callPlugin.mockReset()
  })

  it('在审批卡 sandbox_adr 上发 sandbox.grant 动作，并返回后端档案与清单', async () => {
    const response = {
      sandbox_adr: SANDBOX_ADR,
      grants: { shell: 'high', vdfs_delete: 'medium' },
    }
    callPlugin.mockResolvedValueOnce(response)

    await expect(
      grantSandboxToolForever('s1', SANDBOX_ADR, 'shell', 'high'),
    ).resolves.toEqual(response)

    // adr/action：地址进 route 路径（由 adrRouteOf 给出），动作标识进 metadata，body 原样透传。
    expect(callPlugin).toHaveBeenCalledWith(
      adrRouteOf(SANDBOX_ADR),
      { sandbox_adr: SANDBOX_ADR, tool: 'shell', risk: 'high' },
      undefined,
      {
        agent_adr: 's1',
        origin: 'sandbox-grant',
        metadata: { action: VDFS_ACTION_SANDBOX_GRANT },
      },
    )
    expect(VDFS_ACTION_SANDBOX_GRANT).toBe('sandbox.grant')
  })

  it.each(['', '   '])('空 sandbox_adr（%j）在发请求前失败，不回落 default', async (sandboxAdr) => {
    await expect(grantSandboxToolForever('s1', sandboxAdr, 'shell', 'high')).rejects.toThrow(
      '沙箱档案地址',
    )
    expect(callPlugin).not.toHaveBeenCalled()
  })
})
