// @vitest-environment happy-dom
/**
 * RoomChatPanel —— 群聊工作区（`ext = room` 渲染器的呈现主体）
 *
 * 这里钉住的是「与智能体面板同构」的那几条行为约定：一次读全、变更即重读、
 * 发送失败保留草稿、只读不给输入面、动作只上抛 `(id, payload)`。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'

const hoisted = vi.hoisted(() => ({
  readAdr: vi.fn(),
  postToRoom: vi.fn(),
  joinRoom: vi.fn(),
  leaveRoom: vi.fn(),
  updateRoom: vi.fn(),
  subscribeAdrChanged: vi.fn(),
  unsubscribe: vi.fn(),
  showToast: vi.fn(),
  changeHandler: null as null | (() => void),
  resyncHandler: null as null | (() => void),
}))

vi.mock('@/services/adr', () => ({
  readAdr: hoisted.readAdr,
}))
vi.mock('@/services/chatActions', () => ({
  postToRoom: hoisted.postToRoom,
  joinRoom: hoisted.joinRoom,
  leaveRoom: hoisted.leaveRoom,
  updateRoom: hoisted.updateRoom,
}))
vi.mock('@/services/eventBus', () => ({ subscribeAdrChanged: hoisted.subscribeAdrChanged }))
vi.mock('@/composables/useToast', () => ({
  useToast: () => ({ showToast: hoisted.showToast }),
}))

import RoomChatPanel from '../RoomChatPanel.vue'
import ChatInputArea from '../ChatInputArea.vue'
import type { AdrItem } from '@/schemas/adr'

const PERSON_LOCAL = '@vfs/person/local'
const AGENT_ASSISTANT = '@vfs/agent/assistant'
const AGENT_REVIEWER = '@vfs/agent/reviewer'
const author = { principal_adr: PERSON_LOCAL, title: '我', avatar_ref: null }
const other = { principal_adr: AGENT_ASSISTANT, title: '助手' }

const workspace = {
  room: {
    room_adr: '@vfs/chat/r1',
    title: '房间一',
    created_at: 1700000000000,
    created_by_principal_adr: PERSON_LOCAL,
  },
  // 「我是谁」由后端给：界面据此把消息分到左右两侧（不按名字猜、不假设第一个成员）
  self_principal_adr: PERSON_LOCAL,
  members: [
    {
      adr: '@vfs/chat/r1/members/me',
      principal: author,
      source_plugin: 'profile',
      description: '我',
      detail_ref: '',
      auto_join: true,
      required: true,
      removable: false,
    },
    {
      adr: '@vfs/chat/r1/members/assistant',
      principal: other,
      source_plugin: 'agent',
      description: '默认协同智能体',
      detail_ref: '',
      auto_join: false,
      required: false,
      removable: true,
    },
  ],
  // 载荷顺序 = 后端口径（`seq` 升序）；面板不重排，所以夹具必须按真实形状给
  messages: [
    { id: 'm1', seq: 1, principal: author, text: '第一条', created_at: 1700000001000 },
    { id: 'm2', seq: 2, principal: other, text: '第二条', created_at: 1700000002000 },
  ],
  // `participants` = **可加入**的候选：后端已排除成员（me 不在里面），前端不再做差集
  participants: [
    { principal: { principal_adr: AGENT_REVIEWER, title: '评审员' }, source_plugin: 'agent', description: '代码评审', detail_ref: '', membership: { auto_join: false, required: false, removable: true } },
  ],
}

const roomItem = {
  path: '@vfs/chat/r1',
  name: 'r1',
  title: '房间一',
  kind: 'file',
  status: '',
  access: 'rw',
  ext: 'room',
} as unknown as AdrItem

let wrapper: VueWrapper | null = null

async function bench(props: Record<string, unknown> = {}) {
  wrapper = mount(RoomChatPanel, { props: { node: roomItem, ...props } })
  await flushPromises()
  return wrapper
}

beforeEach(() => {
  hoisted.changeHandler = null
  hoisted.resyncHandler = null
  hoisted.unsubscribe.mockReset()
  hoisted.subscribeAdrChanged.mockReset()
  hoisted.subscribeAdrChanged.mockImplementation((_scope, change, resync) => {
    hoisted.changeHandler = change
    hoisted.resyncHandler = resync
    return hoisted.unsubscribe
  })
  hoisted.readAdr.mockReset()
  hoisted.readAdr.mockImplementation(async (_reason: string, path: string) =>
    path === '@vfs/chat/r1'
      ? { text: JSON.stringify(workspace), binary: false, size: 1 }
      : null,
  )
  for (const fn of [hoisted.postToRoom, hoisted.joinRoom, hoisted.leaveRoom, hoisted.updateRoom]) {
    fn.mockReset()
    fn.mockResolvedValue(undefined)
  }
  hoisted.showToast.mockReset()
})

afterEach(() => {
  wrapper?.unmount()
  wrapper = null
})

describe('RoomChatPanel 读取与呈现', () => {
  it('按房间地址读一次（一份载荷铺满面板），消息按 seq 排序', async () => {
    const w = await bench()
    expect(hoisted.readAdr).toHaveBeenCalledWith(expect.anything(), '@vfs/chat/r1')
    expect(w.findAll('.message-text').map((node) => node.text())).toEqual(['第一条', '第二条'])
    expect(w.get('.room-name').text()).toBe('房间一')
    expect(w.get('.room-members').text()).toBe('2 位成员')
  })

  it('自己发的靠右、别人发的靠左（判据是后端给的 self_principal_adr）', async () => {
    const w = await bench()
    const articles = w.findAll('.message')
    expect(articles).toHaveLength(2)
    // 第一条是 me 发的：右对齐、且不重复写名字（头像与位置已经说明了）
    expect(articles[0].classes()).toContain('is-self')
    expect(articles[0].find('.message-meta .message-sender').exists()).toBe(false)
    // 第二条是别人：左对齐、带弱化的来源名（小字灰色，不是粗体标题）
    expect(articles[1].classes()).not.toContain('is-self')
    expect(articles[1].get('.message-meta .message-sender').text()).toBe('助手')
  })

  it('引用与 @ 在消息气泡里可见，且 @ 用成员展示名', async () => {
    hoisted.readAdr.mockResolvedValue({
      text: JSON.stringify({
        ...workspace,
        messages: [
          workspace.messages[0],
          {
            ...workspace.messages[1],
            quote: 'm1',
            mentions: [PERSON_LOCAL, AGENT_ASSISTANT],
          },
        ],
      }),
      binary: false,
      size: 1,
    })
    const w = await bench()
    const second = w.findAll('.message')[1]
    expect(second.get('.message-reply-label').text()).toBe('引用')
    expect(second.get('.message-reply-text').text()).toContain('我：第一条')
    expect(second.findAll('.message-mention').map((node) => node.text())).toEqual([
      '@我',
      '@助手',
    ])
  })

  it('只有自己一个成员时，空态给出邀请入口而不是「先打个招呼」', async () => {
    hoisted.readAdr.mockResolvedValue({
      text: JSON.stringify({ ...workspace, members: [workspace.members[0]], messages: [] }),
      binary: false,
      size: 1,
    })
    const w = await bench()
    expect(w.get('.empty-chat').text()).toContain('邀请一个智能体')
    await w.get('.empty-chat-btn').trigger('click')
    expect(w.find('.members-drawer').exists()).toBe(true)
  })

  it('self_principal_adr 为空时显示加载失败，不把消息静默归到错误一侧', async () => {
    hoisted.readAdr.mockResolvedValue({
      text: JSON.stringify({ ...workspace, self_principal_adr: '' }),
      binary: false,
      size: 1,
    })
    const w = await bench()
    expect(w.get('.load-error-title').text()).toBe('加载群聊失败')
    expect(w.get('.load-error-desc').text()).toContain('self_principal_adr 不能为空')
    expect(w.findAll('.message')).toHaveLength(0)
  })

  it('订阅房间地址的变更：别处来的新消息不必刷新页面', async () => {
    const w = await bench()
    expect(hoisted.subscribeAdrChanged).toHaveBeenCalledWith(
      { prefix: '@vfs/chat/r1' },
      expect.any(Function),
      expect.any(Function),
    )
    const next = {
      ...workspace,
      messages: [
        ...workspace.messages,
        { id: 'm3', seq: 3, principal: other, text: '第三条', created_at: 1700000003000 },
      ],
    }
    hoisted.readAdr.mockResolvedValue({ text: JSON.stringify(next), binary: false, size: 1 })
    hoisted.changeHandler?.()
    // 变更不会立刻重读：面板把短时间内到达的多条变更合并成一次读（防抖 60ms），
    // 等过这段时间再断言，否则测的是「还没读」。
    await new Promise((resolve) => setTimeout(resolve, 90))
    await flushPromises()
    expect(w.findAll('.message-text').map((node) => node.text())).toEqual([
      '第一条',
      '第二条',
      '第三条',
    ])
  })

  it('读取失败给出原因与重试，而不是空房间', async () => {
    hoisted.readAdr.mockResolvedValue(null)
    const w = await bench()
    expect(w.get('.load-error-title').text()).toBe('加载群聊失败')
    hoisted.readAdr.mockImplementation(async () => ({
      text: JSON.stringify(workspace),
      binary: false,
      size: 1,
    }))
    await w.get('.load-error-btn').trigger('click')
    await flushPromises()
    expect(w.find('.load-error').exists()).toBe(false)
    expect(w.findAll('.message-text')).toHaveLength(2)
  })
})

describe('RoomChatPanel 发送', () => {
  it('发送走房间地址的 send 动作，成功后清空草稿并重读', async () => {
    const w = await bench()
    const input = w.get('textarea')
    await input.setValue('大家好')
    await w.get('textarea').trigger('keydown', { key: 'Enter' })
    await flushPromises()

    expect(hoisted.postToRoom).toHaveBeenCalledWith('@vfs/chat/r1', {
      text: '大家好',
      images: [],
    })
    expect((w.get('textarea').element as HTMLTextAreaElement).value).toBe('')
    expect(hoisted.readAdr).toHaveBeenCalledTimes(2)
  })

  it('不引用消息也能直接从输入区 @ 成员', async () => {
    const w = await bench()
    await w.get('.composer-mention').trigger('click')
    expect(w.find('.mention-option').exists()).toBe(true)
    await w.get('.mention-option').trigger('click')
    await w.get('textarea').setValue('请看一下')
    await w.get('textarea').trigger('keydown', { key: 'Enter' })
    await flushPromises()

    expect(hoisted.postToRoom).toHaveBeenCalledWith('@vfs/chat/r1', {
      text: '请看一下',
      images: [],
      mentions: [AGENT_ASSISTANT],
    })
  })

  it('引用消息与 @ 成员是独立字段，不被当成正文里的约定', async () => {
    const w = await bench()
    // 引用第二条消息（助手发的）
    await w.findAll('.message')[1].get('.message-reply-btn').trigger('click')
    expect(w.get('.context-label').text()).toBe('引用')
    expect(w.get('.context-text').text()).toContain('助手：第二条')
    // @ 助手
    await w.get('.mention-trigger').trigger('click')
    await w.get('.mention-option').trigger('click')
    await w.get('textarea').setValue('收到')
    await w.get('textarea').trigger('keydown', { key: 'Enter' })
    await flushPromises()

    expect(hoisted.postToRoom).toHaveBeenCalledWith('@vfs/chat/r1', {
      text: '收到',
      images: [],
      quote: 'm2',
      mentions: [AGENT_ASSISTANT],
    })
    // 发送成功即清空指向草稿，不会误带到下一条消息
    expect(w.find('.composer-context').exists()).toBe(false)
  })

  it('只带图片时也能保留引用与 @ 的指向', async () => {
    const w = await bench()
    await w.findAll('.message')[1].get('.message-reply-btn').trigger('click')
    await w.get('.mention-trigger').trigger('click')
    await w.get('.mention-option').trigger('click')
    w.findComponent(ChatInputArea).vm.$emit('update:attachedImages', [
      { base64: 'QUJD', mimeType: 'image/png', fileName: '猫.png' },
    ])
    await flushPromises()
    w.findComponent(ChatInputArea).vm.$emit('submit')
    await flushPromises()
    expect(hoisted.postToRoom).toHaveBeenCalledWith('@vfs/chat/r1', {
      text: '',
      images: [{ mime: 'image/png', b64: 'QUJD', name: '猫.png' }],
      quote: 'm2',
      mentions: [AGENT_ASSISTANT],
    })
  })

  it('发送图片：与智能体同一个输入区，图片随 send 一起走', async () => {
    const w = await bench()
    // 真实路径是选择 / 粘贴文件；这里直接把附件交给输入区的 model（面板对它的
    // 绑定就是 `v-model:attached-images`）。
    w.findComponent(ChatInputArea).vm.$emit('update:attachedImages', [
      { base64: 'QUJD', mimeType: 'image/png', fileName: '猫.png' },
    ])
    await w.get('textarea').setValue('看这张')
    await w.get('textarea').trigger('keydown', { key: 'Enter' })
    await flushPromises()

    expect(hoisted.postToRoom).toHaveBeenCalledWith('@vfs/chat/r1', {
      text: '看这张',
      images: [{ mime: 'image/png', b64: 'QUJD', name: '猫.png' }],
    })
  })

  it('只有图片没有文字也是合法消息', async () => {
    const w = await bench()
    w.findComponent(ChatInputArea).vm.$emit('update:attachedImages', [
      { base64: 'QUJD', mimeType: 'image/png', fileName: '猫.png' },
    ])
    await flushPromises()
    // 直接走提交（输入区在 Enter 时 emit submit）
    w.findComponent(ChatInputArea).vm.$emit('submit')
    await flushPromises()
    expect(hoisted.postToRoom).toHaveBeenCalledWith('@vfs/chat/r1', {
      text: '',
      images: [{ mime: 'image/png', b64: 'QUJD', name: '猫.png' }],
    })
  })

  it('图片字节按引用读一次，缓存成 data URL', async () => {
    const withImage = {
      ...workspace,
      messages: [
        {
          id: 'm1',
          seq: 1,
          principal: author,
          text: '',
          created_at: 1700000001000,
          images: [
            { path: 'attachments/00000000000000000001-0.png', mime: 'image/png', name: '猫.png', size: 3 },
          ],
        },
      ],
    }
    hoisted.readAdr.mockImplementation(async (_reason: string, path: string) => {
      if (path === '@vfs/chat/r1') {
        return { text: JSON.stringify(withImage), binary: false, size: 1 }
      }
      if (path === '@vfs/chat/r1/attachments/00000000000000000001-0.png') {
        return { b64: 'QUJD', binary: true, size: 3, mime: 'image/png' }
      }
      return null
    })
    const w = await bench()
    await flushPromises()

    const image = w.get('.message-image')
    expect(image.attributes('src')).toBe('data:image/png;base64,QUJD')
    expect(image.attributes('alt')).toBe('猫.png')
    // 同一张图只读一次（重读工作区换的是引用对象，不是同一张图）
    expect(
      hoisted.readAdr.mock.calls.filter((call) => String(call[1]).includes('/attachments/')),
    ).toHaveLength(1)
  })

  it('发送失败保留草稿：不能让用户重打一遍', async () => {
    hoisted.postToRoom.mockRejectedValue(new Error('你不是房间成员'))
    const w = await bench()
    await w.get('textarea').setValue('这条发不出去')
    await w.get('textarea').trigger('keydown', { key: 'Enter' })
    await flushPromises()

    expect(hoisted.showToast).toHaveBeenCalledWith('error', '你不是房间成员')
    expect((w.get('textarea').element as HTMLTextAreaElement).value).toBe('这条发不出去')
  })
})

describe('RoomChatPanel 成员', () => {
  it('成员抽屉：列出成员与可加入候选，加入走 join 动作', async () => {
    const w = await bench()
    await w.get('.header-btn').trigger('click')
    expect(w.find('.members-drawer').exists()).toBe(true)
    expect(w.text()).toContain('助手')
    expect(w.text()).toContain('评审员')

    const join = w.findAll('.drawer-btn').find((btn) => btn.text() === '加入')
    await join!.trigger('click')
    await flushPromises()
    expect(hoisted.joinRoom).toHaveBeenCalledWith('@vfs/chat/r1', AGENT_REVIEWER)
  })

  it('可移除成员才有「移出」，且需二次确认', async () => {
    const w = await bench()
    await w.get('.header-btn').trigger('click')
    const leave = w.findAll('.drawer-btn').filter((btn) => btn.text() === '移出')
    // 固定成员（我）不给移出入口：后端恒拒绝，摆出来只是死路
    expect(leave).toHaveLength(1)

    await leave[0].trigger('click')
    await flushPromises()
    // 二次确认走 ConfirmDialog：确认键文案是「移出」，不是默认的「确认」
    const dialog = w.get('.confirm-dialog')
    expect(dialog.text()).toContain('移出成员')
    const confirm = dialog.get('.confirm-btn.primary')
    expect(confirm.text()).toBe('移出')
    await confirm.trigger('click')
    await flushPromises()
    expect(hoisted.leaveRoom).toHaveBeenCalledWith('@vfs/chat/r1/members/assistant')
  })
})

describe('RoomChatPanel 动作与只读', () => {
  it('动作区只上抛 (id, payload)：执行与后续动作不归渲染器管', async () => {
    const actions = [
      { id: 'open-container', label: '进入下一级', style: 'primary', payload: { kind: 'room' } },
    ]
    const w = await bench({ actions })
    const button = w.findAll('.header-actions button')[0]
    await button.trigger('click')
    expect(w.emitted('action')?.[0]).toEqual(['open-container', { kind: 'room' }])
  })

  it('只读房间：不给输入面，也不给加入 / 移出入口', async () => {
    const w = await bench({ readOnly: true })
    expect(w.find('textarea').exists()).toBe(false)
    expect(w.get('.composer-readonly').text()).toContain('只读')

    await w.get('.header-btn').trigger('click')
    expect(w.findAll('.drawer-btn').some((btn) => btn.text() === '加入')).toBe(false)
    expect(w.findAll('.drawer-btn').some((btn) => btn.text() === '移出')).toBe(false)
  })
})

describe('RoomChatPanel 重命名', () => {
  it('内联改名 = 房间的 update 动作', async () => {
    const w = await bench()
    await w.findAll('.header-btn')[1].trigger('click')
    const input = w.get('.rename-input')
    await input.setValue('改过的房间')
    await input.trigger('keydown', { key: 'Enter' })
    await flushPromises()

    expect(hoisted.updateRoom).toHaveBeenCalledWith('@vfs/chat/r1', '改过的房间')
  })

  it('名字没变就不打扰后端', async () => {
    const w = await bench()
    await w.findAll('.header-btn')[1].trigger('click')
    const input = w.get('.rename-input')
    await input.setValue('房间一')
    await input.trigger('keydown', { key: 'Enter' })
    await flushPromises()
    expect(hoisted.postToRoom).not.toHaveBeenCalled()
  })
})

describe('RoomChatPanel 长消息限高', () => {
  /** 布局指标只能量不能推：happy-dom 没有布局，这里直接钉 scrollHeight/clientHeight */
  function stubOverflow(el: Element, scrollHeight: number, clientHeight: number): void {
    Object.defineProperty(el, 'scrollHeight', { configurable: true, value: scrollHeight })
    Object.defineProperty(el, 'clientHeight', { configurable: true, value: clientHeight })
  }

  it('缺省钳行；量出溢出才出现展开按钮，点击展开 / 收起', async () => {
    const w = await bench()
    const text = w.get('[data-message-id="m1"] .message-text')
    expect(text.classes()).toContain('is-clamped')
    // 没有布局溢出事实时不打扰：短消息没有展开入口
    expect(w.find('[data-message-id="m1"] .message-clamp-btn').exists()).toBe(false)

    stubOverflow(text.element, 240, 100)
    window.dispatchEvent(new Event('resize'))
    await new Promise((resolve) => setTimeout(resolve, 150))

    const btn = w.get('[data-message-id="m1"] .message-clamp-btn')
    expect(btn.text()).toContain('展开')
    await btn.trigger('click')
    expect(text.classes()).not.toContain('is-clamped')
    expect(btn.text()).toContain('收起')
    await btn.trigger('click')
    expect(text.classes()).toContain('is-clamped')
    expect(btn.text()).toContain('展开')
  })

  it('没溢出的正文不是开关：点击不产生状态', async () => {
    const w = await bench()
    const text = w.get('[data-message-id="m2"] .message-text')
    expect(text.classes()).toContain('is-clamped')
    await text.trigger('click')
    expect(text.classes()).toContain('is-clamped')
    expect(w.find('[data-message-id="m2"] .message-clamp-btn').exists()).toBe(false)
  })
})
