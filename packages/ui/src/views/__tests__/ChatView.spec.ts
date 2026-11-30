// @vitest-environment happy-dom
import { beforeEach, afterEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'

const hoisted = vi.hoisted(() => ({
  route: { params: { room: 'r1' as string | undefined } },
  push: vi.fn(),
  readVdfs: vi.fn(),
  runVdfsAction: vi.fn(),
  writeVdfs: vi.fn(),
  subscribeVdfsChanged: vi.fn(),
  unsubscribe: vi.fn(),
  showToast: vi.fn(),
  changeHandler: null as null | ((change: { path: string }) => void),
  resyncHandler: null as null | (() => void),
}))

vi.mock('vue-router', () => ({
  useRoute: () => hoisted.route,
  useRouter: () => ({ push: hoisted.push }),
}))
vi.mock('@/services/vdfs', () => ({
  readVdfs: hoisted.readVdfs,
  runVdfsAction: hoisted.runVdfsAction,
  writeVdfs: hoisted.writeVdfs,
  arrayBufferToBase64: () => 'YQ==',
}))
vi.mock('@/services/eventBus', () => ({
  subscribeVdfsChanged: hoisted.subscribeVdfsChanged,
}))
vi.mock('@/composables/useToast', () => ({
  useToast: () => ({ showToast: hoisted.showToast }),
}))

import ChatView from '../ChatView.vue'
import { setVdfsRoot } from '@/schemas/vdfsRoot'

const principal = { id: 'p1', title: '参与者一', avatar_ref: '@vfs/profile/p1/avatar.png' }
const otherPrincipal = { id: 'p2', title: '参与者二' }
const participant = {
  principal,
  source_plugin: 'generic',
  description: '成员说明',
  detail_ref: '@vfs/profile/p1/detail',
  membership: { auto_join: false, required: false, removable: true },
}
const indexWire = {
  rooms: [{ id: 'r1', title: '房间一', created_at: 1700000000, created_by: 'p1', message_count: 2, last_seq: 2 }],
  participants: [participant, { ...participant, principal: otherPrincipal, detail_ref: '@vfs/profile/p2/detail' }],
}
const roomWire = {
  room: { id: 'r1', title: '房间一', created_at: 1700000000, created_by: 'p1' },
  members: [{
    ...participant,
    auto_join: false,
    required: false,
    removable: true,
    progress: { status: 'working', text: '处理中', updated_at: 1700000001, detail_ref: '@vfs/progress/p1' },
  }],
  messages: [
    { id: 'm2', seq: 2, principal: otherPrincipal, text: '第二条', created_at: 1700000002 },
    { id: 'm1', seq: 1, principal, text: '第一条', created_at: 1700000001 },
  ],
}
const textContent = (value: unknown) => ({ text: JSON.stringify(value), binary: false, size: 1 })

let wrapper: VueWrapper | null = null

async function bench() {
  wrapper = mount(ChatView)
  await flushPromises()
  return wrapper
}

beforeEach(() => {
  setVdfsRoot('@vfs')
  hoisted.route.params.room = 'r1'
  hoisted.push.mockReset()
  hoisted.showToast.mockReset()
  hoisted.unsubscribe.mockReset()
  hoisted.changeHandler = null
  hoisted.resyncHandler = null
  hoisted.subscribeVdfsChanged.mockReset()
  hoisted.subscribeVdfsChanged.mockImplementation((_scope, change, resync) => {
    hoisted.changeHandler = change
    hoisted.resyncHandler = resync
    return hoisted.unsubscribe
  })
  hoisted.readVdfs.mockReset()
  hoisted.readVdfs.mockImplementation(async (_reason: string, path: string) => {
    if (path === '@vfs/chat/room.json') return textContent(indexWire)
    if (path === '@vfs/chat/r1/room.json') return textContent(roomWire)
    if (path === '@vfs/profile/me/profile.json') return textContent({ name: '我', bio: '签名' })
    if (path === '@vfs/profile/p1/avatar.png') return { b64: 'YQ==', mime: 'image/png', binary: true, size: 1 }
    return null
  })
  hoisted.runVdfsAction.mockReset()
  hoisted.runVdfsAction.mockResolvedValue({ ok: true, action: 'send', message: '' })
  hoisted.writeVdfs.mockReset()
  hoisted.writeVdfs.mockResolvedValue({ created: false })
})

afterEach(() => {
  wrapper?.unmount()
  wrapper = null
})

describe('ChatView 快照与呈现', () => {
  it('读取固定 VDFS 路径，消息按 seq 排序并显示成员进度', async () => {
    const w = await bench()
    expect(hoisted.readVdfs).toHaveBeenCalledWith(expect.anything(), '@vfs/chat/room.json')
    expect(hoisted.readVdfs).toHaveBeenCalledWith(expect.anything(), '@vfs/chat/r1/room.json')
    expect(w.findAll('.message-text').map((node) => node.text())).toEqual(['第一条', '第二条'])
    expect(w.get('.member-progress').text()).toContain('working')
    expect(w.get('.member-progress').text()).toContain('处理中')
    expect(w.get('.profile-card').text()).toContain('我')
    expect(hoisted.readVdfs).toHaveBeenCalledWith(expect.anything(), '@vfs/profile/p1/avatar.png')
    expect(w.get('.message .chat-avatar img').attributes('src')).toBe('data:image/png;base64,YQ==')
  })

  it('长消息默认折叠，可展开和收起', async () => {
    const longText = '长内容'.repeat(201)
    hoisted.readVdfs.mockImplementation(async (_reason: string, path: string) => {
      if (path === '@vfs/chat/room.json') return textContent(indexWire)
      if (path === '@vfs/chat/r1/room.json') return textContent({
        ...roomWire,
        messages: [{ id: 'long', seq: 1, principal, text: longText, created_at: 1700000001 }],
      })
      return null
    })
    const w = await bench()
    expect(w.get('.message-text').text()).toContain('…')
    await w.get('.message-main .text-button').trigger('click')
    expect(w.get('.message-text').text()).toBe(longText)
    await w.get('.message-main .text-button').trigger('click')
    expect(w.get('.message-text').text()).toContain('…')
  })

  it('成员列表可收拢和展开', async () => {
    const w = await bench()
    expect(w.find('.members-pane').exists()).toBe(true)
    await w.get('.chat-header .icon-btn').trigger('click')
    expect(w.find('.members-pane').exists()).toBe(false)
    await w.get('.chat-header .icon-btn').trigger('click')
    expect(w.find('.members-pane').exists()).toBe(true)
  })

  it('成员详情优先 progress.detail_ref，并以父目录 + select 打开', async () => {
    const w = await bench()
    await w.get('.member-open').trigger('click')
    expect(hoisted.push).toHaveBeenCalledWith({
      path: '/vdfs/progress',
      query: { select: 'p1' },
    })
  })

  it('progress 无详情时回退 member.detail_ref，不拼 session/agent 路径', async () => {
    hoisted.readVdfs.mockImplementation(async (_reason: string, path: string) => {
      if (path === '@vfs/chat/room.json') return textContent(indexWire)
      if (path === '@vfs/chat/r1/room.json') return textContent({
        ...roomWire,
        members: [{ ...roomWire.members[0], progress: { ...roomWire.members[0].progress, detail_ref: null } }],
      })
      return null
    })
    const w = await bench()
    await w.get('.member-open').trigger('click')
    expect(hoisted.push).toHaveBeenCalledWith({
      path: '/vdfs/profile/p1',
      query: { select: 'detail' },
    })
  })

  it('订阅房间根，变更后刷新快照，卸载时取消订阅', async () => {
    const w = await bench()
    expect(hoisted.subscribeVdfsChanged).toHaveBeenCalledWith(
      { prefix: '@vfs/chat' },
      expect.any(Function),
      expect.any(Function),
    )
    const before = hoisted.readVdfs.mock.calls.filter((call) => call[1] === '@vfs/chat/r1/room.json').length
    hoisted.changeHandler?.({ path: '@vfs/chat/r1/room.json' })
    await vi.waitFor(() => {
      expect(hoisted.readVdfs.mock.calls.filter((call) => call[1] === '@vfs/chat/r1/room.json').length).toBeGreaterThan(before)
    })
    w.unmount()
    wrapper = null
    expect(hoisted.unsubscribe).toHaveBeenCalledTimes(1)
  })
})

describe('ChatView 动作', () => {
  it('send 在房间路径发送文本，成功后清空草稿', async () => {
    const w = await bench()
    await w.get('.composer textarea').setValue('  hello  ')
    await w.get('.composer').trigger('submit')
    await flushPromises()
    expect(hoisted.runVdfsAction).toHaveBeenCalledWith('@vfs/chat/r1', 'send', { text: 'hello' })
    expect((w.get('.composer textarea').element as HTMLTextAreaElement).value).toBe('')
  })

  it('动作失败保留草稿并通过 Toast 报错', async () => {
    hoisted.runVdfsAction.mockResolvedValue({ ok: false, action: 'send', message: '发送失败' })
    const w = await bench()
    await w.get('.composer textarea').setValue('保留我')
    await w.get('.composer').trigger('submit')
    await flushPromises()
    expect((w.get('.composer textarea').element as HTMLTextAreaElement).value).toBe('保留我')
    expect(hoisted.showToast).toHaveBeenCalledWith('error', '发送失败')
  })

  it('create 对话框只有标题和 participants，勾选结果原样提交', async () => {
    hoisted.route.params.room = undefined
    const w = await bench()
    await w.get('.chat-header .primary-button').trigger('click')
    const dialog = w.get('.create-room')
    expect(dialog.text()).toContain('标题')
    expect(dialog.text()).toContain('参与者')
    expect(dialog.text()).not.toMatch(/工作区|模型|沙箱|心跳|风险/)
    await dialog.get('input[aria-label="房间标题"]').setValue('新房间')
    await dialog.get('input[type="checkbox"]').setValue(true)
    await dialog.get('form').trigger('submit')
    await flushPromises()
    expect(hoisted.runVdfsAction).toHaveBeenCalledWith('@vfs/chat', 'create', {
      title: '新房间',
      members: ['p1'],
    })
    expect(w.find('.create-room').exists()).toBe(false)
  })

  it('保存我的资料使用固定 VDFS 地址', async () => {
    const w = await bench()
    await w.get('.profile-heading .text-button').trigger('click')
    const dialog = w.get('.profile-dialog')
    await dialog.get('input[aria-label="我的名称"]').setValue('新名字')
    await dialog.get('textarea[aria-label="我的介绍"]').setValue('新介绍')
    await dialog.get('form').trigger('submit')
    await flushPromises()
    expect(hoisted.writeVdfs).toHaveBeenCalledWith('@vfs/profile/me/profile.json', JSON.stringify({ name: '新名字', bio: '新介绍' }))
    expect(w.find('.profile-dialog').exists()).toBe(false)
  })

  it('update 在房间路径更新标题', async () => {
    const w = await bench()
    const rename = w.findAll('.chat-heading .text-button').find((button) => button.text() === '重命名')!
    await rename.trigger('click')
    await w.get('input[aria-label="房间标题"]').setValue('新标题')
    await w.get('.rename-form').trigger('submit')
    await flushPromises()
    expect(hoisted.runVdfsAction).toHaveBeenCalledWith('@vfs/chat/r1', 'update', { title: '新标题' })
  })

  it('join 使用 principal_id；leave 需确认后执行', async () => {
    const w = await bench()
    await w.get('.joinable .member-action').trigger('click')
    await flushPromises()
    expect(hoisted.runVdfsAction).toHaveBeenCalledWith('@vfs/chat/r1', 'join', { principal_id: 'p2' })

    await w.get('.member:not(.joinable) .member-action').trigger('click')
    expect(w.find('.confirm-dialog').exists()).toBe(true)
    await w.get('.confirm-btn.primary').trigger('click')
    await flushPromises()
    expect(hoisted.runVdfsAction).toHaveBeenCalledWith('@vfs/chat/r1', 'leave', { principal_id: 'p1' })
  })
})
