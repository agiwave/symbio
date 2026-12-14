// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { defineComponent, h, reactive } from 'vue'

const hoisted = vi.hoisted(() => ({
  route: {
    params: { dir: 'model' as string | string[] },
    query: {} as Record<string, string>,
    fullPath: '/model',
    path: '/model',
    hash: '',
  },
  leaveGuard: vi.fn(),
  updateGuard: vi.fn(),
  workbenchConfirm: vi.fn(),
  push: vi.fn(),
  replace: vi.fn(),
  back: vi.fn(),
  refreshList: vi.fn(),
  openArgs: ['@vfs/agent/s1', 'definition', true] as [string, string?, boolean?],
}))

vi.mock('vue-router', () => ({
  useRoute: () => hoisted.route,
  useRouter: () => ({ push: hoisted.push, replace: hoisted.replace, back: hoisted.back }),
  onBeforeRouteLeave: (guard: () => unknown) => hoisted.leaveGuard.mockImplementation(guard),
  onBeforeRouteUpdate: (guard: () => unknown) => hoisted.updateGuard.mockImplementation(guard),
}))

vi.mock('@/components/adr/AdrWorkbench.vue', () => ({
  default: defineComponent({
    name: 'AdrWorkbench',
    props: {
      addr: { type: String, default: '' },
      select: { type: String, default: null },
    },
    setup(props, { expose, slots, emit }) {
      expose({ confirmRouteLeave: hoisted.workbenchConfirm })
      return () =>
        h('div', { class: 'workbench-stub' }, [
          // 绑定（绑哪个目录 + 选中哪一项）以属性落到 DOM，供用例断言
          h('span', { class: 'stub-bind', 'data-addr': props.addr, 'data-select': props.select ?? '' }),
          slots['rail-header']?.(),
          slots['detail-bar']?.(),
          h(
            'button',
            { class: 'emit-open', onClick: () => emit('open', ...hoisted.openArgs) },
            'open',
          ),
        ])
    },
  }),
}))

vi.mock('@/components/common/HomedirEntry.vue', () => ({
  default: defineComponent({ name: 'HomedirEntry', setup: () => () => h('div') }),
}))

vi.mock('@/stores/agents', () => ({
  useAgentsStore: () => ({ refreshList: hoisted.refreshList }),
}))

import AdrView from '../AdrView.vue'
import { setAdrRoot } from '@/schemas/adrRoot'

setAdrRoot('@vfs')

let wrapper: VueWrapper | null = null

beforeEach(() => {
  window.history.replaceState({}, '', '/model')
  hoisted.route = reactive({
    params: { dir: 'model' },
    query: {},
    fullPath: '/model',
    path: '/model',
    hash: '',
  })
  hoisted.leaveGuard.mockReset()
  hoisted.updateGuard.mockReset()
  hoisted.workbenchConfirm.mockReset()
  hoisted.workbenchConfirm.mockResolvedValue(true)
  hoisted.push.mockReset()
  hoisted.replace.mockReset()
  hoisted.back.mockReset()
  hoisted.refreshList.mockReset()
  hoisted.openArgs = ['@vfs/agent/s1', 'definition', true]
  document.querySelector('.detail-popup')?.remove()
  wrapper = mount(AdrView)
})

afterEach(() => {
  wrapper?.unmount()
  wrapper = null
})

describe('AdrView 未保存保护', () => {
  it('一级页提供可见命令入口并向外壳抛出打开请求', async () => {
    expect(wrapper!.find('.rail-command').attributes('aria-keyshortcuts')).toBe('Control+k Meta+k')
    await wrapper!.find('.rail-command').trigger('click')
    expect(wrapper!.emitted('open-command-palette')).toHaveLength(1)
  })

  it('离开路由组件时调用工作台确认', async () => {
    hoisted.workbenchConfirm.mockResolvedValue(false)

    await expect(hoisted.leaveGuard()).resolves.toBe(false)
    expect(hoisted.workbenchConfirm).toHaveBeenCalledTimes(1)
  })

  it('同一 /:dir 组件内 Back/Forward 也调用工作台确认', async () => {
    hoisted.workbenchConfirm.mockResolvedValue(false)

    await expect(hoisted.updateGuard()).resolves.toBe(false)
    expect(hoisted.workbenchConfirm).toHaveBeenCalledTimes(1)
  })
})

describe('AdrView 专注详情弹层（detail effect）', () => {
  it('★ detail 打开弹层而不改路由：底层页面不卸载，关闭即回原页', async () => {
    await wrapper!.find('.workbench-stub .emit-open').trigger('click')
    await flushPromises()

    expect(hoisted.push, 'detail 不该写路由：那会把原页面顶掉、返回时丢选中').not.toHaveBeenCalled()
    const popup = document.querySelector('.detail-popup')
    expect(popup, 'detail effect 必须以弹出页呈现').not.toBeNull()

    ;(popup!.querySelector('.detail-back') as HTMLButtonElement).click()
    await flushPromises()

    expect(document.querySelector('.detail-popup'), '关闭弹层后回到原页面').toBeNull()
    expect(hoisted.workbenchConfirm, '关闭前先过未保存闸').toHaveBeenCalled()
  })

  it('未保存闸拒绝时弹层保持打开', async () => {
    hoisted.workbenchConfirm.mockResolvedValue(false)
    await wrapper!.find('.workbench-stub .emit-open').trigger('click')
    await flushPromises()

    ;(document.querySelector('.detail-popup .detail-back') as HTMLButtonElement).click()
    await flushPromises()

    expect(document.querySelector('.detail-popup')).not.toBeNull()
  })

  it('非 detail 的 open 仍 push 地址页', async () => {
    hoisted.openArgs = ['@vfs/agent/s1', undefined, false]

    await wrapper!.find('.workbench-stub .emit-open').trigger('click')
    await flushPromises()

    expect(document.querySelector('.detail-popup')).toBeNull()
    expect(hoisted.push).toHaveBeenCalledWith({ path: '/agent/s1', query: {} })
  })
})

describe('AdrView 地址页绑定（打开的就是那个节点）', () => {
  function bindOf() {
    const el = wrapper!.find('.stub-bind')
    return { addr: el.attributes('data-addr'), select: el.attributes('data-select') }
  }

  it('★ /agent/<id> 绑父目录 + 选中它：右栏是智能体对话页，不是它的第一个子目录', async () => {
    hoisted.route.params.dir = ['agent', 'abc123']
    hoisted.route.path = '/agent/abc123'
    wrapper!.unmount()
    wrapper = mount(AdrView)
    await flushPromises()

    expect(bindOf()).toEqual({ addr: '@vfs/agent', select: 'abc123' })
  })

  it('?dir=1 绑地址自身：明确要看它的内部', async () => {
    hoisted.route.params.dir = ['agent', 'abc123']
    hoisted.route.path = '/agent/abc123'
    hoisted.route.query = { dir: '1' }
    wrapper!.unmount()
    wrapper = mount(AdrView)
    await flushPromises()

    expect(bindOf()).toEqual({ addr: '@vfs/agent/abc123', select: '' })
  })

  it('更深的内部地址（<id>/workdir）仍绑自身', async () => {
    hoisted.route.params.dir = ['agent', 'abc123', 'workdir']
    hoisted.route.path = '/agent/abc123/workdir'
    wrapper!.unmount()
    wrapper = mount(AdrView)
    await flushPromises()

    expect(bindOf()).toEqual({ addr: '@vfs/agent/abc123/workdir', select: '' })
  })
})
