/**
 * 三个渲染器的**动作装配**护栏（happy-dom）
 *
 * 动作按钮只有**一个来源**：节点自述 `schema.actions`（后端声明，可写节点由
 * 访问层注入「删除」）。渲染器最多补自己独有的两个（文本的保存 / 还原）；
 * 不再有「机制动作注入」这第二来源，也没有合并 / divider 这一步。
 *
 * 这里锁的是**每个渲染器声明的自有动作**与**节点自述动作的落位**，以及动作
 * 是否统一经 `action(id, payload)` 上抛。
 */
// @vitest-environment happy-dom
import { describe, expect, it } from 'vitest'
import { mount } from '@vue/test-utils'
import VdfsTextDetail from '../VdfsTextDetail.vue'
import VdfsReadonlyDetail from '../VdfsReadonlyDetail.vue'
import VdfsSessionDetail from '../VdfsSessionDetail.vue'
import type { DetailAction, VdfsItem } from '@/schemas/vdfs'

/** 一个可写资源节点 */
function node(partial: Partial<VdfsItem> = {}): VdfsItem {
  return {
    path: '@vfs/model/p1',
    name: 'p1',
    title: 'P1',
    kind: 'model',
    status: 'active',
    access: 'rw',
    ...partial,
  }
}

/** 后端注入的「删除」动作（任何已落盘可写节点都有） */
const DELETE_ACTION: DetailAction = {
  id: 'delete',
  label: '删除',
  style: 'danger',
  busy_label: '删除中…',
}

/** 带后端自述动作的节点 */
function nodeWithActions(actions: DetailAction[], partial: Partial<VdfsItem> = {}): VdfsItem {
  return node({ schema: { actions }, ...partial })
}

/** 动作区按钮的 tooltip 序列（图标按钮的 tooltip 就是动作名） */
function titles(w: ReturnType<typeof mount>): (string | undefined)[] {
  return w.findAll('.ea-btn').map((b) => b.attributes('title'))
}

describe('VdfsTextDetail 动作装配', () => {
  function mountText(actions: DetailAction[] = [DELETE_ACTION]) {
    return mount(VdfsTextDetail, {
      props: { node: nodeWithActions(actions), data: '# hi' },
      // 编辑器与本测无关：只关心动作区
      global: { stubs: { CodeEditor: true } },
    })
  }

  it('自有动作（保存 / 还原）在前，节点自述的删除在后（无注入 divider）', () => {
    const w = mountText()
    expect(titles(w)).toEqual(['保存', '还原', '删除'])
    expect(w.find('.ea-divider').exists()).toBe(false)
  })

  it('节点自述动作原样经 action 通道上抛（渲染器不自行处理）', async () => {
    const w = mountText()
    await w.find('button[title="删除"]').trigger('click')
    expect(w.emitted('action')).toEqual([['delete', undefined]])
    expect(w.emitted('save')).toBeUndefined()
  })

  it('节点没有自述动作时只剩自有动作（只读 / 草稿 / 系统地址的形态）', () => {
    const w = mountText([])
    expect(titles(w)).toEqual(['保存', '还原'])
    expect(w.find('.ea-divider').exists()).toBe(false)
  })
})

describe('VdfsReadonlyDetail 动作装配', () => {
  it('无自有动作：动作区完全来自节点自述', () => {
    const w = mount(VdfsReadonlyDetail, {
      props: { node: nodeWithActions([DELETE_ACTION]) },
    })
    expect(titles(w)).toEqual(['删除'])
    expect(w.find('.ea-divider').exists()).toBe(false)
  })

  it('节点自述动作原样经 action 通道上抛', async () => {
    const w = mount(VdfsReadonlyDetail, {
      props: { node: nodeWithActions([DELETE_ACTION]) },
    })
    await w.find('button[title="删除"]').trigger('click')
    expect(w.emitted('action')).toEqual([['delete', undefined]])
  })

  it('节点没有自述动作时动作区为空（外部只读文件：无事可做）', () => {
    const w = mount(VdfsReadonlyDetail, { props: { node: node() } })
    expect(w.findAll('.ea-btn')).toHaveLength(0)
  })

  it('描述、错误与动作优先，机制字段默认收进技术信息', () => {
    const w = mount(VdfsReadonlyDetail, {
      props: {
        node: nodeWithActions([DELETE_ACTION], {
          description: '资源说明',
          ext: 'json',
          custom_field: '扩展值',
        }),
        error: '读取失败',
      },
    })
    expect(w.find('.desc').text()).toBe('资源说明')
    expect(w.find('.detail-error').text()).toBe('读取失败')
    expect(titles(w)).toEqual(['删除'])
    const technical = w.find('details.technical-info')
    expect(technical.attributes('open')).toBeUndefined()
    expect(technical.find('summary').text()).toBe('技术信息')
    expect(technical.text()).toContain('model')
    expect(technical.text()).toContain('@vfs/model/p1')
    expect(technical.text()).toContain('json')
    expect(technical.text()).toContain('custom_field')
    expect(technical.text()).toContain('扩展值')
  })
})

describe('VdfsSessionDetail 动作装配', () => {
  /** Session 的子图很重（聊天工作区）：用桩只保留 props 通道 */
  const SessionStub = {
    name: 'Session',
    props: ['node', 'actions', 'actionDisabled', 'testing', 'busyActionId', 'saving'],
    template: '<div class="session-stub" />',
  }

  /**
   * 会话节点**自带 `schema`**：动作由后端随定义声明
   * （`plugins/session/options::session_detail_actions`）。形状照抄后端——
   * 含 `when = is_existing`，草稿靠它被滤掉。
   */
  const SESSION_DEFINITION = {
    binding: 'option',
    sections: [],
    actions: [
      {
        id: 'open-container',
        label: '进入下一级',
        style: 'primary',
        payload: { kind: 'session' },
        when: { key: 'is_existing', equals: true },
      },
    ],
  }

  /**
   * **逐字节抄自实跑回包**的另一种形状：缺席的约束位被序列化成 `null`。
   *
   * 判据必须对两种形状同答——「动作因一个 `null` 而整条消失」正是实测到的
   * 静默回归（会话详情的「进入下一级」），而前后端的序列化选择各自可能变，
   * 消费侧不能只对一种形状成立。
   */
  const SESSION_DEFINITION_WITH_NULLS = {
    binding: 'option',
    sections: [],
    actions: [
      {
        id: 'open-container',
        label: '进入下一级',
        style: 'primary',
        payload: { kind: 'session' },
        when: { key: 'is_existing', equals: true, not_equals: null, truthy: null },
      },
    ],
  }

  function sessionNode(partial: Partial<VdfsItem> = {}): VdfsItem {
    return node({ kind: 'session', ext: 'session', schema: SESSION_DEFINITION, ...partial })
  }

  function mountSession(target: VdfsItem, busyActionId: string | null = null) {
    return mount(VdfsSessionDetail, {
      props: { node: target, busyActionId },
      global: { stubs: { Session: SessionStub } },
    })
  }

  it('自有动作**来自节点定义**（前端不硬编码）；草稿按 when 判据被滤掉', () => {
    const w = mountSession(sessionNode())
    const actions = w.findComponent(SessionStub).props('actions') as DetailAction[]
    expect(actions.map((a) => a.id)).toEqual(['open-container'])
    expect(actions[0].label).toBe('进入下一级')
    expect(actions[0].payload).toEqual({ kind: 'session' })

    // 草稿没有地址 ⇒ `mechanismDetailValueOf` 给出 is_existing=false ⇒ 定义里的动作不出现
    const draft = mountSession(sessionNode({ path: '', name: '' }))
    expect(draft.findComponent(SessionStub).props('actions')).toEqual([])
  })

  it('定义的 `when` 带 null 占位时同样出现（线上形状回归）', () => {
    const w = mountSession(
      node({ kind: 'session', ext: 'session', schema: SESSION_DEFINITION_WITH_NULLS })
    )
    const actions = w.findComponent(SessionStub).props('actions') as DetailAction[]
    expect(actions.map((a) => a.id)).toEqual(['open-container'])
  })

  it('节点没有定义时不凭空造动作（渲染器不认识任何具体动作名）', () => {
    const w = mountSession(node({ kind: 'session', ext: 'session' }))
    expect(w.findComponent(SessionStub).props('actions')).toEqual([])
  })

  it('动作执行中的 id 原样下传给 Session，由动作区精确驱动忙态', () => {
    const w = mountSession(sessionNode(), 'delete')
    expect(w.findComponent(SessionStub).props('busyActionId')).toBe('delete')
  })

  it('Session 上抛的动作按 `id + 载荷` 转发（页面层只认这个形状）', async () => {
    const w = mountSession(sessionNode())
    w.findComponent(SessionStub).vm.$emit('action', 'reset', { k: 1 })
    expect(w.emitted('action')?.[0]).toEqual(['reset', { k: 1 }])
  })
})
