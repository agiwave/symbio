/**
 * 智能体实时状态派生规则 —— 纯函数单测（node 环境）
 *
 * 「智能体节点 / 清单快照 → 本地实时状态」这条映射最容易出错、又最难肉眼验证：
 * 判错的表现是侧栏计数归零、发送按钮闪回、状态灯不亮/不灭这类**静默退化**。
 * 抽成纯函数后逐条断言。
 */

import { describe, expect, it } from 'vitest'
import {
  listItemPatchOf,
  liveStatusPatchOf,
  mergeListWithLive,
  modeRiskBackfillOf,
  needsTypingRow,
  titleOf,
  workdirOf,
  type AgentLiveStatus,
} from '../agentLive'
import type { AgentListItem } from '@/services/agent'

function item(p: Partial<AgentListItem> & { agent_adr: string }): AgentListItem {
  return { message_count: 0, updated_at: 0, metadata: {}, ...p }
}

describe('listItemPatchOf：智能体节点 → 清单条目就地补丁', () => {
  it('状态 / 时间 / 计数 / 标题都随节点收敛', () => {
    const out = listItemPatchOf(
      { title: '新标题', updated_at: 999, message_count: 12 },
      item({ agent_adr: '@vfs/agent/s1', message_count: 3, updated_at: 100, metadata: { workdir: '/w' } }),
      'working',
    )
    expect(out).toMatchObject({
      status: 'working',
      updated_at: 999,
      message_count: 12,
      metadata: { workdir: '/w', title: '新标题' },
    })
  })

  it('节点未带 message_count → 保留原值（不能归零）', () => {
    const out = listItemPatchOf({ title: '' }, item({ agent_adr: '@vfs/agent/s1', message_count: 7 }), 'active')
    expect(out.message_count).toBe(7)
  })

  it('节点未带 updated_at → 保留原值', () => {
    const out = listItemPatchOf({ title: '' }, item({ agent_adr: '@vfs/agent/s1', updated_at: 42 }), 'active')
    expect(out.updated_at).toBe(42)
  })

  it('节点未带非空 title → 保留原 metadata（不清空已有标题）', () => {
    const out = listItemPatchOf({ title: '' }, item({ agent_adr: '@vfs/agent/s1', metadata: { title: '旧' } }), 'active')
    expect(out.metadata).toEqual({ title: '旧' })
  })

  // 水位与标题/计数同路（都来自 `agent_node`），但**保留旧值**的理由不一样：
  // 一次运行态帧只带变化了的属性，把「这帧没带水位」读成「本智能体没有水位」，
  // 输入区那条水位条会在一次标题更新后凭空消失。
  it('context_watermark 随节点收敛；这帧没带 → 保留上一次读数', () => {
    const prev = item({
      agent_adr: '@vfs/agent/s1',
      context_watermark: { rows: [{ label: '已用', value: '45k / 128k' }], bar: { level: 0.35 } },
    })
    const next = {
      rows: [
        {
          label: '上下文裁剪',
          value: '保留 1 段 · 裁剪 2 段',
          hint: '本轮段预算 1k；已裁剪：长期记忆（800）、术语表（200）',
        },
      ],
    }

    expect(listItemPatchOf({ title: '', context_watermark: next }, prev, 'active').context_watermark)
      .toEqual(next)

    expect(listItemPatchOf({ title: '改名了' }, prev, 'active').context_watermark).toEqual(
      prev.context_watermark,
    )
    // 畸形载荷（`rows` 不是数组）同样落回旧值，而不是把一个对象当水位存进去
    expect(
      listItemPatchOf({ context_watermark: { rows: '坏' } }, prev, 'active').context_watermark,
    ).toEqual(prev.context_watermark)
  })
})

describe('liveStatusPatchOf：运行态镜像', () => {
  it('状态与结局直通（无论是否发生迁移）', () => {
    expect(liveStatusPatchOf({ status: 'active', outcome: 'completed' }, false, false)).toEqual({
      status: 'active',
      outcome: 'completed',
    })
  })

  it('失败后恢复成功会清掉「错误」活动文字，即使没有经过 working', () => {
    const patch = liveStatusPatchOf(
      { status: 'active', outcome: 'completed' },
      false,
      false,
      { outcome: 'failed' },
    )
    expect(patch.activity).toBeUndefined()
    expect(patch.outcome).toBe('completed')
  })

  it('activity 只在迁移时改写（否则一次标题更新会顶掉「正在思考…」造成闪动）', () => {
    const noChange = liveStatusPatchOf({ status: 'active' }, false, false)
    expect('activity' in noChange).toBe(false)
  })

  it('进入运行中：活动文字 + 清掉上一轮的审批角标', () => {
    const patch = liveStatusPatchOf({ status: 'working' }, false, true)
    expect(patch.activity).toBe('处理中…')
    expect(patch.is_waiting_approval).toBe(false)
  })

  it('退出运行中：按结局选活动文字（中止 / 失败 / 正常各不相同）', () => {
    expect(liveStatusPatchOf({ status: 'active', outcome: 'aborted' }, true, false).activity).toBe(
      '已中止',
    )
    expect(liveStatusPatchOf({ status: 'failed', outcome: 'failed' }, true, false).activity).toBe(
      '错误',
    )
    expect(
      liveStatusPatchOf({ status: 'active', outcome: 'completed' }, true, false).activity,
    ).toBeUndefined()
  })
})

describe('modeRiskBackfillOf：只回填合法取值', () => {
  it('合法值回填；非法 / 缺失不写（不把脏数据搬进 UI 状态）', () => {
    const { modes, risks } = modeRiskBackfillOf([
      item({ agent_adr: '@vfs/agent/a', metadata: { mode: 'auto', risk_level: 'high' } }),
      item({ agent_adr: '@vfs/agent/b', metadata: { mode: 'interactive', risk_level: 'low' } }),
      item({ agent_adr: '@vfs/agent/c', metadata: { mode: 'bogus', risk_level: 'extreme' } }),
      item({ agent_adr: '@vfs/agent/d' }),
      item({ agent_adr: '@vfs/agent/e', metadata: null as unknown as Record<string, unknown> }),
    ])
    expect(modes).toEqual({ '@vfs/agent/a': 'auto', '@vfs/agent/b': 'interactive' })
    expect(risks).toEqual({ '@vfs/agent/a': 'high', '@vfs/agent/b': 'low' })
  })
})

describe('mergeListWithLive：服务端快照权威，仅保护请求期间的新迁移', () => {
  const live = (status?: string): AgentLiveStatus => ({ is_waiting_approval: false, last_event_at: 0, status })

  it.each([
    { status: 'active', outcome: 'completed' },
    { status: 'failed', outcome: 'failed' },
    { status: 'active', outcome: 'aborted' },
  ] as const)('服务端终态 $status/$outcome 不被陈旧 working 镜像覆盖', (runtime) => {
    const out = mergeListWithLive([item({ agent_adr: '@vfs/agent/a', ...runtime })], { '@vfs/agent/a': live('working') })
    expect(out[0].status).toBe(runtime.status)
  })

  it('服务端 working 回填到本地未知 / 非运行中', () => {
    expect(mergeListWithLive([item({ agent_adr: '@vfs/agent/a', status: 'working' })], {})[0].status).toBe('working')
    expect(mergeListWithLive([item({ agent_adr: '@vfs/agent/a', status: 'working' })], { '@vfs/agent/a': live('active') })[0].status).toBe('working')
  })

  it('请求期间发生过状态迁移才保留本地值（保护新的发送 / 恢复）', () => {
    const items = [item({ agent_adr: '@vfs/agent/a', status: 'active' })]
    expect(mergeListWithLive(items, { '@vfs/agent/a': live('working') }, new Set(['@vfs/agent/a']))[0].status).toBe('working')
    expect(mergeListWithLive(items, { '@vfs/agent/a': live('working') })[0].status).toBe('active')
  })

  it('本地没有该智能体 → 原样保留服务端条目', () => {
    const src = item({ agent_adr: '@vfs/agent/a', status: 'active' })
    expect(mergeListWithLive([src], {})[0]).toEqual(src)
  })
})

describe('titleOf / workdirOf：清单项取值', () => {
  it('标题：metadata.title 优先，回退节点名；都没有给空串（调用方据此跳过）', () => {
    expect(titleOf(item({ agent_adr: '@vfs/agent/a', name: '节点名', metadata: { title: '元数据标题' } }))).toBe(
      '元数据标题',
    )
    expect(titleOf(item({ agent_adr: '@vfs/agent/a', name: '节点名' }))).toBe('节点名')
    expect(titleOf(item({ agent_adr: '@vfs/agent/a' }))).toBe('')
    expect(titleOf(item({ agent_adr: '@vfs/agent/a', metadata: { title: '' } }))).toBe('')
  })

  it('工作目录：只认非空字符串', () => {
    expect(workdirOf(item({ agent_adr: '@vfs/agent/a', metadata: { workdir: '/w' } }))).toBe('/w')
    expect(workdirOf(item({ agent_adr: '@vfs/agent/a', metadata: { workdir: '' } }))).toBeUndefined()
    expect(workdirOf(item({ agent_adr: '@vfs/agent/a', metadata: { workdir: 123 } }))).toBeUndefined()
    expect(workdirOf(item({ agent_adr: '@vfs/agent/a' }))).toBeUndefined()
  })
})

/**
 * 流尾等待骨架的**兜底判据**。
 *
 * 它回答的是「智能体在跑，但屏幕上什么都没有」——正是「点了发送却半天没反应」
 * 那类反馈缺失的判据。因此这里成组钉住两件事：
 *
 * 1. 「在跑」只看**智能体节点**，与「根级骨架帧到没到」无关（变更不重放，
 *    根级骨架的 `created` 可能丢、也可能最后到）；
 * 2. 「有东西可看」必须按**渲染结果**算，而不是按 `status`：流式占位叶子
 *    （`body` / `notice`，内容为空）也是 `streaming`，却什么都画不出来——
 *    把它当内容，就正好在需要骨架的那一刻判成「不用补」。
 */
describe('needsTypingRow：流尾等待骨架（根级骨架帧丢失时的兜底来源）', () => {
  const msg = (p: Record<string, unknown>) => p as never

  it('智能体没在跑 → 不补（哪怕流里一条消息都没有）', () => {
    expect(needsTypingRow(false, [])).toBe(false)
    expect(needsTypingRow(false, [msg({ status: 'streaming', type: 'body', content: '半截' })])).toBe(
      false,
    )
  })

  it('智能体在跑、流里什么都没有 → 补（根级骨架的 created 还没到 / 丢了一次）', () => {
    expect(needsTypingRow(true, [])).toBe(true)
    expect(needsTypingRow(true, [msg({ status: 'completed', type: 'body', content: '上一轮' })])).toBe(
      true,
    )
  })

  it('智能体在跑、有在途正文 → 不补（正文本身在说话，根级骨架也已在位）', () => {
    expect(needsTypingRow(true, [msg({ status: 'streaming', type: 'body', content: '正在写' })])).toBe(
      false,
    )
    expect(
      needsTypingRow(true, [msg({ status: 'waiting_user_action', type: 'body', content: '选一个' })]),
    ).toBe(false)
  })

  it('智能体在跑、只有**空壳**流式节点 → 补（空壳渲染不出任何东西）', () => {
    expect(needsTypingRow(true, [msg({ status: 'streaming', type: 'notice', content: '' })])).toBe(
      true,
    )
    expect(needsTypingRow(true, [msg({ status: 'streaming', type: 'body', content: '\n\n' })])).toBe(
      true,
    )
    // 多模态形状的空壳同样算空壳（取值走契约层的 messageTextOf）
    expect(
      needsTypingRow(true, [
        msg({ status: 'streaming', type: 'body', content: [{ type: 'text', text: '  ' }] }),
      ]),
    ).toBe(true)
  })

  it('空壳判据只对文字类节点生效：streaming 的工具子骨架即便无参数也占一张卡片', () => {
    expect(
      needsTypingRow(true, [msg({ status: 'streaming', type: 'skeleton', content: '' })]),
    ).toBe(false)
  })

  it('空壳 + 真内容并存 → 不补（真内容已经把这一轮的存在说清楚了）', () => {
    expect(
      needsTypingRow(true, [
        msg({ status: 'streaming', type: 'notice', content: '' }),
        msg({ status: 'streaming', type: 'body', content: '答' }),
      ]),
    ).toBe(false)
  })
})
