// @vitest-environment happy-dom
/**
 * MessageNode 组件级测试 —— 渲染只按 wire `NodeKind` 五值分派。
 *
 * 分派轴只有五格（body / notice / skeleton / interaction / typing）：每格只按**形状 +
 * 呈现数据**（title / icon / actions）渲染，不含任何业务分支。类名钩子来自 `NodeShell`
 * 的 `type-${facets.type}`，故 DOM 里只会出现五值（`type-skeleton` 等）。
 *
 * 「存量业务旧词（turn / tool_call / reasoning / compression / user_prompt）经
 * `nodeKindOf` 折到哪一格」这条读边界由 `messageTypes.spec` / `chat_node.spec` 专钉；
 * 本文件因此直接用**折后的五值**构造节点，逐格锁定可见渲染结果（含未登记类型兜底到 body）。
 */
import { describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import MessageNode from '../MessageNode.vue'
import { useRunningClock } from '@/composables/useRunningClock'
import {
  ALLOW_FOR_AGENT_KEY,
  ALLOW_FOREVER_KEY,
  RESUME_KEY,
  SKELETON_LAZY_KEY,
  type ResumePayload,
  type SkeletonLazySurface,
} from '@/composables/useChatConnection'
import type { ReleasedSummary } from '@/stores/skeletonLazy'
import type { ChatNode } from '@/schemas/chat_node'

/**
 * 构造合法 ChatNode（缺省：assistant / body / completed）。
 *
 * 分派轴即 `NodeKind` 五值，故 `type` 直接取折后形态；入参容忍 `string` 只为
 * 「未登记类型」那一条用例（`brand_new_type`）保留其兜底验证。
 */
const AS_PERSON = { kind: 'person', principal_adr: '@vfs/person/local' } as const
const AS_AGENT = { kind: 'agent', principal_adr: '@vfs/agent/main' } as const
const AS_TOOL = { kind: 'tool', principal_adr: '@vfs/vdfs/write' } as const

function msg(p: Partial<Omit<ChatNode, 'type'>> & { id: string; type?: string }): ChatNode {
  return { principal: AS_AGENT, type: 'body', content: '', status: 'completed', ...p } as unknown as ChatNode
}

function mountNode(node: ChatNode, extraProps: Record<string, unknown> = {}) {
  return mount(MessageNode, {
    props: { node, ...extraProps },
    global: { provide: { resume: vi.fn() } },
  })
}

describe('MessageNode：根级骨架（skeleton）容器三形态', () => {
  it('形态①：无子节点且流式中 → 默认单行折叠（头部「运行中」标签），展开才是等待骨架', async () => {
    const w = mountNode(msg({ id: 't1', type: 'skeleton', status: 'streaming', children: [] }))
    // 默认折叠：头部就是全部信号（运行中标签），等待脉动藏在其下
    expect(w.find('.node-head').attributes('aria-expanded')).toBe('false')
    expect(w.find('.node-tag.run').text()).toContain('运行中')
    await w.find('.node-head').trigger('click')
    expect(w.find('.skeleton-pending').exists()).toBe(true)
    expect(w.find('.skeleton-pending').attributes()).toMatchObject({
      role: 'status', 'aria-live': 'polite', 'aria-atomic': 'true',
    })
    expect(w.text()).toContain('正在思考')
  })

  it('形态②：子节点出现 → 展开后等待骨架消失，折叠叶与正文作为子流直排', async () => {
    const w = mountNode(
      msg({
        id: 't1',
        type: 'skeleton',
        status: 'streaming',
        children: [
          msg({ id: 'r1', type: 'notice', status: 'completed', content: '想了一下', parent_id: 't1' }),
          msg({ id: 'x1', type: 'body', status: 'streaming', content: '你好世界', parent_id: 't1' }),
        ],
      }),
    )
    await w.find('.node-head').trigger('click')
    expect(w.find('.skeleton-pending').exists()).toBe(false)
    // 折叠叶与正文各是一格（分派钩子即 NodeKind 五值）
    expect(w.findAll('.type-notice').length).toBe(1)
    expect(w.findAll('.type-body').length).toBe(1)
    expect(w.text()).toContain('你好世界')
  })

  it('形态③：失败 → 展开后交代条 + 重试（发射骨架 id，供 retry_subtree）', async () => {
    const w = mountNode(
      msg({
        id: 't1',
        type: 'skeleton',
        status: 'failed',
        error: '请求失败',
        actions: ['retry_subtree'],
        children: [msg({ id: 'x1', type: 'body', status: 'failed', content: '', error: '请求失败', parent_id: 't1' })],
      }),
    )
    await w.find('.node-head').trigger('click')
    // 骨架级错误条存在且携带错误文本；叶子级错误由父失败抑制（不重复报错）
    const boxes = w.findAll('.error-box')
    expect(boxes.length).toBe(1)
    expect(boxes[0].attributes()).toMatchObject({
      role: 'alert', 'aria-live': 'assertive', 'aria-atomic': 'true',
    })
    expect(boxes[0].text()).toContain('请求失败')
    await boxes[0].find('button.retry').trigger('click')
    expect(w.emitted('retry')?.[0]).toEqual(['t1'])
  })

  it('形态③变体：失败且无子节点 → 展开后交代条而非等待骨架（请求即败场景）', async () => {
    const w = mountNode(msg({ id: 't1', type: 'skeleton', status: 'failed', error: 'bad', children: [] }))
    await w.find('.node-head').trigger('click')
    expect(w.find('.skeleton-pending').exists()).toBe(false)
    expect(w.find('.error-box').exists()).toBe(true)
  })

  it('中止的骨架同样给交代条 + 重试（中止不是故障）', async () => {
    const w = mountNode(
      msg({
        id: 't1',
        type: 'skeleton',
        status: 'aborted',
        actions: ['retry_subtree'],
        children: [msg({ id: 'x1', type: 'body', content: '半截', parent_id: 't1' })],
      }),
    )
    await w.find('.node-head').trigger('click')
    const boxes = w.findAll('.error-box')
    expect(boxes.length, '中止必须有交代，否则这一轮看起来像正常结束').toBe(1)
    expect(boxes[0].attributes()).toMatchObject({
      role: 'alert', 'aria-live': 'assertive', 'aria-atomic': 'true',
    })
    expect(boxes[0].text()).toContain('已中止')
    expect(boxes[0].text()).not.toContain('⚠')
    expect(boxes[0].classes(), '不渲染成故障红').toContain('aborted')
    await boxes[0].find('button.retry').trigger('click')
    expect(w.emitted('retry')?.[0]).toEqual(['t1'])
  })

  it('已完成 → 展开后既无交代条也无重试（正常结束不该有多余角标）', async () => {
    const w = mountNode(
      msg({
        id: 't1',
        type: 'skeleton',
        status: 'completed',
        children: [msg({ id: 'x1', type: 'body', content: '完整', parent_id: 't1' })],
      }),
    )
    await w.find('.node-head').trigger('click')
    expect(w.findAll('.error-box').length).toBe(0)
    expect(w.findAll('button.retry').length).toBe(0)
  })
})

describe('MessageNode：折叠叶（notice）始终单行', () => {
  it('流式中：行头呼吸动效 +「处理中…」，收起态不渲染正文', () => {
    const w = mountNode(msg({ id: 'r1', type: 'notice', status: 'streaming', content: '生成中的思考' }))
    const head = w.find('.node-head')
    expect(head.exists()).toBe(true)
    expect(head.classes()).toContain('thinking')
    expect(head.text()).toContain('处理中')
    // 折叠叶默认收起（`v-if`）：折叠内容不占 DOM
    expect(w.find('.node-body').exists()).toBe(false)
  })

  it('完成后：标题「提示」，仍保持折叠', () => {
    const w = mountNode(msg({ id: 'r1', type: 'notice', status: 'completed', content: '已完成的思考' }))
    const head = w.find('.node-head')
    expect(head.text()).toContain('提示')
    expect(head.classes()).not.toContain('thinking')
    expect(w.find('.node-body').exists()).toBe(false)
  })
})

describe('MessageNode：工具子骨架（skeleton 容器，自身正文提升为「请求」视图）', () => {
  it('运行中：默认单行「运行中」标签 + 动效点；有 started_at 才给时长；展开后参数是「请求」视图', async () => {
    const { nowMs } = useRunningClock()
    const w = mountNode(
      msg({
        id: 'tc1',
        type: 'skeleton',
        title: 'shell',
        status: 'streaming',
        meta: { started_at: nowMs.value - 47_000 },
        content: '{"cmd":"ls"}',
        children: [],
      }),
    )
    const tag = w.find('.node-tag')
    expect(tag.classes()).toContain('run')
    expect(tag.find('.tag-dots').exists()).toBe(true)
    expect(tag.text()).toContain('运行中')
    expect(w.find('.tag-elapsed').text()).toBe('47s')
    // 默认折叠；展开后不作空壳等待脉动——自身正文已提升为「请求」视图子节点
    expect(w.find('.node-head').attributes('aria-expanded')).toBe('false')
    await w.find('.node-head').trigger('click')
    expect(w.find('.skeleton-pending').exists()).toBe(false)
    const reqRow = w.find('.msg.type-body')
    expect(reqRow.exists()).toBe(true)
    expect(reqRow.find('.node-title').text()).toBe('请求')
    // 请求视图默认也是单行：再展开它才见参数 JSON（与响应同一套折叠机制）
    expect(reqRow.find('.node-head').attributes('aria-expanded')).toBe('false')
    await reqRow.find('.node-head').trigger('click')
    const pre = w.find('pre.json.req')
    expect(pre.exists()).toBe(true)
    // 高亮器把 JSON pretty-print 后逐 token 上色
    expect(pre.text()).toContain('"cmd"')
    expect(pre.text()).toContain('"ls"')
  })

  it('无 started_at（旧数据）→ 不显示时长，也不编一个数', () => {
    const w = mountNode(
      msg({ id: 'tc1', type: 'skeleton', title: 'shell', status: 'streaming', content: '{}', children: [] }),
    )
    expect(w.find('.node-tag.run').exists()).toBe(true)
    expect(w.find('.tag-elapsed').exists()).toBe(false)
  })

  it('待用户确认 → 「待确认」标签（warn 变体）；终态不给标签', () => {
    const waiting = mountNode(
      msg({ id: 'tc1', type: 'skeleton', title: 'shell', status: 'waiting_user_action', content: '{}', children: [] }),
    )
    expect(waiting.find('.node-tag').text()).toContain('待确认')
    expect(waiting.find('.node-tag').classes()).toContain('warn')

    const done = mountNode(
      msg({ id: 'tc2', type: 'skeleton', title: 'shell', status: 'completed', content: '{}', children: [] }),
    )
    expect(done.find('.node-tag').exists()).toBe(false)
  })

  it('容器自身 content（请求参数）提升为「请求」视图：默认单行，展开才见 JSON（带请求强调边）', async () => {
    const w = mountNode(
      msg({
        id: 'tc1',
        type: 'skeleton',
        title: 'shell',
        status: 'completed',
        content: '{"cmd":"ls"}',
        children: [],
      }),
    )
    // 容器默认折叠
    expect(w.find('.node-head').attributes('aria-expanded')).toBe('false')
    await w.find('.node-head').trigger('click')
    const reqRow = w.find('.msg.type-body')
    expect(reqRow.find('.node-title').text()).toBe('请求')
    // 请求视图默认单行；展开才是高亮 JSON 代码块
    expect(reqRow.find('.node-head').attributes('aria-expanded')).toBe('false')
    await reqRow.find('.node-head').trigger('click')
    const pre = w.find('pre.json.req')
    expect(pre.exists()).toBe(true)
    expect(pre.classes()).toContain('req')
    expect(pre.text()).toContain('"cmd"')
    expect(pre.text()).toContain('"ls"')
  })

  it('工具结果是 role=tool 的正文子节点，随子流递归渲染（与「请求」视图同列，请求排最前）', async () => {
    const w = mountNode(
      msg({
        id: 'tc1',
        type: 'skeleton',
        title: 'shell',
        status: 'completed',
        content: '{"cmd":"ls"}',
        children: [msg({ id: 'res1', type: 'body', principal: AS_TOOL, status: 'completed', content: '"ok"', parent_id: 'tc1' })],
      }),
    )
    await w.find('.node-head').trigger('click')
    expect(w.find('.skeleton-pending').exists()).toBe(false)
    // 请求视图 + 结果子节点都在子流里：分派钩子只会出现五值
    expect(w.findAll('.type-body').length).toBe(2)
    expect(w.text()).toContain('请求')
    expect(w.text()).toContain('"ok"')
  })

  it('内含待审批提问子节点 → 提问格出现审批入口（仅本次批准）', () => {
    const w = mountNode(
      msg({
        id: 'tc1',
        type: 'skeleton',
        title: 'shell',
        status: 'streaming',
        content: '{}',
        children: [
          msg({
            id: 'up1',
            type: 'interaction',
            status: 'waiting_user_action',
            meta: { prompt: { kind: 'confirm', tool_name: 'shell', risk_level: 'high', description: '删除文件' } },
            parent_id: 'tc1',
          }),
        ],
      }),
    )
    expect(w.find('.type-interaction').exists()).toBe(true)
    expect(w.text()).toContain('仅本次批准')
  })

  it('可补充参数的可恢复失败（后端下发 supply）→ 出现补充参数入口', () => {
    const w = mountNode(
      msg({
        id: 'tc1',
        type: 'skeleton',
        title: 'shell',
        status: 'failed',
        error: '参数缺失',
        meta: { failure_kind: 'error', recoverable: true },
        actions: ['retry', 'supply'],
        content: '{}',
        children: [],
      }),
    )
    expect(w.find('.skeleton-supply').exists()).toBe(true)
  })

  it('可恢复失败（后端下发 retry）→ 交代条重试发射骨架 id', async () => {
    const w = mountNode(
      msg({
        id: 'tc1',
        type: 'skeleton',
        title: 'shell',
        status: 'failed',
        error: '工具执行失败',
        meta: { failure_kind: 'error', recoverable: true },
        actions: ['retry'],
        content: '{}',
        children: [],
      }),
    )
    const btn = w.find('.error-box button.retry')
    expect(btn.exists()).toBe(true)
    await btn.trigger('click')
    expect(w.emitted('retry')?.[0]).toEqual(['tc1'])
  })
})

/**
 * 分派器路由与内容形态 —— 分派器只做「按 NodeKind 路由」，渲染形态由各渲染器负责。
 *
 * 这一组同时是压缩形态的回归锚：压缩与思考同在 `notice` 一格，靠**是否携带读数行**
 * （`node.stats`）分道——有行走「压缩动作」样式，
 * 无行走 Markdown。夹具因此只给 `stats` 而不给 `meta` 数字：**本组件不认识那些字段名**，
 * 数字→文案的口径在后端（判据在 `plugins/agent/stats_reading.test.rs`）。
 */
describe('MessageNode：折叠叶内的压缩动作（notice + 读数行）', () => {
  it('带读数行的压缩 → 「系统动作」样式（notice-note），不是普通 Markdown 正文', async () => {
    const w = mountNode(
      msg({
        id: 'cp1',
        type: 'notice',
        status: 'streaming',
        content: '正在压缩上下文…',
        stats: { rows: [{ label: '当前水位', value: '150k' }] },
      }),
    )
    // 折叠叶默认收起，展开后看正文分道
    await w.find('.node-head').trigger('click')
    expect(w.find('.notice-note').exists()).toBe(true)
    expect(w.find('.notice-note').text()).toContain('正在压缩上下文')
    expect(w.find('.markdown-body').exists()).toBe(false)
  })

  it('压缩失败 → 错误条 + 重试入口（发射压缩节点自己的 id，供 retry_compaction）', async () => {
    const w = mountNode(
      msg({
        id: 'cp1',
        type: 'notice',
        status: 'failed',
        actions: ['retry_compaction'],
        content: '压缩未完成（模型请求失败：429 Too Many Requests），已保留完整历史',
        stats: { rows: [{ label: '当前水位', value: '150k' }] },
      }),
    )
    await w.find('.node-head').trigger('click')
    expect(w.find('.error-box').exists()).toBe(true)
    expect(w.find('.error-box').text()).toContain('429 Too Many Requests')
    expect(w.find('.notice-note').exists()).toBe(false)
    const retry = w.find('.error-box button.retry')
    expect(retry.exists()).toBe(true)
    await retry.trigger('click')
    expect(w.emitted('retry')?.[0]).toEqual(['cp1'])
  })

  it('后端排好的行逐字显示（水位 / 上限 / 触发来源 / 丢了几条），前端不做数值格式化', async () => {
    const w = mountNode(
      msg({
        id: 'cp1',
        type: 'notice',
        status: 'completed',
        content: '已压缩上下文（12 → 3 条）',
        stats: {
          rows: [
            { label: '压缩后水位', value: '30k' },
            { label: '上限', value: '200k' },
            { label: '触发', value: '自动整理' },
            { label: '压掉', value: '9 条' },
          ],
        },
      }),
    )
    await w.find('.node-head').trigger('click')
    const facts = w.find('.notice-facts').text()
    expect(facts).toContain('压缩后水位 30k')
    expect(facts).toContain('上限 200k')
    expect(facts).toContain('触发 自动整理')
    expect(facts).toContain('压掉 9 条')
    expect(w.find('.notice-note').text()).toContain('12 → 3 条')
  })

  it('旧后端（无读数行）⇒ 不算压缩动作，落 Markdown；不编事实行', async () => {
    const w = mountNode(msg({ id: 'cp1', type: 'notice', status: 'completed', content: '压缩上下文' }))
    await w.find('.node-head').trigger('click')
    expect(w.find('.notice-note').exists()).toBe(false)
    expect(w.find('.notice-facts').exists()).toBe(false)
    expect(w.find('.markdown-body').exists()).toBe(true)
  })
})

describe('MessageNode：正文格（body）与兜底', () => {
  it('用户消息走右对齐气泡，头部是「你」', () => {
    const w = mountNode(msg({ id: 'u1', principal: AS_PERSON, type: 'body', content: '你好' }))
    expect(w.find('.user-bubble').exists()).toBe(true)
    expect(w.find('.node-head').text()).toContain('你')
    expect(w.find('.user-bubble').text()).toContain('你好')
  })

  it('未登记的 wire 类型折叠到 body：内容照常显示，智能体流不空白', () => {
    const w = mountNode(
      msg({ id: 'new1', type: 'brand_new_type', content: '未来类型的内容' }),
    )
    expect(w.text()).toContain('未来类型的内容')
    expect(w.find('.node-head').exists()).toBe(true)
  })
})

/**
 * 压缩后的**历史记忆**（`meta.compacted`）：它挂在人一族的主体上（后端为让对话以
 * user 开头），但它是系统产出的记忆，不是用户说的话——分派器把它路由到折叠叶（notice），
 * 而非右对齐的用户气泡。这里钉住四个可见后果：标题 / 对齐 / 默认收起 / 不给悬停操作。
 */
describe('MessageNode：压缩后的历史记忆（折叠叶，不是「你说的那句话」）', () => {
  const memory = (extra: Partial<ChatNode> = {}) =>
    msg({
      id: 'mem1',
      principal: AS_PERSON,
      status: 'completed',
      content: '[CONTEXT SNAPSHOT — 压缩的历史记忆，基于它继续任务]\n要点一\n要点二',
      meta: { compacted: true },
      stats: {
        rows: [
          { label: '压缩后水位', value: '9k' },
          { label: '完整历史', value: '已转存' },
        ],
      },
      ...extra,
    })

  it('标题自述「历史记忆」，且不是用户消息的右对齐形态', () => {
    const w = mountNode(memory())
    expect(w.find('.node-title').text()).toBe('历史记忆')
    expect(w.find('.msg').classes()).not.toContain('user')
  })

  it('默认收起（记忆体很长，不得盖过对话本体）', () => {
    const w = mountNode(memory())
    expect(w.find('.node-head').attributes('aria-expanded')).toBe('false')
    expect(w.find('.notice-memory').exists()).toBe(false)
  })

  it('展开后：记忆原文原样可读 + 事实行（水位 / 已转存）', async () => {
    const w = mountNode(memory())
    await w.find('.node-head').trigger('click')
    expect(w.find('.notice-pre').text()).toContain('CONTEXT SNAPSHOT')
    const facts = w.find('.notice-facts').text()
    expect(facts).toContain('压缩后水位 9k')
    expect(facts).toContain('完整历史 已转存')
  })

  it('不给悬停操作（系统记忆的编辑 / 删除不走悬停）', () => {
    const w = mountNode(memory())
    expect(w.findAll('.node-act')).toHaveLength(0)
  })

  it('旧智能体（后端没给读数行）⇒ 事实行不出现，不编数字', () => {
    const w = mountNode(memory({ stats: undefined }))
    expect(w.find('.notice-facts').exists()).toBe(false)
  })
})

/**
 * 结构轴递归—— **这次事故的回归锚**。
 *
 *  之后轮的根就是用户消息节点（`body` / `person`）：`rebuild` 折出的骨架与它
 * 同 id 被并掉，模型正文 / 思考 / 工具卡全部挂在它下面。而递归曾经只由 `skeleton`
 * 渲染器施加，于是整棵响应子树永不渲染——界面只剩一个用户气泡，typing 熄灭后什么都没有。
 *
 * 因此这一组的夹具一律用**生产形状**（根 = body/person），断言的是「子流必须被画出来」，
 * 而不是「某种类型会递归」。判据与形态无关：换个形态当根，结论不变。
 */
describe('MessageNode：结构轴递归（生产形状 = 用户 body 节点当根）', () => {
  const scopeRoot = (children: ChatNode[]) =>
    msg({ id: 'u1', principal: AS_PERSON, type: 'body', content: '读文件', children })

  it('用户 body 根带子 → 整棵响应子树必须渲染', () => {
    const w = mountNode(
      scopeRoot([msg({ id: 'a1', type: 'body', content: '读完了，内容如上。', parent_id: 'u1' })]),
    )
    expect(w.find('.user-bubble').text()).toContain('读文件')
    expect(w.text(), '响应子树不渲染 = 用户发完消息只看到自己的气泡').toContain('读完了，内容如上。')
    expect(w.find('.node-subtree').exists()).toBe(true)
  })

  it('用户根下的助手正文直排：不重复一行折叠头（父是 body 也算容器）', () => {
    const w = mountNode(scopeRoot([msg({ id: 'a1', type: 'body', content: '回答', parent_id: 'u1' })]))
    expect(w.findAll('.node-head'), '只有用户根那一行头').toHaveLength(1)
    expect(w.find('.node-subtree .markdown-body').text()).toContain('回答')
  })

  it('工具链全可见：工具卡默认单行，展开后请求视图 + 结果 + 收尾正文同现；层级只由 depth 表达', async () => {
    const w = mountNode(
      scopeRoot([
        msg({
          id: 'tc1',
          type: 'skeleton',
          title: 'vdfs_read',
          content: '{"path":"a.txt"}',
          parent_id: 'u1',
          children: [
            msg({ id: 'res1', type: 'body', principal: AS_TOOL, content: '文件内容', parent_id: 'tc1' }),
          ],
        }),
        msg({ id: 'a1', type: 'body', content: '读完了。', parent_id: 'u1' }),
      ]),
    )
    expect(w.find('.type-skeleton').exists()).toBe(true)
    // 工具卡默认单行折叠；收起态摘要是结果子节点内容，请求要展开才见
    expect(w.text()).not.toContain('"path":"a.txt"')
    // heads：[0] = 用户根，[1] = 工具卡
    await w.findAll('.node-head')[1].trigger('click')
    // 展开后：请求视图（收起态单行摘要即参数）与结果同现，收尾正文一直都在
    expect(w.text()).toContain('"path":"a.txt"')
    expect(w.text()).toContain('文件内容')
    expect(w.text()).toContain('读完了。')
    // depth1 与根左缘齐平；depth2 才缩进 + 引导竖线（请求视图与结果都在 depth2）
    expect(w.find('.type-skeleton').classes()).not.toContain('nested')
    expect(w.findAll('.msg.nested')).toHaveLength(2)
  })

  it('递归与形态无关：notice 当根带子，子流照样渲染', () => {
    const w = mountNode(
      msg({
        id: 'n1',
        type: 'notice',
        content: '一段提示',
        children: [msg({ id: 'a1', type: 'body', content: '子流内容', parent_id: 'n1' })],
      }),
    )
    expect(w.text()).toContain('子流内容')
  })

  it('收起用户气泡只收起气泡：回答留在流里（轮不是可折叠的可见对象）', async () => {
    const w = mountNode(scopeRoot([msg({ id: 'a1', type: 'body', content: '回答还在', parent_id: 'u1' })]))
    await w.find('.node-head').trigger('click')
    expect(w.find('.user-bubble').exists()).toBe(false)
    expect(w.text()).toContain('回答还在')
  })

  it('工具卡默认单行：收起态藏住「请求」与结果；展开即现，再收起再藏', async () => {
    const w = mountNode(
      scopeRoot([
        msg({
          id: 'tc1',
          type: 'skeleton',
          title: 'vdfs_read',
          content: '{}',
          parent_id: 'u1',
          children: [
            msg({ id: 'res1', type: 'body', principal: AS_TOOL, content: '结果正文', parent_id: 'tc1' }),
          ],
        }),
      ]),
    )
    const heads = () => w.findAll('.node-head')
    // 0 = 用户根，1 = 工具卡：默认已是折叠态，请求与结果都在 DOM 之外
    expect(heads()[1].attributes('aria-expanded')).toBe('false')
    expect(w.find('.type-skeleton .msg').exists()).toBe(false)
    // 展开 → 请求视图与结果整棵子流出现
    await heads()[1].trigger('click')
    expect(w.find('.type-skeleton .msg').exists()).toBe(true)
    expect(w.text()).toContain('结果正文')
    // 再收起 → 子流整棵从 DOM 摘掉（收起态只在头部留一行摘要）
    await heads()[1].trigger('click')
    expect(w.find('.type-skeleton .msg').exists()).toBe(false)
  })

  it('子树里的重试一路抛到根（递归契约不吞事件）', async () => {
    const w = mountNode(
      scopeRoot([
        msg({
          id: 'tc1',
          type: 'skeleton',
          title: 'shell',
          status: 'failed',
          error: '工具执行失败',
          meta: { failure_kind: 'error', recoverable: true },
          actions: ['retry'],
          content: '{}',
          parent_id: 'u1',
          children: [],
        }),
      ]),
    )
    await w.find('.error-box button.retry').trigger('click')
    expect(w.emitted('retry')?.[0]).toEqual(['tc1'])
  })

  it('typing 占位不算真实子：不渲染成一条正文', () => {
    const w = mountNode(
      scopeRoot([msg({ id: '__typing__u1', type: 'typing', status: 'streaming', parent_id: 'u1' })]),
    )
    expect(w.find('.node-subtree').exists()).toBe(false)
  })
})

/**
 * 节点头的键盘可达性。节点头用原生 `<button>`：可聚焦与按钮语义是元素自带的，
 * 无需再写 `role="button"` / `tabindex="0"`（那是裸 div 时代的残留）。
 * 这里锁住三件事：是原生 button、开关语义（aria-expanded）、键盘能真的触发折叠。
 */
describe('MessageNode：节点头键盘可达性', () => {
  // 折叠叶（notice）默认收起，是验证折叠开关语义最干净的载体
  const foldMsg = () => msg({ id: 'r1', type: 'notice', status: 'completed', content: '一段思考' })

  it('节点头是原生 button 且带开关语义（无冗余 role / tabindex）', () => {
    const w = mountNode(foldMsg())
    const head = w.find('.node-head')
    expect(head.element.tagName).toBe('BUTTON')
    expect(head.attributes('role')).toBeUndefined()
    expect(head.attributes('tabindex')).toBeUndefined()
    expect(head.attributes('aria-expanded')).toBe('false')
    expect(head.attributes('aria-label')).toContain('展开')
  })

  it('Enter 与 Space 都能切换折叠，且 aria-expanded 随之更新', async () => {
    const w = mountNode(foldMsg())
    const head = w.find('.node-head')
    expect(w.find('.node-body').exists()).toBe(false)

    await head.trigger('keydown', { key: 'Enter' })
    expect(w.find('.node-body').exists()).toBe(true)
    expect(w.find('.node-head').attributes('aria-expanded')).toBe('true')

    await w.find('.node-head').trigger('keydown', { key: ' ' })
    expect(w.find('.node-body').exists()).toBe(false)
    expect(w.find('.node-head').attributes('aria-expanded')).toBe('false')
  })

  it('根级骨架的悬停操作按钮带可读名称（键盘与读屏都能识别）', () => {
    const w = mountNode(msg({ id: 't1', type: 'skeleton', status: 'completed', children: [] }))
    const acts = w.findAll('.node-act')
    expect(acts.length).toBeGreaterThan(0)
    for (const b of acts) {
      expect(b.attributes('aria-label'), '图标按钮必须有无障碍名称').toBeTruthy()
    }
  })

  it('操作按钮的点击不冒泡成折叠切换（否则点删除会顺手展开卡片）', async () => {
    const w = mountNode(msg({ id: 'm1', type: 'body', status: 'completed', content: 'hi' }))
    const before = w.find('.node-body').exists()
    await w.find('.node-act').trigger('click')
    expect(w.find('.node-body').exists()).toBe(before)
  })
})

/**
 * 已折叠释放的骨架（[] 惰性重取 · 判据 4）：后代被本地摘掉后，界面必须
 * 1. 给一行**摘要 chip**（多少条 / 什么类型 / 还在跑几个）——否则折叠态看起来
 *    像「这一轮空了」，用户无法判断里面有过什么、还能不能等；
 * 2. **抑制**「无响应兜底」——子节点是被本地释放的，不是「这次没跑」；
 * 3. 把**折叠态变化**经注入面转给 `useChatConnection`（释放 / 重取的实现在那边）。
 *
 * 夹具取一个「有请求、无响应」自述的骨架（`meta.failure_kind = not_executed`）：
 * 未释放时它按兜底渲染，释放后兜底必须让位给 chip——同一份节点数据，两种可见形态。
 */
describe('MessageNode：已折叠释放的骨架（[] 惰性重取 · 判据 4）', () => {
  /** 「有请求、无响应」自述 + 无子节点：未释放时兜底该出，释放后必须让位 */
  const noResultSkeleton = () =>
    msg({ id: 'skel', type: 'skeleton', status: 'completed', meta: { failure_kind: 'not_executed' }, children: [] })

  function lazyStub(over: { isReleased?: boolean; summary?: ReleasedSummary } = {}) {
    return {
      onCollapse: vi.fn(),
      isReleased: vi.fn(() => over.isReleased ?? false),
      summaryOf: vi.fn(() => over.summary),
    } satisfies SkeletonLazySurface
  }

  function mountLazy(node: ChatNode, lazy: ReturnType<typeof lazyStub>) {
    return mount(MessageNode, {
      props: { node },
      global: { provide: { resume: vi.fn(), [SKELETON_LAZY_KEY]: lazy } },
    })
  }

  it('已释放 → 展开后折叠释放摘要 chip：多少条 / 什么类型 / 还在跑几个', async () => {
    const w = mountLazy(
      noResultSkeleton(),
      lazyStub({ isReleased: true, summary: { count: 3, byType: { body: 2, skeleton: 1 }, running: 1 } }),
    )
    await w.find('.node-head').trigger('click')
    const chip = w.find('.skeleton-released')
    expect(chip.exists()).toBe(true)
    expect(chip.text()).toContain('已折叠释放 3 项')
    // 类型分布经 messageTypeLabel 翻成人话（body ⇒ 正文、skeleton ⇒ 组合），不摆线格式词
    expect(chip.text()).toContain('正文 2')
    expect(chip.text()).toContain('组合 1')
    expect(chip.text()).toContain('还在跑 1 个')
  })

  it('已释放 ⇒ 展开后抑制「无响应兜底」（子节点是被本地摘掉的，不是「这次没跑」）', async () => {
    const w = mountLazy(
      noResultSkeleton(),
      lazyStub({ isReleased: true, summary: { count: 1, byType: { body: 1 }, running: 0 } }),
    )
    await w.find('.node-head').trigger('click')
    expect(w.find('.skeleton-missing').exists()).toBe(false)
  })

  it('对照：未释放 ⇒ 展开后兜底照出（「未执行」自述），且不出现释放 chip', async () => {
    const w = mountLazy(noResultSkeleton(), lazyStub())
    await w.find('.node-head').trigger('click')
    expect(w.find('.skeleton-missing').exists()).toBe(true)
    expect(w.find('.skeleton-missing').text()).toContain('未执行')
    expect(w.find('.skeleton-released').exists()).toBe(false)
  })

  it('释放但无摘要（count=0 的空子树）⇒ 既不出 chip 也不编兜底', () => {
    const w = mountLazy(noResultSkeleton(), lazyStub({ isReleased: true, summary: undefined }))
    expect(w.find('.skeleton-released').exists()).toBe(false)
    expect(w.find('.skeleton-missing').exists()).toBe(false)
  })

  it('折叠态变化经注入面转发（骨架默认折叠，首次点击是展开 ⇒ onCollapse(mid, true)）', async () => {
    const lazy = lazyStub({ isReleased: true, summary: { count: 2, byType: { body: 2 }, running: 0 } })
    const w = mountLazy(noResultSkeleton(), lazy)
    // 骨架默认单行折叠；点开 ⇒ 折叠态变化要送到惰性重取面（按需重取）
    await w.find('.node-head').trigger('click')
    expect(lazy.onCollapse).toHaveBeenCalledWith('skel', true)
  })

  it('缺注入面（单测直挂 / 旧面板）⇒ 界面照常：无 chip、无兜底抑制、折叠不炸', async () => {
    const w = mountNode(noResultSkeleton())
    // 无 SKELETON_LAZY_KEY：isReleased 恒 false ⇒ 走未释放路径（兜底照出）
    await w.find('.node-head').trigger('click')
    expect(w.find('.skeleton-missing').exists()).toBe(true)
    expect(w.find('.skeleton-released').exists()).toBe(false)
  })
})

/**
 * 工具确认卡的授权范围 —— once 始终可用，agent / permanent 由服务端明确列出。
 *
 * 三档写的是**三笔不同的事实**：批准只批这一次（`authz.granted`）；智能体放行改智能体
 * 执行阈值；永久放行改当前审批卡绑定沙箱档案里的工具授权上限。这里不仅钉按钮可见性，
 * 也钉「先改策略、再批准本次」的顺序，以及永久授权的档案绑定缺失时不写、不批准。
 */
describe('MessageNode：工具确认的授权范围', () => {
  /** 一张工具确认卡；不传 scope/policy 就是旧审批卡。 */
  function confirmTree(risk?: string, approvalScopes?: unknown, policy?: unknown, approvalReason?: unknown): ChatNode {
    return msg({
      id: 'tc1',
      type: 'skeleton',
      title: 'shell',
      status: 'waiting_user_action',
      content: '{}',
      children: [
        msg({
          id: 'up1',
          type: 'interaction',
          status: 'waiting_user_action',
          meta: {
            prompt: {
              kind: 'confirm',
              tool_name: 'shell',
              description: '删除文件',
              ...(risk ? { risk_level: risk } : {}),
              ...(approvalScopes !== undefined ? { approval_scopes: approvalScopes } : {}),
              ...(approvalReason !== undefined ? { approval_reason: approvalReason } : {}),
              ...(policy !== undefined ? { policy } : {}),
            },
          },
          parent_id: 'tc1',
        }),
      ],
    })
  }

  /**
   * 挂载并接上三个注入口，返回「谁先被调到」的调用序列。
   *
   * 序列是判据的一部分：策略（阈值 / 工具上限）必须先落定，恢复载荷里的
   * `risk_level` / 授权清单才读得到新值——反过来的话本次恢复仍按旧策略判，
   * 用户会看到「刚点了放行又弹一次」。
   */
  function mountWithPorts(node: ChatNode) {
    const calls: string[] = []
    const resumed: ResumePayload[] = []
    const allowed: string[] = []
    const granted: string[] = []
    const w = mount(MessageNode, {
      props: { node },
      global: {
        provide: {
          [RESUME_KEY]: (p: ResumePayload) => {
            calls.push(`resume:${p.action}`)
            resumed.push(p)
          },
          [ALLOW_FOR_AGENT_KEY]: async (risk: string) => {
            // 真实实现是一次后端写（必然跨微任务）。这里显式让出一拍，
            // 否则「先抬阈值再批准」这条顺序在没有 await 时也会碰巧成立。
            await Promise.resolve()
            calls.push(`allow:${risk}`)
            allowed.push(risk)
          },
          [ALLOW_FOREVER_KEY]: async (sandboxAdr: string, tool: string, risk: string) => {
            await Promise.resolve()
            calls.push(`grant:${sandboxAdr}:${tool}:${risk}`)
            granted.push(`${sandboxAdr}:${tool}:${risk}`)
          },
        },
      },
    })
    return { w, calls, resumed, allowed, granted }
  }

  it('审批摘要先说明动作、目标与后果，原始参数默认折叠', () => {
    const tree = confirmTree('high')
    const interaction = tree.children![0]
    interaction.meta = {
      prompt: {
        kind: 'confirm',
        tool_name: 'vdfs_delete',
        risk_level: 'high',
        description: '通用工具说明',
        args: { path: 'tmp/old.txt', recursive: true },
        approval: {
          action: '删除文件或目录',
          effect: 'file_delete',
          target_label: '目标路径',
          target: 'tmp/old.txt',
        },
      },
    }
    const w = mountWithPorts(tree).w
    expect(w.find('.up-confirm-action').text()).toBe('删除文件或目录')
    expect(w.find('.up-confirm-target').text()).toContain('目标路径')
    expect(w.find('.up-confirm-target code').text()).toBe('tmp/old.txt')
    expect(w.find('.up-confirm-effect').text()).toContain('会删除')
    expect(w.find('.up-risk').text()).toBe('高风险')
    expect(w.find('.up-args pre').exists()).toBe(true)
    expect(w.find('.up-args').attributes('open')).toBeUndefined()
    expect(w.text()).not.toContain('通用工具说明')
  })

  it('没有审批摘要时保留描述与参数回退，不猜工具语义', () => {
    const tree = confirmTree()
    tree.children![0].meta = {
      prompt: {
        kind: 'confirm',
        tool_name: 'custom_tool',
        description: '自定义操作说明',
        args: { path: 'tmp/x' },
      },
    }
    const w = mountWithPorts(tree).w
    expect(w.find('.up-confirm-desc').text()).toBe('自定义操作说明')
    expect(w.find('.up-confirm-action').exists()).toBe(false)
    expect(w.find('.up-args pre').text()).toContain('tmp/x')
  })

  it('确认卡说明「未选档使用 default、批准不等于隔离」——与首启同一条边界声明', () => {
    const w = mountWithPorts(confirmTree('high')).w
    const note = w.find('.up-sandbox-hint')
    expect(note.exists()).toBe(true)
    expect(note.text()).toContain('不等于隔离')
    expect(note.text()).toContain('取决于实际 worker 配置')
    expect(note.text()).not.toContain('不提供进程、容器或网络隔离')
  })

  it('旧审批卡没有 scope/policy 仍可渲染：once 与拒绝可用，不猜长期放行', () => {
    const legacy = mountWithPorts(confirmTree('high')).w
    expect(legacy.find('button.up-approve').text()).toBe('仅本次批准')
    expect(legacy.find('button.up-reject').exists()).toBe(true)
    expect(legacy.find('button.up-allow-agent').exists()).toBe(false)
    expect(legacy.find('button.up-allow-forever').exists()).toBe(false)
    expect(legacy.find('.up-scope-hint').text()).toContain('仅批准只对这一次调用生效')
    expect(legacy.find('.up-scope-hint').text()).not.toContain('本智能体')
    expect(legacy.find('.up-scope-hint').text()).not.toContain('永久放行')
  })

  it('服务端明确列出全部 scope 时显示两档长期放行，once 始终保留', () => {
    const w = mountWithPorts(
      confirmTree('high', ['once', 'agent', 'permanent'], { sandbox_adr: '@vfs/sandbox/strict', revision: 0 }),
    ).w
    expect(w.find('button.up-approve').text()).toBe('仅本次批准')
    expect(w.find('button.up-allow-agent').text()).toBe('本智能体同档免问')
    expect(w.find('button.up-allow-forever').text()).toBe('此工具永久免问同档')
    expect(w.find('button.up-allow-forever').attributes('disabled')).toBeUndefined()
    expect(w.find('button.up-reject').exists()).toBe(true)
  })

  it('严格按 scope 显示：未列 agent 不显示，未知词不猜成长期范围，once 不依赖列出', () => {
    const w = mountWithPorts(
      confirmTree('high', ['permanent', 'future_scope'], { sandbox_adr: '@vfs/sandbox/strict', revision: 2 }),
    ).w
    expect(w.find('button.up-approve').exists()).toBe(true)
    expect(w.find('button.up-allow-agent').exists()).toBe(false)
    expect(w.find('button.up-allow-forever').exists()).toBe(true)
    expect(w.findAll('.up-confirm-btns button')).toHaveLength(3)

    const onceOnly = mountWithPorts(confirmTree('high', ['once'])).w
    expect(onceOnly.find('button.up-approve').exists()).toBe(true)
    expect(onceOnly.find('button.up-allow-agent').exists()).toBe(false)
    expect(onceOnly.find('button.up-allow-forever').exists()).toBe(false)

    const unknownOnly = mountWithPorts(confirmTree('high', ['future_scope'])).w
    expect(unknownOnly.find('button.up-approve').exists()).toBe(true)
    expect(unknownOnly.find('button.up-allow-agent').exists()).toBe(false)
    expect(unknownOnly.find('button.up-allow-forever').exists()).toBe(false)
  })

  it('没有风险档时 once 仍可用，两档长期放行都不出现', () => {
    const bare = mountWithPorts(
      confirmTree(undefined, ['once', 'agent', 'permanent'], { sandbox_adr: '@vfs/sandbox/strict', revision: 0 }),
    ).w
    expect(bare.find('button.up-allow-agent').exists()).toBe(false)
    expect(bare.find('button.up-allow-forever').exists()).toBe(false)
    expect(bare.find('button.up-approve').exists()).toBe(true)
    expect(bare.find('button.up-reject').exists()).toBe(true)
  })

  it('展示沙箱给出的审批原因，且不自行推算或展示畸形值', () => {
    const reason = '本次风险为 high，高于当前沙箱「默认」的自动放行上限 medium'
    const w = mountWithPorts(confirmTree('high', ['once'], undefined, reason)).w
    expect(w.find('.up-approval-reason').text()).toBe(reason)
    const malformed = mountWithPorts(confirmTree('high', ['once'], undefined, { text: reason })).w
    expect(malformed.find('.up-approval-reason').exists()).toBe(false)
  })

  it('「本智能体放行」= 先抬到这一档，再批准本次', async () => {
    const { w, calls, resumed, allowed } = mountWithPorts(confirmTree('high', ['agent']))

    await w.find('button.up-allow-agent').trigger('click')
    await flushPromises()

    expect(allowed).toEqual(['high'])
    expect(resumed.map((p) => p.action)).toEqual(['approve'])
    expect(calls).toEqual(['allow:high', 'resume:approve'])
    // 恢复锚点仍是父骨架（批准打在工具调用上，不是 interactive 节点自己）
    expect(resumed[0].targetId).toBe('tc1')
  })

  it('「永久放行」= 先用当前卡 sandbox_adr 写 sandbox 档案，再批准本次', async () => {
    const { w, calls, resumed, granted } = mountWithPorts(
      confirmTree('high', ['permanent'], { sandbox_adr: '@vfs/sandbox/strict', revision: 0 }),
    )

    await w.find('button.up-allow-forever').trigger('click')
    await flushPromises()

    expect(granted).toEqual(['@vfs/sandbox/strict:shell:high'])
    expect(resumed.map((p) => p.action)).toEqual(['approve'])
    expect(calls).toEqual(['grant:@vfs/sandbox/strict:shell:high', 'resume:approve'])
    expect(resumed[0].targetId).toBe('tc1')
  })

  it('永久放行只使用卡内档案：前端当前智能体选择不能替代或改写 sandbox_adr', async () => {
    const { w, granted } = mountWithPorts(
      confirmTree('high', ['permanent'], { sandbox_adr: '@vfs/sandbox/custom', revision: 7 }),
    )

    await w.find('button.up-allow-forever').trigger('click')
    await flushPromises()

    expect(granted).toEqual(['@vfs/sandbox/custom:shell:high'])
    expect(granted[0]).not.toContain('default')
  })

  it('缺少 policy 时永久放行禁用且给出可恢复提示，不写授权也不静默批准本次', async () => {
    const { w, calls, resumed, granted } = mountWithPorts(confirmTree('high', ['permanent']))
    const button = w.find('button.up-allow-forever')
    expect(button.attributes('disabled')).toBeDefined()
    expect(w.find('.up-hint').text()).toContain('沙箱档案绑定')
    expect(w.find('.up-hint').text()).toContain('刷新审批卡')
    expect(w.find('.up-hint').text()).toContain('重新发起工具调用')

    await button.trigger('click')
    await flushPromises()
    expect(granted).toEqual([])
    expect(resumed).toEqual([])
    expect(calls).toEqual([])
    // 同卡的一次批准仍然可用，不会被长期授权绑定问题连带禁用。
    expect(w.find('button.up-approve').attributes('disabled')).toBeUndefined()
  })

  it.each([
    ['空 sandbox_adr', { sandbox_adr: '   ', revision: 0 }],
    ['缺少 revision', { sandbox_adr: '@vfs/sandbox/strict' }],
    ['字符串 revision', { sandbox_adr: '@vfs/sandbox/strict', revision: '0' }],
    ['负 revision', { sandbox_adr: '@vfs/sandbox/strict', revision: -1 }],
    ['非整数 revision', { sandbox_adr: '@vfs/sandbox/strict', revision: 1.5 }],
    ['null policy', null],
  ])('无效 policy（%s）同样阻止永久授权', async (_label, policy) => {
    const { w, calls, resumed, granted } = mountWithPorts(
      confirmTree('high', ['permanent'], policy),
    )
    expect(w.find('button.up-allow-forever').attributes('disabled')).toBeDefined()
    await w.find('button.up-allow-forever').trigger('click')
    await flushPromises()
    expect(granted).toEqual([])
    expect(resumed).toEqual([])
    expect(calls).toEqual([])
  })

  it('「批准执行」不顺手抬阈值或写授权：三笔事实各走各的入口', async () => {
    const { w, calls, allowed, granted } = mountWithPorts(confirmTree('high'))

    await w.find('button.up-approve').trigger('click')
    await flushPromises()

    expect(allowed).toEqual([])
    expect(granted).toEqual([])
    expect(calls).toEqual(['resume:approve'])
  })

  it('抬阈值失败仍批准本次：一次写失败不该把用户挡在门外', async () => {
    const resumed: ResumePayload[] = []
    const w = mount(MessageNode, {
      props: { node: confirmTree('high', ['agent']) },
      global: {
        provide: {
          [RESUME_KEY]: (p: ResumePayload) => resumed.push(p),
          [ALLOW_FOR_AGENT_KEY]: async () => {
            throw new Error('boom')
          },
        },
      },
    })

    await w.find('button.up-allow-agent').trigger('click')
    await flushPromises()

    expect(resumed.map((p) => p.action)).toEqual(['approve'])
  })

  it('写授权失败仍批准本次：同一纪律，永久放行不是批准的闸门', async () => {
    const resumed: ResumePayload[] = []
    const w = mount(MessageNode, {
      props: {
        node: confirmTree('high', ['permanent'], { sandbox_adr: '@vfs/sandbox/strict', revision: 0 }),
      },
      global: {
        provide: {
          [RESUME_KEY]: (p: ResumePayload) => resumed.push(p),
          [ALLOW_FOREVER_KEY]: async () => {
            throw new Error('boom')
          },
        },
      },
    })

    await w.find('button.up-allow-forever').trigger('click')
    await flushPromises()

    expect(resumed.map((p) => p.action)).toEqual(['approve'])
  })
})

/**
 * 审批卡的「管多久」与提问的「选没选」——两张卡此前都缺一句必要的话。
 */
describe('MessageNode：交互卡的后果说明与作答校验', () => {
  it('确认卡写明可见范围各自的作用域（永久放行按沙箱档案跨智能体）', () => {
    const w = mountNode(
      msg({
        id: 'up1',
        type: 'interaction',
        status: 'waiting_user_action',
        parent_id: 'tc1',
        meta: {
          prompt: {
            kind: 'confirm',
            tool_name: 'shell',
            risk_level: 'high',
            description: '删除文件',
            approval_scopes: ['once', 'agent', 'permanent'],
            policy: { sandbox_adr: '@vfs/sandbox/strict', revision: 0 },
          },
        },
      }),
    )
    const hint = w.find('.up-scope-hint')
    expect(hint.exists()).toBe(true)
    expect(hint.text()).toContain('本智能体')
    expect(hint.text()).toContain('沙箱档案')
    expect(hint.text()).toContain('跨智能体')
  })

  it('没有风险档时仍说明「只对这一次生效」，但不提两档放行', () => {
    const w = mountNode(
      msg({
        id: 'up1',
        type: 'interaction',
        status: 'waiting_user_action',
        parent_id: 'tc1',
        meta: { prompt: { kind: 'confirm', tool_name: 'shell' } },
      }),
    )
    const hint = w.find('.up-scope-hint')
    expect(hint.text()).toContain('这一次')
    expect(hint.text()).not.toContain('永久放行')
  })

  it('提问未作答时提交键禁用并给出还剩几个问题', async () => {
    const resume = vi.fn()
    const w = mount(MessageNode, {
      props: {
        node: msg({
          id: 'up2',
          type: 'interaction',
          status: 'waiting_user_action',
          parent_id: 'tc1',
          meta: {
            prompt: {
              kind: 'question',
              questions: [
                { id: 'q1', question: '选一个', options: [{ label: 'A' }, { label: 'B' }] },
              ],
            },
          },
        }),
      },
      global: { provide: { [RESUME_KEY]: resume } },
    })

    expect(w.find('.up-submit').attributes('disabled')).toBeDefined()
    expect(w.find('.up-hint').text()).toContain('1 个问题未作答')
    await w.find('.up-submit').trigger('click')
    expect(resume).not.toHaveBeenCalled()

    await w.find('input[type="radio"]').setValue(true)
    expect(w.find('.up-submit').attributes('disabled')).toBeUndefined()

    await w.find('.up-submit').trigger('click')
    expect(resume).toHaveBeenCalledTimes(1)
    expect(resume.mock.calls[0][0].answer.answers[0].selected).toEqual(['A'])
  })
})
