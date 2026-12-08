// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, type VueWrapper } from '@vue/test-utils'
import { defineComponent, h, reactive } from 'vue'

const hoisted = vi.hoisted(() => ({
  route: {
    params: { dir: 'model' },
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
    setup(_props, { expose, slots }) {
      expose({ confirmRouteLeave: hoisted.workbenchConfirm })
      return () => h('div', [slots['rail-header']?.()])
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
