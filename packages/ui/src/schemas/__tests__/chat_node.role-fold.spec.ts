/**
 * 角色折叠的判据钉死（`messageRoleOf` / `principalKind` /
 * `roleOfPrincipal`）——镜像后端 `ChatNode::node_role()` 的 kind 折叠。
 */
import { describe, expect, it } from 'vitest'
import {
  CHAT_ROLE_ASSISTANT,
  CHAT_ROLE_SYSTEM,
  CHAT_ROLE_TOOL,
  CHAT_ROLE_USER,
  messageRoleOf,
  principalKind,
  roleOfPrincipal,
} from '@/schemas/chat_node'

describe('principalKind 只读取当前结构化 kind', () => {
  it('四族原样返回，不根据地址或旧字符串猜测', () => {
    expect(principalKind({ kind: 'tool', principal_adr: '@vfs/legacy/todo_write' })).toBe('tool')
    expect(principalKind({ kind: 'agent', principal_adr: '@vfs/agent/main' })).toBe('agent')
    expect(principalKind({ kind: 'person', principal_adr: '@vfs/person/local' })).toBe('person')
    expect(principalKind({ kind: 'system', principal_adr: '@vfs/system/compactor' })).toBe('system')
  })
})

describe('messageRoleOf：身份只折叠主体', () => {
  it('principal.kind 四族一一对应', () => {
    expect(messageRoleOf({ principal: { kind: 'person', principal_adr: '@vfs/person/local' } })).toBe(CHAT_ROLE_USER)
    expect(messageRoleOf({ principal: { kind: 'agent', principal_adr: '@vfs/agent/main' } })).toBe(
      CHAT_ROLE_ASSISTANT,
    )
    expect(messageRoleOf({ principal: { kind: 'tool', principal_adr: '@vfs/vdfs/write' } })).toBe(CHAT_ROLE_TOOL)
    expect(messageRoleOf({ principal: { kind: 'system', principal_adr: '@vfs/system/compactor' } })).toBe(
      CHAT_ROLE_SYSTEM,
    )
  })

  it('无主体 ⇒ 缺省助手（未标身份的写方按模型产出一族呈现）', () => {
    expect(messageRoleOf({})).toBe(CHAT_ROLE_ASSISTANT)
  })

  it('`role` 不再是身份来源：载荷里混入旧字段也不影响折叠', () => {
    expect(
      messageRoleOf({ principal: { kind: 'tool', principal_adr: '@vfs/vdfs/write' }, role: 'user' } as never),
    ).toBe(CHAT_ROLE_TOOL)
  })
})

describe('roleOfPrincipal 只折叠不替调用侧做主', () => {
  it('无主体 ⇒ undefined（缺省语义归折叠点）', () => {
    expect(roleOfPrincipal(undefined)).toBeUndefined()
    expect(roleOfPrincipal(null)).toBeUndefined()
  })
})
