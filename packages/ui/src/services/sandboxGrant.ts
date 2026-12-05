/**
 * `sandbox/grant` —— 审批卡「永久放行」的唯一写入口。
 *
 * 永久授权按**沙箱档案**隔离存储；档案地址只来自当前审批卡的
 * `prompt.policy.sandbox_adr`。本服务不接受空地址，也不回落到 `default`：
 * 服务端缺失 / 畸形绑定时必须失败，让用户刷新审批卡或重新发起调用。
 *
 * 它不写会话 metadata，也不是 VDFS CRUD。放在 `services/` 而不是 `stores/`：
 * 调用方拿到的响应只用于确认写入结果，会话视图不据此渲染。
 */

import { VDFS_ACTION_SANDBOX_GRANT } from '@/schemas/vdfs'
import type { AgentRiskLevel } from '@/schemas/agent_meta'
import { callAction } from './vdfs'

/** 授权清单（后端 `ApprovalGrants` 的线上形态：工具名 → 允许的最高风险档）。 */
export type ApprovalGrantMap = Record<string, AgentRiskLevel>

/** 对齐后端 `symbio-plugin-sandbox/src/plugin.rs::GrantRequest`。 */
export interface SandboxGrantRequest {
  /** 当前审批卡 `prompt.policy.sandbox_adr` 的原值；必填，不能由前端选择。 */
  sandbox_adr: string
  /** 能力名（canonical name）——审批卡的 `tool_name` 原样回传。 */
  tool: string
  /** 这次调用的风险档；上限抬到它，同档及以下从此不问。 */
  risk: AgentRiskLevel
}

/** 对齐后端 `sandbox/grant` 的响应。 */
export interface SandboxGrantResponse {
  sandbox_adr: string
  grants: ApprovalGrantMap
}

/**
 * 把某个档案里该工具的授权上限抬到 `risk`（**只抬不降**，由后端保证）。
 *
 * `agentAdr` 随控制请求信封原样发送；写入归属由审批卡中的 `sandboxAdr` 决定。
 * 返回后端写后的档案地址与整张清单，不把请求回显冒充结果。
 */
export async function grantSandboxToolForever(
  agentAdr: string,
  sandboxAdr: string,
  tool: string,
  risk: AgentRiskLevel,
): Promise<SandboxGrantResponse> {
  if (typeof sandboxAdr !== 'string' || !sandboxAdr.trim()) {
    throw new Error('审批卡缺少有效的沙箱档案地址，请刷新审批卡或重新发起工具调用后再试')
  }
  const body: SandboxGrantRequest = { sandbox_adr: sandboxAdr, tool, risk }
  // adr/action：沙箱档案地址就是路由，动作标识交给 owner 分派。
  return callAction<SandboxGrantResponse>(
    sandboxAdr,
    VDFS_ACTION_SANDBOX_GRANT,
    body,
    { agent_adr: agentAdr, origin: 'sandbox-grant' },
  )
}
