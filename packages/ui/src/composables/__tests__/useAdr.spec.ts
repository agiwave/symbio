// @vitest-environment happy-dom
/**
 * useAdr —— **VDFS 变更的消费单测**（路径过滤 + 重拉收敛）
 *
 * 锁定的是「错了也不报错、只是静默不收敛 / 静默重拉」的那类问题：
 *
 * 1. **影响判定**：变更路径落在当前目录自身 / **直接子项** / 祖先才重拉——收窄
 *    错了表现为「本页的东西变了却不更新」；放宽错了表现为「邻目录改一下，本页
 *    刷一次」，而「任意后代都算命中」更糟：智能体转写逐帧变更在 `<aid>/message/<mid>`
 *    这一层，会让每一帧都挂一次防抖刷新，一次智能体几十次白拉的 `vdfs.read`。
 * 2. **带正文的载荷就地落地、不重拉**：`delta` 追加、`content` 整条替换——两者
 *    都只改一个节点的**内容**，不改变任何节点的存在与顺序，列表也不内联正文。
 *    载荷自给自足（收口：`path` 恒为被变更节点自身的地址），落到通用重拉上
 *    正好抵消载荷存在的意义。
 *    ⚠️ 这条豁免的前提是**该节点已经在列表里**——新建出来的那一项首帧就带正文，
 *    若一并豁免，新条目会**永远不出现在中栏**。两条用例分别钉住这两个方向
 *    （已知项零重拉 / 未知直接子项必重拉），它们是同一条规则的两半。
 * 3. **其余变更一律重拉收敛**：信封没有操作枚举，资源信号无载荷 ⇒ 回读 / 重拉。
 *    曾经 `appended` 有一条「就地拼接、不重拉」的快速路径，而它没有任何生产者
 *    ——现在**任何取值都不该被静默吞掉**。
 *
 * 一个已删除的场景留作记录：从前还有「刷新代际守卫」（在途 `read` 的旧快照不得
 * 覆盖已应用的增量）。它随 `delta` 一起消失——没有本地增量，就没有可被覆盖的东西。
 */

import { describe, expect, it, vi, beforeEach } from 'vitest'
import { defineComponent, nextTick, ref, type Ref } from 'vue'
import { mount } from '@vue/test-utils'

const mocks = vi.hoisted(() => ({
  listAdr: vi.fn(),
  readAdr: vi.fn(),
  writeAdr: vi.fn(),
  statAdr: vi.fn(),
  subscribeAdrChanged: vi.fn(),
  // 动作通道：草稿上的「导入整包」要走它（载荷编码 + 目标地址在下面两条用例里钉住）
  runAction: vi.fn(),
  deleteAdr: vi.fn(),
  arrayBufferToBase64: vi.fn(),
  showToast: vi.fn(),
}))

vi.mock('@/services/adr', () => ({
  listAdr: mocks.listAdr,
  readAdr: mocks.readAdr,
  writeAdr: mocks.writeAdr,
  statAdr: mocks.statAdr,
  runAction: mocks.runAction,
  deleteAdr: mocks.deleteAdr,
  arrayBufferToBase64: mocks.arrayBufferToBase64,
  // 以下未被本用例触达，仅为满足模块导入
  base64ToBytes: vi.fn(),
  downloadBlob: vi.fn(),
}))
// 订阅入口整体替身：`subscribeAdrChanged` 已把「作用域登记 + 本地通道」收在一处
// （它自己由 services/__tests__/eventBusReconnect.spec.ts 覆盖），
// 本用例只关心「收到变更后怎么处理」，因此直接拿到裸 AdrChange 回调。
vi.mock('@/services/eventBus', () => ({ subscribeAdrChanged: mocks.subscribeAdrChanged }))
vi.mock('@/utils/logger', () => ({
  logger: { error: vi.fn(), warn: vi.fn(), debug: vi.fn(), info: vi.fn() },
}))
// Toast 是模块级单例（真实实现会跨用例积累浮层）；这里替成 spy，
// 保存/新建的成功提示文案由用例直接断言。
vi.mock('@/composables/useToast', () => ({
  useToast: () => ({ showToast: mocks.showToast }),
}))

import { useAdr, type UseAdrOptions } from '../useAdr'
import {
  VDFS_EXT_MESSAGE,
  VDFS_ACTION_TEST,
  VDFS_ACTION_IMPORT,
  type AdrChange,
  type AdrItem,
  type AdrNode,
} from '@/schemas/adr'
import { setAdrRoot } from '@/schemas/adrRoot'
// 卡片侧取图标（与左栏必须同源）——回归用例把两处结果对起来
import { cardIconOf } from '@/registry/adrCards'
// 回读理由是**词表**（独立模块，未被替身），断言按它取值——替身里不抄第二份
import { READBACK_REASON } from '@/services/readback'

// 合成根：与根名无关（见 schemas/__tests__/adr.spec.ts 的说明）
setAdrRoot('@vfs')

/** 消息列表地址（被测的绑定地址） */
const MSG_DIR = `@vfs/agent/abc/message`

/** 一个 `ext = message` 的列表项（只有 `r`，正文在内容里） */
function msgNode(id: string, title = id): AdrNode {
  return {
    path: `${MSG_DIR}/${id}`,
    name: id,
    title,
    kind: 'file',
    status: 'streaming',
    access: 'r',
    ext: VDFS_EXT_MESSAGE,
    principal: { kind: 'agent', principal_adr: "@vfs/agent/main" },
    type: 'text',
    seq: 1,
  }
}

/** 让目录返回指定的条目（缺省空列表由 `beforeEach` 给） */
function listReturns(items: AdrNode[]) {
  mocks.listAdr.mockResolvedValue({
    path: MSG_DIR,
    node: { ...msgNode('__dir'), access: 'l', ext: undefined },
    items,
  })
}

/**
 * 挂一个宿主组件，让 useAdr 有组件实例（onBeforeUnmount / watch 需要）。
 *
 * `addr` 传 `Ref` 是为了**换地址**的用例：换绑定地址（切侧边栏 / push 新地址页）
 * 是同一份数据逻辑内部的迁徙，不是重新挂载，必须能原地改它才测得出来。
 */
function mountHost(
  addr: string | Ref<string>,
  select?: Ref<string | null>,
  opts: Pick<UseAdrOptions, 'onOpen'> = {},
) {
  let api!: ReturnType<typeof useAdr>
  const addrRef = typeof addr === 'string' ? ref(addr) : addr
  const Host = defineComponent({
    setup() {
      api = useAdr({ addr: addrRef, select, ...opts })
      return () => null
    },
  })
  const wrapper = mount(Host)
  return { api, wrapper, addrRef }
}

/** 取出 useAdr 交给订阅入口的变更回调（订阅入口收裸 AdrChange，总线信封的解包在它内部） */
function changeHandler(): (change: AdrChange) => void {
  const calls = mocks.subscribeAdrChanged.mock.calls
  const call = calls[calls.length - 1]
  expect(call, 'useAdr 必须订阅 vdfs 变更').toBeTruthy()
  return call![1] as (change: AdrChange) => void
}

/** 投递一条 VDFS 变更 */
function emitChange(change: AdrChange) {
  changeHandler()(change)
}

/** 让 refreshNav / refresh 的 promise 链跑完 */
async function settle() {
  for (let i = 0; i < 4; i += 1) await Promise.resolve()
  await nextTick()
}

beforeEach(() => {
  // reset（而非 clear）：`mockResolvedValueOnce` 的排队项也要清掉，否则用例之间互相污染
  vi.resetAllMocks()
  mocks.listAdr.mockResolvedValue({
    path: MSG_DIR,
    node: { ...msgNode('__dir'), access: 'l', ext: undefined },
    items: [],
  })
  mocks.readAdr.mockResolvedValue({ path: '', text: '', binary: false, size: 0 })
  mocks.subscribeAdrChanged.mockReturnValue(() => {})
})

describe('useAdr 地址代数（挂载层 / 选中项 / 深链）', () => {
  /** 一个子目录项（左栏导航用的形状：含 `l`） */
  function dirItem(base: string, name: string): AdrNode {
    return {
      path: `${base}/${name}`,
      name,
      title: name,
      kind: 'subagent',
      status: 'active',
      access: 'l',
    }
  }

  it('挂载层不拼上一页残留的选中名（回退到挂载页时 cwd = 挂载目录本身）', async () => {
    const addrRef = ref('@vfs/agent/abc')
    // 智能体页：左栏有 `subagent`，刷新时被自动选中 ⇒ 当前目录是 `<智能体>/subagent`
    mocks.listAdr.mockResolvedValue({
      path: '@vfs/agent/abc',
      node: { ...msgNode('__dir'), access: 'l', ext: undefined },
      items: [dirItem('@vfs/agent/abc', 'subagent')],
    })
    const { api, wrapper } = mountHost(addrRef)
    await settle()
    expect(api.cwd.value).toBe('@vfs/agent/abc/subagent')

    // 回退到挂载页：同一控件实例只换绑定地址，`selectedName` 会留着上一页的值。
    // 挂载层的左栏是**类别清单**，那个名字不是本目录的子项——拼上就是
    // `@vfs/agent/subagent` 这个不存在的地址（后端只能回「智能体不存在」）。
    addrRef.value = '@vfs/agent'
    await settle()
    expect(api.cwd.value).toBe('@vfs/agent')
    expect(
      mocks.listAdr.mock.calls.some((c) => c[1] === '@vfs/agent/subagent'),
      '悬空的选中名不得被拼成本目录的子地址',
    ).toBe(false)
    wrapper.unmount()
  })
})

describe('useAdr 目录刷新与写入闸门', () => {
  it('慢的旧目录回执不能覆盖新目录，也不能提前关掉新目录 loading', async () => {
    let releaseOld!: () => void
    const oldGate = new Promise<void>((resolve) => { releaseOld = resolve })
    let switched = false
    const skillDir = '@vfs/skill'
    const skillNode = { ...dirNode(), path: skillDir, name: 'skill', title: '技能' }
    mocks.listAdr.mockImplementation(async (_reason: unknown, path: string) => {
      if (path === '@vfs') {
        return { path, node: { ...dirNode(), path: '@vfs', name: '', title: '资源' }, items: [] }
      }
      if (path === MODEL_DIR) {
        if (switched) await oldGate
        return { path, node: dirNode(), items: [] }
      }
      return { path, node: skillNode, items: [] }
    })

    const addrRef = ref(MODEL_DIR)
    const { api, wrapper } = mountHost(addrRef)
    await settle()
    expect(api.title.value).toBe('模型')

    switched = true
    const stale = api.refresh()
    addrRef.value = skillDir
    await settle()
    expect(api.title.value).toBe('技能')
    expect(api.cwdAddr.value).toBe(skillDir)
    expect(api.loading.value).toBe(false)

    releaseOld()
    await stale
    await settle()
    expect(api.title.value).toBe('技能')
    expect(api.items.value).toEqual([])
    expect(api.loading.value).toBe(false)
    wrapper.unmount()
  })

  it('就地切目录先同步失效旧代次，新请求不会被目录 watch 作废', async () => {
    let releaseNext!: () => void
    const nextGate = new Promise<void>((resolve) => { releaseNext = resolve })
    let delayDocs = false
    const base = '@vfs/agent/abc'
    const workdir = `${base}/workdir`
    const docs = `${base}/docs`
    const directory = (path: string, name: string): AdrNode => ({
      path, name, title: name, kind: 'dir', status: '', access: 'l', ext: 'dir',
    })
    mocks.listAdr.mockImplementation(async (_reason: unknown, path: string) => {
      if (path === docs && delayDocs) await nextGate
      return {
        path,
        node: directory(path, path === base ? 'abc' : path === workdir ? 'workdir' : 'docs'),
        items: path === base ? [directory(workdir, 'workdir'), directory(docs, 'docs')] : [],
      }
    })

    const { api, wrapper } = mountHost(base)
    await settle()
    expect(api.cwd.value).toBe(workdir)

    delayDocs = true
    const switching = api.selectDir('docs')
    await nextTick()
    expect(api.cwd.value).toBe(docs)
    expect(api.loading.value).toBe(true)
    expect(api.cwdAddr.value).toBe('')

    releaseNext()
    await switching
    await settle()
    expect(api.cwdAddr.value).toBe(docs)
    expect(api.loading.value).toBe(false)
    wrapper.unmount()
  })

  it('后端校验错误只展示可读消息，不暴露 Gateway 与 JSON 前缀', async () => {
    mocks.listAdr.mockImplementation(async (_reason: unknown, path: string, _opts: unknown, onError?: (e: Error) => void) => {
      onError?.(new Error('[Gateway HTTP] 输入验证失败：{"message":"目录不存在","fields":[]}'))
      return { path, node: dirNode(), items: [] }
    })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    expect(api.loadError.value).toBe('加载失败：目录不存在')
    wrapper.unmount()
  })

  it('保存在途时拒绝重复保存与节点动作', async () => {
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [] })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    api.startNew()
    await settle()

    let release!: (value: { name: string }) => void
    mocks.writeAdr.mockReturnValue(new Promise((resolve) => { release = resolve }))
    const first = api.saveFields({ name: '第一个' })
    expect(api.saving.value).toBe(true)
    await expect(api.saveFields({ name: '第二个' })).resolves.toBe(false)
    await expect(api.runAction(VDFS_ACTION_TEST)).resolves.toBe(false)
    expect(mocks.writeAdr).toHaveBeenCalledTimes(1)
    expect(mocks.runAction).not.toHaveBeenCalled()

    release({ name: 'created' })
    await expect(first).resolves.toBe(true)
    expect(api.saving.value).toBe(false)
    wrapper.unmount()
  })

  it('动作在途时只执行一次', async () => {
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [] })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    api.startNew()
    await settle()

    let release!: () => void
    mocks.runAction.mockReturnValue(new Promise((resolve) => {
      release = () => resolve({ ok: true, message: '已导入' })
    }))
    const first = api.runAction(VDFS_ACTION_IMPORT)
    expect(api.actionBusy.value).toBe(true)
    await expect(api.runAction(VDFS_ACTION_IMPORT)).resolves.toBe(false)
    expect(mocks.runAction).toHaveBeenCalledTimes(1)

    release()
    await expect(first).resolves.toBe(true)
    expect(api.actionBusy.value).toBe(false)
    wrapper.unmount()
  })
})

describe('useAdr 消费 VDFS 变更（信封没有操作枚举、非 delta 载荷 ⇒ 一律重拉收敛）', () => {
  it('影响当前目录的变更触发重拉（无载荷 = 「这个节点变了，请重读」）', async () => {
    vi.useFakeTimers()
    try {
      const { wrapper } = mountHost(MSG_DIR)
      await settle()
      const listCalls = mocks.listAdr.mock.calls.length

      emitChange({ path: `${MSG_DIR}/m1` })
      await vi.advanceTimersByTimeAsync(500)

      expect(mocks.listAdr.mock.calls.length, 'updated 必须触发重拉收敛').toBeGreaterThan(
        listCalls,
      )
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })

  it('创建与删除走**同一条**收敛路径（信封没有 created/deleted 之分：回读 NotFound 即删除）', async () => {
    vi.useFakeTimers()
    try {
      const { wrapper } = mountHost(MSG_DIR)
      await settle()
      const listCalls = mocks.listAdr.mock.calls.length

      emitChange({ path: `${MSG_DIR}/m9` })
      await vi.advanceTimersByTimeAsync(500)

      expect(
        mocks.listAdr.mock.calls.length,
        '无载荷变更必须触发重拉（没有就地增删的快速路径）',
      ).toBeGreaterThan(listCalls)
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })

  it('不影响当前目录的变更**不**重拉（邻目录改一下，本页不该刷）', async () => {
    vi.useFakeTimers()
    try {
      const { wrapper } = mountHost(MSG_DIR)
      await settle()
      const listCalls = mocks.listAdr.mock.calls.length

      // 同一智能体的**兄弟目录**：既不是 MSG_DIR 自身，也不在其子树内
      emitChange({ path: `@vfs/agent/abc/其它/m1` })
      await vi.advanceTimersByTimeAsync(500)

      expect(mocks.listAdr.mock.calls.length, 'affects() 收窄失效会让全应用互相刷').toBe(
        listCalls,
      )
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })

  it('带 delta 的载荷帧**不**触发重拉（该项已在列表里 ⇒ 就地追加语义，防 O(n²) 刷新）', async () => {
    // 流式正文的每一帧都带 `data.delta`——若它们落到通用重拉上，等于给每一帧
    // 挂一次防抖刷新，正好抵消增量帧存在的意义。
    vi.useFakeTimers()
    try {
      listReturns([msgNode('m1')])
      const { wrapper } = mountHost(MSG_DIR)
      await settle()
      const listCalls = mocks.listAdr.mock.calls.length

      emitChange({ path: `${MSG_DIR}/m1`, data: { id: 'm1', delta: '片段' } })
      await vi.advanceTimersByTimeAsync(500)

      expect(mocks.listAdr.mock.calls.length, 'delta 帧不得触发目录重拉').toBe(listCalls)
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })

  it('带全量正文的载荷帧**不**触发重拉（该项已在列表里 ⇒ 载荷自给自足，就地整条替换）', async () => {
    // 首帧发的就是图里合并后的全量副本——它与 `delta` 一样只改一个节点的**内容**，
    // 不改变任何节点的存在与顺序，列表也不内联正文。让它落到通用重拉上，等于
    // 每收到一条消息的全量帧就白拉一次目录。
    vi.useFakeTimers()
    try {
      listReturns([msgNode('m1')])
      const { wrapper } = mountHost(MSG_DIR)
      await settle()
      const listCalls = mocks.listAdr.mock.calls.length

      emitChange({ path: `${MSG_DIR}/m1`, data: { id: 'm1', content: '全量' } })
      await vi.advanceTimersByTimeAsync(500)

      expect(mocks.listAdr.mock.calls.length, '全量帧不得触发目录重拉').toBe(listCalls)
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })

  it('当前目录里**新出现**的子项即使首帧就带正文也必须重拉（否则新条目永不出现）', async () => {
    // 这是上面两条豁免的边界，也是它们的代价所在：新建出来的一项，首帧就是带正文的
    // （写入即带内容 / 流式首帧即增量），而它**还不在列表里**。若一并按「带正文 ⇒
    // 不重拉」处理，中栏会一直缺这一条，直到某次无关的刷新顺手把它带出来。
    //
    // 判据是「列表里有没有这条路径」，与帧里带的是 `delta` 还是 `content` 无关
    // ——两个方向各钉一条，才是这条规则的完整形状。
    vi.useFakeTimers()
    try {
      const { wrapper } = mountHost(MSG_DIR)
      await settle()
      const listCalls = mocks.listAdr.mock.calls.length

      emitChange({ path: `${MSG_DIR}/m9`, data: { id: 'm9', delta: '新消息的第一段' } })
      await vi.advanceTimersByTimeAsync(500)

      expect(
        mocks.listAdr.mock.calls.length,
        '本目录还不认识的直接子项 ⇒ 条目集合变了 ⇒ 必须重拉',
      ).toBeGreaterThan(listCalls)
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })

  it('新子项进入列表后，它的后续帧不再重拉（代价是「每新增一条一次」，不是「每帧一次」）', async () => {
    // 上一条若退化成「带正文的子项帧都重拉」，一次流式智能体就是几十次白拉。这里钉住
    // 收敛：一旦该项出现在列表里，后续增量帧立刻回到零重拉。
    vi.useFakeTimers()
    try {
      listReturns([msgNode('m9')])
      const { wrapper } = mountHost(MSG_DIR)
      await settle()
      const listCalls = mocks.listAdr.mock.calls.length

      emitChange({ path: `${MSG_DIR}/m9`, data: { id: 'm9', delta: '第二段' } })
      await vi.advanceTimersByTimeAsync(500)

      expect(mocks.listAdr.mock.calls.length, '已在列表里的项 ⇒ 增量帧零重拉').toBe(listCalls)
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })

  it('孙辈的变更**不**重拉当前目录（affects 只认自身 / 直接子项 / 祖先）', async () => {
    // 智能体转写是在 `<aid>/message/<mid>` 这一层逐帧变更的，而浏览器常停在
    // `<根>/agent` 或 `<根>`——「任意后代都算命中」会让每一条消息帧都挂一次
    // 防抖刷新，一次智能体下来就是几十次白跑的 `vdfs.read`。
    vi.useFakeTimers()
    try {
      // 绑到智能体清单目录，当前目录 = 它自身（mock 的 list 无子目录）
      const { wrapper } = mountHost('@vfs/agent')
      await settle()
      const listCalls = mocks.listAdr.mock.calls.length

      // 孙辈（三层之下）的**资源信号**：既不改变本目录的条目集合，也不在直接子项里
      emitChange({ path: `@vfs/agent/abc/message/m1` })
      await vi.advanceTimersByTimeAsync(500)

      expect(mocks.listAdr.mock.calls.length, '孙辈变更不得重拉本目录').toBe(listCalls)
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })
})

describe('useAdr 有界列表（中栏只取最新一页 + 加载更早）', () => {
  /** N 个列表项（name 形如 m<i>，便于断言游标） */
  function page(from: number, n: number): AdrNode[] {
    return Array.from({ length: n }, (_, i) => msgNode('m' + (from + i)))
  }

  it('首屏只取最新一页（带 limit）', async () => {
    listReturns(page(0, 100))
    const { api, wrapper } = mountHost(MSG_DIR)
    await settle()

    expect(api.items.value).toHaveLength(100)
    expect(api.hasMore.value, '满页 ⇒ 可能还有更早的').toBe(true)
    // 目录刷新那一次带窗口参数；左栏导航那次不带（导航项本来就少）
    expect(mocks.listAdr).toHaveBeenLastCalledWith(
      READBACK_REASON.VDFS_BROWSER,
      MSG_DIR,
      { limit: 100 },
      expect.any(Function) // 失败观测器：把「读不到」与「真没有」分开上报
    )

    wrapper.unmount()
  })

  it('服务层吞错返空表时借观测器把「读不到」显示为 loadError（不是假空目录）', async () => {
    mocks.listAdr.mockImplementation(async (_reason, _path, _opts, onFallback) => {
      onFallback?.(new Error('后端不可达'))
      return { path: MSG_DIR, node: { ...msgNode('__dir'), access: 'l', ext: undefined }, items: [] }
    })
    const { api, wrapper } = mountHost(MSG_DIR)
    await settle()

    expect(api.loadError.value).toContain('后端不可达')
    expect(api.items.value).toHaveLength(0)

    wrapper.unmount()
  })

  it('不满一页 ⇒ 没有更早的（不会多问一次）', async () => {
    listReturns(page(0, 7))
    const { api, wrapper } = mountHost(MSG_DIR)
    await settle()

    expect(api.items.value).toHaveLength(7)
    expect(api.hasMore.value).toBe(false)

    wrapper.unmount()
  })

  it('加载更早：以最后一项为游标追加，按 path 去重', async () => {
    listReturns(page(0, 100))
    const { api, wrapper } = mountHost(MSG_DIR)
    await settle()

    listReturns(page(100, 3))
    await api.loadMore()
    await settle()

    expect(mocks.listAdr).toHaveBeenLastCalledWith(READBACK_REASON.VDFS_BROWSER, MSG_DIR, {
      limit: 100,
      before: 'm99',
    }, expect.any(Function))
    expect(api.items.value).toHaveLength(103)
    expect(api.items.value[102].name).toBe('m102')
    expect(api.hasMore.value, '续页不满 ⇒ 到底了').toBe(false)

    wrapper.unmount()
  })

  it('续页读取失败保留入口与已加载条目，不伪装成已经到底', async () => {
    listReturns(page(0, 100))
    const { api, wrapper } = mountHost(MSG_DIR)
    await settle()
    mocks.listAdr.mockImplementation(async (_reason, _path, _opts, onFallback) => {
      onFallback?.(new Error('续页不可达'))
      return { path: MSG_DIR, node: { ...msgNode('__dir'), access: 'l', ext: undefined }, items: [] }
    })

    await api.loadMore()
    expect(api.items.value).toHaveLength(100)
    expect(api.hasMore.value).toBe(true)
    expect(api.loadMoreError.value).toContain('加载更早的条目失败')

    wrapper.unmount()
  })

  it('后端不认窗口参数（每页都返回同一整页）⇒ 去重后判到底，不产生重复项', async () => {
    const full = page(0, 100)
    listReturns(full)
    const { api, wrapper } = mountHost(MSG_DIR)
    await settle()
    expect(api.hasMore.value).toBe(true)

    // 同一整页再回来一次：新项为 0
    listReturns(full)
    await api.loadMore()
    await settle()

    expect(api.items.value, '不得重复追加').toHaveLength(100)
    expect(api.hasMore.value, '没有新项即到底').toBe(false)

    wrapper.unmount()
  })
})

const MODEL_DIR = `@vfs/model`

/** 目录声明的「可新建类型」：`ext` 是呈现扩展名，`node_ext` 才是渲染器键 */
const MODEL_NEW_TYPE = {
  ext: 'model',
  title: '模型',
  node_ext: 'form',
  schema: { sections: [{ title: null, collapsed: false, fields: [] }] },
}

function dirNode() {
  return {
    path: MODEL_DIR,
    name: 'model',
    title: '模型',
    kind: 'dir',
    status: 'active',
    access: 'l',
    new_type: MODEL_NEW_TYPE,
  }
}

describe('useAdr 新建 = 选中一张草稿节点（与「选中一项」同一条详情通道）', () => {

  it('草稿节点没有 id / 名字，但渲染器与 schema 就是该类型落成后的那一套', async () => {
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [] })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    expect(api.canCreate.value).toBe(true)

    api.startNew()
    await settle()

    const n = api.selectedNode.value!
    expect(n.path, '草稿还没落盘 ⇒ 没有地址').toBe('')
    expect(n.name, '草稿还没有名字').toBe('')
    // 关键：渲染器键取 `node_ext`（form），不是呈现扩展名（model）——
    // 否则会落到 fallback 兜底，而不是与「选中一项」同一个详情页
    expect(n.ext).toBe('form')
    expect(n.schema).toEqual(MODEL_NEW_TYPE.schema)
    expect(api.renderer.value).toBe('form')
    expect(mocks.readAdr, '草稿没有内容可读，不该去读一个不存在的节点').not.toHaveBeenCalled()

    wrapper.unmount()
  })

  it('声明 `direct` 的类型：点新建**直接落成**，不打开草稿页', async () => {
    // 群聊就是这一类：它没有配置，标题由 provider 自动生成，之后随时能重命名。
    // 开草稿页会让用户对着一张没有任何字段的表单，右上角一个「保存」。
    const typeWithoutFields = { ext: 'chat-room', title: '群聊', direct: true }
    const created = {
      path: `${MODEL_DIR}/room-1`,
      name: 'room-1',
      title: '群聊 1',
      kind: 'chat',
      status: '',
      access: 'rw',
      ext: 'room',
    }
    // 第一次 list = 进目录（空），写完 refresh = 已含新房间
    mocks.listAdr
      .mockResolvedValueOnce({ path: MODEL_DIR, node: { ...dirNode(), new_type: typeWithoutFields }, items: [] })
      .mockResolvedValue({ path: MODEL_DIR, node: { ...dirNode(), new_type: typeWithoutFields }, items: [created] })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()

    mocks.writeAdr.mockResolvedValue({ path: `${MODEL_DIR}/room-1`, name: 'room-1', created: true })
    await api.startNew()
    await settle()

    // 空载荷 + create 意图：名字 / 标题都由 provider 定
    const [path, text, opts] = mocks.writeAdr.mock.calls[0] as [string, string, { create?: boolean }]
    expect(path).toBe(MODEL_DIR)
    expect(JSON.parse(text)).toEqual({})
    expect(opts.create).toBe(true)
    // 落点 = provider 刚建出来的那一项（不是一张已经失效的草稿页）
    expect(api.selectedNode.value?.path).toBe(`${MODEL_DIR}/room-1`)
    expect(api.selectedNode.value?.ext).toBe('room')
    wrapper.unmount()
  })

  it('草稿保存（载荷无 id）：匿名写到**目录自身**并带 create 意图（名字由后端生成）', async () => {
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [] })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    api.startNew()
    await settle()

    mocks.writeAdr.mockResolvedValue({ path: `${MODEL_DIR}/model-a1b2c3d4`, created: true })
    await api.saveFields({ name: '我的模型' })

    const [path, text, opts] = mocks.writeAdr.mock.calls[0] as [
      string,
      string,
      { create: boolean },
    ]
    expect(path, '草稿的目标是它所在的那个目录（使用方不说叫什么）').toBe(MODEL_DIR)
    expect(opts).toEqual({ create: true })
    expect(JSON.parse(text), '填好的字段必须原样送出').toEqual({ name: '我的模型' })

    wrapper.unmount()
  })

  it('草稿保存（载荷带 id）：**具名写** `<目录>/<id>`（地址就是身份，就地创建）', async () => {
    // skill 这一族的表单声明 `id_from`，`buildSave` 派生 slug 放进 manifest ——
    // 写契约：「具名节点缺省就地创建——配置型资源的地址就是它的身份」。
    // 匿名写会让后端生成随机 id，用户填的名字永远对不上「名称 == 目录名」校验。
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [] })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    api.startNew()
    await settle()

    mocks.writeAdr.mockResolvedValue({ path: `${MODEL_DIR}/pdf-extract`, adr: `${MODEL_DIR}/pdf-extract`, created: true })
    await api.saveFields({ id: 'pdf-extract', name: 'pdf-extract', description: '从 PDF 提取文本' })

    const [path, text, opts] = mocks.writeAdr.mock.calls[0] as [
      string,
      string,
      { create: boolean },
    ]
    expect(path, '具名写的目标 = 目录 + id（provider 按地址末段认 id）').toBe(`${MODEL_DIR}/pdf-extract`)
    expect(opts).toEqual({ create: true })
    expect(JSON.parse(text)).toEqual({ id: 'pdf-extract', name: 'pdf-extract', description: '从 PDF 提取文本' })

    wrapper.unmount()
  })

  it('新建的具名目标撞上已有条目：拒绝并明示，不静默覆盖', async () => {
    // 就地创建契约下同名写入会直接改写既有资源——草稿的语义是「新建」。
    const clash = {
      path: `${MODEL_DIR}/pdf-extract`,
      name: 'pdf-extract',
      title: 'pdf-extract',
      kind: 'skill',
      status: 'active',
      access: 'rw',
      ext: 'form',
    }
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [clash] })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    api.startNew()
    await settle()

    await api.saveFields({ id: 'pdf-extract', name: 'pdf-extract' })
    expect(mocks.writeAdr, '不得发出写请求').not.toHaveBeenCalled()

    wrapper.unmount()
  })

  it('草稿保存（id 含非法形状）：回退匿名写，不把 `/` 拼进地址', async () => {
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [] })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    api.startNew()
    await settle()

    mocks.writeAdr.mockResolvedValue({ path: `${MODEL_DIR}/model-a1b2c3d4`, created: true })
    await api.saveFields({ id: 'a/b', name: 'x' })

    const [path] = mocks.writeAdr.mock.calls[0] as [string, string, { create: boolean }]
    expect(path).toBe(MODEL_DIR)

    wrapper.unmount()
  })

  it('连续两次新建：草稿代际自增，详情组件据此重挂载（不残留上一份草稿）', async () => {
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [] })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()

    api.startNew()
    const first = api.draftSeq.value
    api.startNew()
    expect(api.draftSeq.value).toBe(first + 1)

    wrapper.unmount()
  })

  it('★ 换类别的那一拍：自述还没跟上 ⇒ canCreate 关、creatableType 空（MCP→Skill 串类回归）', async () => {
    // 与 cwdAddr 那组用例同源：换地址时 `cwd` 立刻变、`cwdNode`/`cwdAddr` 要等
    // list 回执。若不核同源，Skill 页那一拍会拿到 MCP 的 new_type，于是顶着
    // 「新建 MCP」、点下去也开 MCP 的草稿。
    const gates: Array<() => void> = []
    // 只有切到 skill 之后的那次 list 才扣住；初始 model 的回执必须立即返回，
    // 否则连起点都拿不到自述。
    let switched = false
    mocks.listAdr.mockImplementation(async (_reason: unknown, path: string) => {
      if (switched && path === '@vfs/skill') await new Promise<void>((resolve) => gates.push(resolve))
      return { path, node: dirNode(), items: [] }
    })

    const addrRef = ref(MODEL_DIR)
    const { api, wrapper } = mountHost(addrRef)
    await settle()
    expect(api.canCreate.value).toBe(true)
    expect(api.creatableType.value?.title).toBe('模型')

    switched = true
    addrRef.value = '@vfs/skill'
    await nextTick()
    // 地址变了、自述还停在 model —— 这一拍绝不能把 model 的类型套到 skill 上
    expect(api.cwd.value).toBe('@vfs/skill')
    expect(api.cwdAddr.value, '旧目录自述已清空，不再与新地址错配').toBe('')
    expect(api.creatableType.value, '那一拍没有可信的新建类型').toBeUndefined()
    expect(api.canCreate.value, '新建按钮该先缺席').toBe(false)

    // 放行回执：对齐后恢复
    switched = false
    for (const open of gates) open()
    await settle()
    await settle()
    expect(api.cwdAddr.value).toBe('@vfs/skill')
    wrapper.unmount()
  })
})

describe('useAdr 详情读取失败与保存失败是两条分支', () => {
  function modelItem(id: string): AdrItem {
    return {
      path: `${MODEL_DIR}/${id}`,
      name: id,
      title: id,
      kind: 'model',
      status: 'active',
      access: 'rw',
      ext: 'form',
    }
  }

  function serveModel(item: AdrItem) {
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [item] })
  }

  it('慢读期间只暴露加载态，禁止用空模型保存', async () => {
    const item = modelItem('detail-slow')
    serveModel(item)
    let release!: (value: { text: string }) => void
    mocks.readAdr.mockReturnValue(new Promise((resolve) => { release = resolve }))
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()

    const pending = api.select(item)
    expect(api.selectedNode.value?.path).toBe(item.path)
    expect(api.loadingDetail.value).toBe(true)
    expect(api.detailLoadError.value).toBe('')
    expect(api.formData.value).toBeNull()
    await expect(api.saveFields({ name: '尚未读取的空值' })).resolves.toBe(false)
    expect(mocks.writeAdr).not.toHaveBeenCalled()

    release({ text: JSON.stringify({ name: '读到的模型' }) })
    await pending
    expect(api.loadingDetail.value).toBe(false)
    expect(api.formData.value).toEqual({ name: '读到的模型' })
    wrapper.unmount()
  })

  it('读取失败持久显示独立错误，重试同一节点成功后恢复', async () => {
    const item = modelItem('detail-retry')
    serveModel(item)
    let attempts = 0
    mocks.readAdr.mockImplementation(async (_reason, _path, onFallback) => {
      attempts += 1
      if (attempts === 1) {
        onFallback?.(new Error('读取超时'))
        return null
      }
      return { text: JSON.stringify({ name: '重试成功' }) }
    })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()

    await api.select(item)
    expect(api.loadingDetail.value).toBe(false)
    expect(api.detailLoadError.value).toContain('读取超时')
    expect(api.detailError.value, '读取失败不能借用保存错误分支').toBe('')
    expect(api.formData.value).toBeNull()
    await expect(api.saveFields({ name: '空值' })).resolves.toBe(false)
    expect(mocks.writeAdr).not.toHaveBeenCalled()

    await api.retryDetail()
    expect(mocks.readAdr).toHaveBeenCalledTimes(2)
    expect(mocks.readAdr).toHaveBeenLastCalledWith(
      READBACK_REASON.VDFS_BROWSER,
      item.path,
      expect.any(Function),
    )
    expect(api.detailLoadError.value).toBe('')
    expect(api.formData.value).toEqual({ name: '重试成功' })
    wrapper.unmount()
  })

  it('同一节点重读失败时旧快照仍留着，但不得被保存', async () => {
    const item = modelItem('detail-stale')
    serveModel(item)
    mocks.readAdr.mockResolvedValueOnce({ text: JSON.stringify({ name: '旧快照' }) })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    await api.select(item)
    expect(api.formData.value).toEqual({ name: '旧快照' })

    mocks.readAdr.mockImplementationOnce(async (_reason, _path, onFallback) => {
      onFallback?.(new Error('连接中断'))
      return null
    })
    await api.select(item)
    expect(api.formData.value).toEqual({ name: '旧快照' })
    expect(api.detailLoadError.value).toContain('连接中断')
    await expect(api.saveFields(api.formData.value!)).resolves.toBe(false)
    expect(mocks.writeAdr).not.toHaveBeenCalled()
    wrapper.unmount()
  })

  it('保存或动作失败保留当前节点与字段快照，不触发读取错误分支', async () => {
    const item = modelItem('detail-write-failure')
    serveModel(item)
    mocks.readAdr.mockResolvedValue({ text: JSON.stringify({ name: '服务端值' }) })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    await api.select(item)
    const values = { name: '用户输入' }
    api.formData.value = values

    mocks.writeAdr.mockRejectedValueOnce(new Error('保存被拒绝'))
    await expect(api.saveFields(values)).resolves.toBe(false)
    expect(api.selectedNode.value?.path).toBe(item.path)
    expect(api.formData.value).toEqual(values)
    expect(api.detailLoadError.value).toBe('')
    expect(api.detailError.value).toContain('保存被拒绝')

    mocks.runAction.mockRejectedValueOnce(new Error('动作失败'))
    await expect(api.runAction(VDFS_ACTION_TEST)).resolves.toBe(false)
    expect(api.selectedNode.value?.path).toBe(item.path)
    expect(api.formData.value).toEqual(values)
    expect(api.detailLoadError.value).toBe('')
    expect(api.detailError.value).toContain('动作失败')
    wrapper.unmount()
  })

  it('保存成功提示报保存后的名字：改名保存后提示与刷新出的列表一致', async () => {
    // 实测踩到：沙箱档案改名称字段保存，toast 报「已保存「旧名」」而列表已是新名
    // ——提示取自写入前的旧快照。必须取自刷新后的清单（找不到才回落旧快照）。
    const item = modelItem('rename-me')
    mocks.listAdr
      .mockResolvedValueOnce({ path: MODEL_DIR, node: dirNode(), items: [item] })
      .mockResolvedValue({
        path: MODEL_DIR,
        node: dirNode(),
        items: [{ ...item, title: '走查副本' }],
      })
    mocks.readAdr.mockResolvedValue({ text: JSON.stringify({ name: '旧名称' }) })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    await api.select(item)

    mocks.writeAdr.mockResolvedValue({ path: item.path, adr: item.path })
    await expect(api.saveFields({ name: '走查副本' })).resolves.toBe(true)

    expect(mocks.showToast).toHaveBeenCalledWith('success', '已保存「走查副本」')
    wrapper.unmount()
  })
})

/**
 * 「右栏显示的必须属于当前目录」——换目录时旧选中项必须作废。
 *
 * 用户报的现象：切了侧边栏类别，详情页还是**上一个类别**的内容。它有两个入口，
 * 本组钉的是**归属**这一条（另一个是控件侧「草稿类型取自刚读回来的目录自述」，
 * 见 `AdrWorkbench.spec` 的换目录用例）：
 *
 * - 换目录时若只看「旧选中项还在不在已加载的列表里」，要等列表回来才判得出，
 *   中间那一拍右栏仍是旧的；
 * - 且那个判据在**还有更早分页**时根本判不了（`hasMore` ⇒ 不敢判它没了），
 *   于是旧选中项能一直挂着——正是这个漏洞让详情页"不跟着变"。
 *
 * 归属判据（`isAdrUnder`）在目录变的**那一刻**就能判，不看列表。
 */
describe('useAdr 换目录 ⇒ 旧选中项失效', () => {
  const AGENT_DIR = `@vfs/subagent`

  /** 智能体目录里的一个条目（选中它 ⇒ 右栏是智能体详情） */
  function agentItem(): AdrItem {
    return {
      path: `${AGENT_DIR}/a1`,
      name: 'a1',
      title: '智能体一',
      kind: 'subagent',
      status: 'active',
      access: 'rw',
      ext: 'form',
    }
  }

  it('★ 换绑定地址 ⇒ 上一个目录的选中项立刻作废（不等列表回来）', async () => {
    mocks.listAdr.mockResolvedValue({
      path: AGENT_DIR,
      node: { ...dirNode(), path: AGENT_DIR, name: 'subagent', title: '子智能体' },
      items: [agentItem()],
    })
    const addrRef = ref<string>(AGENT_DIR)
    const { api, wrapper } = mountHost(addrRef)
    await settle()
    await api.select(agentItem())
    expect(api.selectedNode.value?.path).toBe(`${AGENT_DIR}/a1`)

    addrRef.value = MODEL_DIR
    await nextTick()

    expect(
      api.selectedNode.value,
      '换目录后右栏不得还挂着上一个目录的条目（用户报的「详情页不跟着变」）',
    ).toBeNull()
    wrapper.unmount()
  })

  it('仍在当前目录之下 ⇒ 不清（刷新不该把用户的选中刷掉）', async () => {
    const item: AdrItem = {
      path: `${MODEL_DIR}/m1`,
      name: 'm1',
      title: '模型一',
      kind: 'model',
      status: 'active',
      access: 'rw',
      ext: 'form',
    }
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [item] })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    await api.select(item)

    await api.refresh()

    expect(api.selectedNode.value, '条目还在当前目录 ⇒ 刷新不得清空选中').not.toBeNull()
    wrapper.unmount()
  })

  it('★ 换绑定地址 ⇒ 草稿（没有 path）也必须作废（草稿属于旧类别，滞留会让新类别收起中栏）', async () => {
    // 用户报的现象：左栏切类别后右侧内容区不跟着变。链路：换类别时若右栏停在
    // 上一类别的自动草稿（没有 path），而「换目录清选中」的 watch 跳过草稿，草稿
    // 就一直挂着；新类别 canCreate 为真时 showList = !(hasDraft && canCreate) 为假，
    // 中栏整个收起 ⇒ 看不到新类别的列表，看起来就是「内容没变」。
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [] })
    const addrRef = ref<string>(MODEL_DIR)
    const { api, wrapper } = mountHost(addrRef)
    await settle()
    api.startNew()
    await settle()
    expect(api.selectedNode.value, '起点：右栏是一张草稿').not.toBeNull()
    expect(api.selectedNode.value?.path, '草稿没有地址').toBe('')

    addrRef.value = '@vfs/skill'
    await nextTick()

    expect(
      api.selectedNode.value,
      '换类别后草稿必须作废，否则新类别的中栏会被 hasDraft 判据收起',
    ).toBeNull()
    wrapper.unmount()
  })
})

describe('useAdr 草稿上的动作：载荷、落点与退出规则', () => {
  /** 挂到模型目录并进入草稿态（下面每条用例都从「一张开着的草稿」开始） */
  async function draft() {
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [] })
    const { api, wrapper } = mountHost(MODEL_DIR)
    await settle()
    api.startNew()
    await settle()
    return { api, wrapper }
  }

  it('File ⇒ `{filename, b64}`：编码这一步在前端，因为后端拿不到用户刚选的文件', async () => {
    const { api, wrapper } = await draft()
    mocks.arrayBufferToBase64.mockReturnValue('UEsDBA==')
    mocks.runAction.mockResolvedValue({ ok: true, message: '已导入' })

    const file = new File(['PK'], 'demo.zip')
    // happy-dom 的 File 不保证实现 arrayBuffer（Node 侧 Blob 有），显式补上
    Object.defineProperty(file, 'arrayBuffer', { value: async () => new ArrayBuffer(2) })

    await api.runPackAction(VDFS_ACTION_IMPORT, file, {
      mode: 'merge',
      filename: 'declared.zip',
      b64: 'declared',
    })

    expect(mocks.runAction).toHaveBeenCalledWith(MODEL_DIR, VDFS_ACTION_IMPORT, {
      mode: 'merge',
      filename: 'demo.zip',
      b64: 'UEsDBA==',
    })
    wrapper.unmount()
  })

  it('动作打在**当前目录自身**，不是草稿的空地址（与 write 同一条落点规则）', async () => {
    const { api, wrapper } = await draft()
    mocks.runAction.mockResolvedValue({ ok: true, message: '已导入' })

    await api.runAction(VDFS_ACTION_IMPORT, { filename: 'demo.zip', b64: 'UEsDBA==' })

    const [path] = mocks.runAction.mock.calls[0] as [string]
    expect(path, '使用方只说「在这个目录里做这件事」，名字/落点由 provider 决定').toBe(MODEL_DIR)
    wrapper.unmount()
  })

  it('成功 ⇒ 退出草稿（草稿是瞬态：它已落盘，继续留着等于显示一个不存在的资源）', async () => {
    const { api, wrapper } = await draft()
    mocks.runAction.mockResolvedValue({ ok: true, message: '已导入' })

    await api.runAction(VDFS_ACTION_IMPORT, { filename: 'demo.zip', b64: 'UEsDBA==' })

    expect(api.selectedNode.value).toBeNull()
    wrapper.unmount()
  })

  it('草稿测试成功即使回传 id 也保留草稿，不能把未保存的配置清空', async () => {
    const { api, wrapper } = await draft()
    mocks.runAction.mockResolvedValue({
      ok: true,
      message: '校验通过',
      data: { adr: '@vfs/model/provider-id' },
    })

    await api.runAction(VDFS_ACTION_TEST, { model: 'draft-model' })

    expect(mocks.runAction).toHaveBeenCalledWith(MODEL_DIR, VDFS_ACTION_TEST, {
      model: 'draft-model',
    })
    expect(api.selectedNode.value?.path).toBe('')
    expect(api.testResult.value).toEqual({ ok: true, message: '校验通过' })
    wrapper.unmount()
  })

  it('测试回执持续保留，字段变化或切走后作废', async () => {
    const { api, wrapper } = await draft()
    mocks.runAction.mockResolvedValue({ ok: true, message: '连接测试通过' })
    await api.runAction(VDFS_ACTION_TEST, { model: 'draft-model' })
    expect(api.testResult.value?.message).toBe('连接测试通过')

    api.clearTestResult()
    expect(api.testResult.value).toBeNull()
    mocks.runAction.mockResolvedValue({ ok: false, message: '认证失败' })
    await api.runAction(VDFS_ACTION_TEST, { model: 'draft-model' })
    expect(api.testResult.value).toBeNull()
    expect(api.detailError.value).toBe('认证失败')

    api.clearSelection()
    expect(api.testResult.value).toBeNull()
    wrapper.unmount()
  })

  it('切走后在途测试回执不得写到新详情', async () => {
    const { api, wrapper } = await draft()
    let resolveAction!: (value: { ok: boolean; message: string }) => void
    mocks.runAction.mockReturnValue(new Promise((resolve) => { resolveAction = resolve }))
    const pending = api.runAction(VDFS_ACTION_TEST, { model: 'old-model' })
    api.startNew()
    resolveAction({ ok: true, message: '旧配置通过' })
    await pending
    expect(api.testResult.value).toBeNull()
    wrapper.unmount()
  })

  it('草稿保存回传新 id ⇒ 刷新后选中新资源，不清成空详情', async () => {
    const { api, wrapper } = await draft()
    const created: AdrItem = {
      path: `${MODEL_DIR}/offline`,
      name: 'offline',
      title: '离线 Provider',
      kind: 'model',
      status: '',
      access: 'rw',
      ext: 'form',
    }
    mocks.listAdr.mockResolvedValue({ path: MODEL_DIR, node: dirNode(), items: [created] })
    mocks.readAdr.mockResolvedValue({
      text: JSON.stringify({ name: '离线 Provider', provider: 'openai' }),
    })
    mocks.runAction.mockResolvedValue({
      ok: true,
      message: '已保存',
      data: { adr: created.path },
    })

    await api.runAction('save', { fields: { name: '离线 Provider' }, skip_validation: true })
    await settle()

    expect(api.selectedNode.value?.path).toBe(created.path)
    expect(api.formData.value).toEqual({ name: '离线 Provider', provider: 'openai' })
    wrapper.unmount()
  })

  it('草稿保存回传新 id 但刷新未命中 ⇒ 退出草稿，避免重复新建', async () => {
    const { api, wrapper } = await draft()
    mocks.runAction.mockResolvedValue({
      ok: true,
      message: '已保存',
      data: { adr: `${MODEL_DIR}/not-visible` },
    })

    await api.runAction('save', { fields: { name: '已保存' }, skip_validation: true })

    expect(api.selectedNode.value).toBeNull()
    wrapper.unmount()
  })

  it('在途保存后已换新草稿，旧回执不得清空或选中旧落点', async () => {
    const { api, wrapper } = await draft()
    const firstDraft = api.selectedNode.value
    let resolveAction!: (value: { ok: boolean; data: { adr: string } }) => void
    mocks.runAction.mockReturnValue(new Promise((resolve) => {
      resolveAction = resolve
    }))

    const pending = api.runAction('save', { fields: { name: '旧草稿' } })
    api.startNew()
    await settle()
    const secondDraft = api.selectedNode.value
    expect(secondDraft).not.toBe(firstDraft)

    resolveAction({ ok: true, data: { adr: `${MODEL_DIR}/old` } })
    await pending
    await settle()

    expect(api.selectedNode.value).toBe(secondDraft)
    wrapper.unmount()
  })

  it('失败 ⇒ 草稿留着（用户还在那一页上，可以换个文件重试）', async () => {
    const { api, wrapper } = await draft()
    mocks.runAction.mockResolvedValue({ ok: false, message: '包不合法' })

    const ok = await api.runAction(VDFS_ACTION_IMPORT, { filename: 'bad.zip', b64: 'x' })

    expect(ok).toBe(false)
    expect(api.detailError.value).toBe('包不合法')
    expect(api.selectedNode.value, '失败不得把用户踢出草稿页').not.toBeNull()
    wrapper.unmount()
  })
})

describe('useAdr 节点动作：成功后自动选中新资源', () => {
  it('copy 回传新 id ⇒ 刷新后选中新档案（内置档复制后直接进入编辑）', async () => {
    const original: AdrItem = {
      path: '@vfs/sandbox/strict',
      name: 'strict',
      title: '严格',
      kind: 'sandbox',
      status: 'active',
      access: 'r',
      ext: 'form',
    }
    const copied: AdrItem = {
      path: '@vfs/sandbox/strict-copy',
      name: 'strict-copy',
      title: '严格（副本）',
      kind: 'sandbox',
      status: 'active',
      access: 'rw',
      ext: 'form',
    }
    mocks.listAdr
      .mockResolvedValueOnce({
        path: '@vfs/sandbox',
        node: { ...dirNode(), path: '@vfs/sandbox', name: 'sandbox', title: '沙箱' },
        items: [original],
      })
      .mockResolvedValue({
        path: '@vfs/sandbox',
        node: { ...dirNode(), path: '@vfs/sandbox', name: 'sandbox', title: '沙箱' },
        items: [original, copied],
      })
    const { api, wrapper } = mountHost('@vfs/sandbox')
    await settle()
    await api.select(original)
    expect(api.selectedNode.value?.path).toBe(original.path)

    mocks.runAction.mockResolvedValue({
      ok: true,
      message: '已复制',
      data: { adr: copied.path },
    })
    const ok = await api.runAction('copy')
    await settle()

    expect(ok).toBe(true)
    expect(mocks.runAction).toHaveBeenCalledWith(original.path, 'copy', undefined)
    expect(api.selectedNode.value?.path).toBe(copied.path)
    expect(mocks.readAdr.mock.calls.some(([, path]) => path === copied.path)).toBe(true)
    wrapper.unmount()
  })
})

describe('useAdr 后续动作 select：请求地址与回执地址不同族', () => {
  // 请求地址走虚拟根（@vfs/…），list 回执里的 item.path 是后端解析后的真实挂载根
  // 下的数据地址。本用例用合成的 `/data` 根模拟「与请求地址不同族」，不照抄真实
  // 挂载根名（那是插件的私有真相，前端夹具不该持有）。
  const DATA_ROOT = '/data/agent'
  it('用 list 回执的 `path` 定位新建项并选中（不再拿 @vfs 请求地址拼 id）', async () => {
    const created: AdrItem = {
      path: `${DATA_ROOT}/s9`,
      name: 's9',
      title: '智能体 · s9',
      kind: 'agent',
      status: 'active',
      access: 'rw',
      ext: 'agent',
    }
    mocks.listAdr.mockResolvedValue({
      path: DATA_ROOT,
      node: {
        path: DATA_ROOT,
        name: 'agent',
        title: '智能体',
        kind: 'dir',
        status: 'active',
        access: 'l',
      },
      items: [created],
    })
    const { api, wrapper } = mountHost('@vfs/agent')
    await settle()

    await api.applyEffects([{ kind: 'refresh-list' }, { kind: 'select', id: 's9' }])
    await settle()

    expect(api.selectedNode.value?.path).toBe(created.path)
    wrapper.unmount()
  })

  it('地址落进 `id` 槽位时按地址定位（不得拿当前目录去拼一个地址）', async () => {
    // 新建智能体的回执给的是**完整地址**（`vdfs.write` 的 `adr`）。调用方把它塞进
    // `id`（契约上是「相对当前目录的名字」）时，旧实现会拼出
    // `<cwd>/<完整地址>` 这种永远对不上的路径，于是新建完停在
    // 「已执行，但未能在列表中定位目标」——列表里明明已经有那一项。
    const ADDR = '@vfs/agent'
    const created: AdrItem = {
      path: `${ADDR}/s9`,
      name: 's9',
      title: '智能体 · s9',
      kind: 'agent',
      status: 'active',
      access: 'rw',
      ext: 'agent',
    }
    mocks.listAdr.mockResolvedValue({
      path: ADDR,
      node: {
        path: ADDR,
        name: 'agent',
        title: '智能体',
        kind: 'dir',
        status: 'active',
        access: 'l',
      },
      items: [created],
    })
    const { api, wrapper } = mountHost(ADDR)
    await settle()

    await api.applyEffects([{ kind: 'refresh-list' }, { kind: 'select', id: created.path }])
    await settle()

    expect(api.selectedNode.value?.path).toBe(created.path)
    wrapper.unmount()
  })
})

describe('useAdr 后续动作 reveal：文件详情落在父目录 + 选中项', () => {
  it('相对 `id` 按当前选中节点拼地址，再拆成父目录与选中项交给宿主', async () => {
    const agent: AdrItem = {
      path: '@vfs/agent/s1',
      name: 's1',
      title: '助手',
      kind: 'agent',
      status: 'active',
      access: 'rw',
      ext: 'agent',
    }
    mocks.listAdr.mockResolvedValue({
      path: '@vfs/agent',
      node: {
        path: '@vfs/agent',
        name: 'agent',
        title: '智能体',
        kind: 'dir',
        status: 'active',
        access: 'l',
      },
      items: [agent],
    })
    const onOpen = vi.fn()
    const { api, wrapper } = mountHost('@vfs/agent', undefined, { onOpen })
    await settle()
    await api.select(agent)

    await api.applyEffects([{ kind: 'reveal', id: 'definition' }])

    // 文件没有独立地址页：宿主拿到的是智能体目录 + `?select=definition`。
    expect(onOpen).toHaveBeenCalledWith('@vfs/agent/s1', 'definition', false)
    wrapper.unmount()
  })
})

describe('useAdr 后续动作 open：进下一级是「浏览内部」，不是「打开这一项」', () => {
  it('★ open-container 带 browse 交给宿主（地址页缺省语义是打开这一项）', async () => {
    const agent: AdrItem = {
      path: '@vfs/agent/s1',
      name: 's1',
      title: '助手',
      kind: 'agent',
      status: 'active',
      access: 'rw',
      ext: 'agent',
    }
    mocks.listAdr.mockResolvedValue({
      path: '@vfs/agent',
      node: {
        path: '@vfs/agent',
        name: 'agent',
        title: '智能体',
        kind: 'dir',
        status: 'active',
        access: 'l',
      },
      items: [agent],
    })
    const onOpen = vi.fn()
    const { api, wrapper } = mountHost('@vfs/agent', undefined, { onOpen })
    await settle()
    await api.select(agent)

    await api.applyEffects([{ kind: 'open' }])

    expect(onOpen).toHaveBeenCalledWith('@vfs/agent/s1', undefined, false, true)
    wrapper.unmount()
  })
})

describe('useAdr 节点视图就地收敛（智能体运行态）', () => {
  const AGENT_DIR = '@vfs/agent'

  function agentItem(status: string): AdrItem {
    return {
      path: `${AGENT_DIR}/s1`,
      name: 's1',
      title: '智能体 · s1',
      kind: 'agent',
      status,
      access: 'rw',
      ext: 'agent',
      // 清单分发补上的呈现字段：视图里没有它，就地收敛不得把它抹掉
      schema: { binding: 'option', sections: [] },
    }
  }

  it('运行态帧按地址就地落地：状态立刻变「进行中」，且**不重拉**目录', async () => {
    mocks.listAdr.mockResolvedValue({
      path: AGENT_DIR,
      node: { path: AGENT_DIR, name: 'agent', title: '智能体', kind: 'dir', status: 'active', access: 'l' },
      items: [agentItem('active')],
    })
    const { api, wrapper } = mountHost(AGENT_DIR)
    await settle()
    const listCallsAfterMount = mocks.listAdr.mock.calls.length

    emitChange({
      path: `${AGENT_DIR}/s1`,
      data: { name: 's1', title: '智能体 · s1', kind: 'agent', status: 'working', access: 'rw', ext: 'agent' },
    })
    await settle()

    expect(api.items.value[0].status).toBe('working')
    // 重拉在这里**不是等价替代**：清单读的是持久事实，`working` 不落事实——
    // 重拉只会把「运行中」读回「空闲」，列表状态于是要等收尾才动一次。
    expect(mocks.listAdr.mock.calls.length, '节点视图不得触发目录重拉').toBe(listCallsAfterMount)
    // 视图只声明它负责的自述字段，清单额外挂的呈现字段不能被整体替换抹掉
    expect(api.items.value[0].schema, '清单补上的 schema 不得丢失').toEqual({
      binding: 'option',
      sections: [],
    })
    wrapper.unmount()
  })

  it('收尾帧同样就地收敛（回到空闲），并同步选中项的同一份自述', async () => {
    mocks.listAdr.mockResolvedValue({
      path: AGENT_DIR,
      node: { path: AGENT_DIR, name: 'agent', title: '智能体', kind: 'dir', status: 'active', access: 'l' },
      items: [agentItem('working')],
    })
    const { api, wrapper } = mountHost(AGENT_DIR)
    await settle()
    await api.select(api.items.value[0])
    await settle()

    emitChange({
      path: `${AGENT_DIR}/s1`,
      data: { name: 's1', title: '智能体 · s1', kind: 'agent', status: 'active', access: 'rw', outcome: 'completed' },
    })
    await settle()

    expect(api.items.value[0].status).toBe('active')
    expect(api.selectedNode.value?.status, '选中项与列表项是同一份自述').toBe('active')
    wrapper.unmount()
  })
})

/**
 * 左栏导航图标 —— 后端节点自述是唯一来源
 *
 * 前端不再按 kind / name / config_type 猜图：六个挂载点的 `kind` 都是 `dir`，
 * 过去靠前端字典兜底，新增挂载点时漏改前端就静默退化成整排同款文件夹。
 * 现在图标只能来自后端投影到节点的 `icon`。
 */
describe('useAdr 左栏导航图标（只读 icon）', () => {
  const ROOT_DIR = '@vfs'

  function mountPoint(name: string, title: string, icon: string): AdrNode {
    return {
      path: `${ROOT_DIR}/${name}`,
      name,
      title,
      kind: 'dir',
      status: '',
      access: 'l',
      icon: icon,
    }
  }

  // 夹具用**合成**的挂载名与图标，不照抄真实类别清单（智能体 / 模型 / 子智能体…）：
  // 那样写等于在前端留一份「名字 → 图标」的真相，而图标只该由后端注册、前端只读
  // 节点上的 `icon`。拿合成数据测，才能证明这条链路与类别无关。
  const MOUNTS: Array<[string, string, string]> = [
    ['alpha', '类目一', '<path d="M1 1L2 2"/>'],
    ['beta', '类目二', '<circle cx="12" cy="12" r="10"/>'],
    ['gamma', '类目三', '<rect x="1" y="1" width="8" height="8"/>'],
  ]

  it('后端声明的 icon 流到 navItems，且互不相同', async () => {
    mocks.listAdr.mockResolvedValue({
      path: ROOT_DIR,
      node: { path: ROOT_DIR, name: '', title: '系统', kind: 'dir', status: '', access: 'l' },
      items: MOUNTS.map(([name, title, icon]) => mountPoint(name, title, icon)),
    })

    const { api, wrapper } = mountHost(ROOT_DIR)
    await settle()

    const items = api.navItems.value
    expect(items).toHaveLength(MOUNTS.length)
    expect(items.every((it) => Boolean(it.icon))).toBe(true)
    expect(new Set(items.map((it) => it.icon)).size).toBe(items.length)
    wrapper.unmount()
  })

  it('卡片与左栏取同一张自报图标', async () => {
    mocks.listAdr.mockResolvedValue({
      path: ROOT_DIR,
      node: { path: ROOT_DIR, name: '', title: '系统', kind: 'dir', status: '', access: 'l' },
      items: MOUNTS.map(([name, title, icon]) => mountPoint(name, title, icon)),
    })

    const { api, wrapper } = mountHost(ROOT_DIR)
    await settle()

    const byKey = new Map(api.navItems.value.map((it) => [it.key, it.icon]))
    for (const [name, , icon] of MOUNTS) {
      expect(cardIconOf(mountPoint(name, name, icon))).toBe(byKey.get(name))
    }
    wrapper.unmount()
  })

  it('左栏项只有「后端自报的图标」这一处可选呈现：没有直达路由这类旁路', async () => {
    // 左栏项只有「数据地址导航」这一种行为：没有任何「另开一条路由」的旁路。
    // （直达路由这类机制若回来，这里会红：它是第二套界面与第二套数据入口。）
    mocks.listAdr.mockResolvedValue({
      path: ROOT_DIR,
      node: { path: ROOT_DIR, name: '', title: '系统', kind: 'dir', status: '', access: 'l' },
      items: [
        mountPoint('chat', '群聊', '<path d="M1 1L2 2"/>'),
        mountPoint('agent', '智能体', '<circle cx="1" cy="1" r="1"/>'),
      ],
    })

    const { api, wrapper } = mountHost(ROOT_DIR)
    await settle()

    const items = api.navItems.value
    expect(items.map((it) => it.key)).toEqual(['chat', 'agent'])
    for (const item of items) {
      expect(Object.keys(item).sort()).toEqual(['active', 'icon', 'key', 'label'])
    }
    wrapper.unmount()
  })
})

/**
 * 挂载层左栏（回归：冷启动落在 `<根>/agent` 之后，左栏不得是空的）
 *
 * ## 坏掉的是什么
 *
 * 冷启动落点是**智能体目录** `<根>/agent`（见 `router/coldStart.spec.ts`）。而智能体
 * 是**叶子**节点（`AdrNode::file(..., READ_WRITE)`，没有 `l` 位，`isAdrDir` 为假），
 * 于是「左栏 = 绑定地址的子目录」直译出来的结果是**空**的：用户打开应用看不到任何
 * 类别（模型 / 技能 / MCP…），也没有入口去别处——只能靠左上角那个语义含糊的「返回」。
 *
 * ## 修法
 *
 * 挂载层（`<根>` 的**直接子节点**）的左栏回到**类别清单**（根的子目录，当前挂载
 * 高亮），点一下 = 换类别页。判据纯从地址结构导出，前端不持有任何类别清单。
 *
 * ⚠️ 下面第二条钉住「判据不得波及资源根」：根页仍然是「左栏 = 六个挂载点、点一下
 * 就地切换当前目录」（不产生新页面）——两种形态只差「这一栏的东西住在谁的下面」。
 */
describe('useAdr 挂载层左栏（类别清单）', () => {
  const ROOT = '@vfs'
  const AGENT = `${ROOT}/agent`
  const INNER = `${AGENT}/s1`

  /** 形状照抄后端 `AdrNode::dir(...)`：`kind` 恒为 `dir`，身份只有 name / title */
  function mountPoint(name: string, title: string): AdrNode {
    return { path: `${ROOT}/${name}`, name, title, kind: 'dir', status: '', access: 'l' }
  }

  /** 智能体节点形状照抄后端 `agent_node`：叶子（`rw`，没有 `l`） */
  function agentNode(id: string, title: string): AdrNode {
    return {
      path: `${AGENT}/${id}`,
      name: id,
      title,
      kind: 'agent',
      status: 'active',
      access: 'rw',
      ext: 'agent',
    }
  }

  /** 按目录分发响应（同一个 mock 服务左栏与中栏两次列目录） */
  function routes() {
    mocks.listAdr.mockImplementation(async (_reason: string, dir: string) => {
      if (dir === ROOT) {
        return {
          path: ROOT,
          node: { path: ROOT, name: '', title: '系统', kind: 'dir', status: '', access: 'l' },
          items: [mountPoint('agent', '智能体'), mountPoint('model', '模型')],
        }
      }
      if (dir === AGENT) {
        return {
          path: AGENT,
          node: {
            path: AGENT,
            name: 'agent',
            title: '智能体',
            kind: 'dir',
            status: '',
            access: 'l',
            new_type: { ext: 'agent', title: '智能体' },
          },
          items: [agentNode('s1', '第一段对话')],
        }
      }
      // 智能体内部（挂载之下）：仍按「左栏 = 该地址的子目录」走
      return {
        path: dir,
        node: { path: dir, name: 's1', title: '第一段对话', kind: 'dir', status: '', access: 'lt' },
        items: [
          {
            path: `${INNER}/message`,
            name: 'message',
            title: '转写',
            kind: 'messages',
            status: '',
            access: 'l',
          },
        ],
      }
    })
  }

  it('挂载层：左栏 = 类别清单（根的子目录），当前挂载高亮；中栏仍是该挂载的内容', async () => {
    routes()
    const { api, wrapper } = mountHost(AGENT)
    await settle()

    expect(api.atMountLevel.value, '`<根>` 的直接子节点 = 挂载层').toBe(true)
    expect(
      api.navItems.value.map((it) => it.key),
      '左栏必须是类别清单（空左栏 = 用户无处可去）',
    ).toEqual(['agent', 'model'])
    expect(
      api.navItems.value.find((it) => it.key === 'agent')?.active,
      '当前挂载必须高亮',
    ).toBe(true)

    // 中栏 = 该挂载自身的内容（智能体列表），不是根的内容
    expect(api.cwd.value).toBe(AGENT)
    expect(api.items.value.map((it) => it.name)).toEqual(['s1'])
    wrapper.unmount()
  })

  it('资源根不受波及：仍是「左栏 = 六个挂载点 + 就地切换当前目录」', async () => {
    routes()
    const { api, wrapper } = mountHost(ROOT)
    await settle()

    expect(api.atMountLevel.value, '根不是挂载层（它是类别层本身）').toBe(false)
    // 根页缺省选中第一个子目录（后端 order 决定），中栏即该类别的内容
    expect(api.selectedName.value).toBe('agent')
    expect(api.cwd.value).toBe(AGENT)
    wrapper.unmount()
  })

  it('挂载之下（深入一层）⇒ 判据失效，左栏回到该地址的子目录', async () => {
    routes()
    const { api, wrapper } = mountHost(INNER)
    await settle()

    expect(api.atMountLevel.value, '两级之下不是挂载层').toBe(false)
    expect(api.navItems.value.map((it) => it.key)).toEqual(['message'])
    wrapper.unmount()
  })
})

/**
 * 列表检索入口的可见性**由服务端声明**（`node.search`）。
 *
 * 前端不再自判「条目够不够多」：那是一条阈值，各前端各判一份必然分叉；且
 * 「有内容就给搜索框」会让用户把它读成「可以搜库」（它只筛当前这页已加载的条目）。
 * provider 可覆盖机制阀值（`AdrNode::search`），响应里因此总是明确布尔。
 */
describe('useAdr 列表检索入口（服务端声明 `search`）', () => {
  /** 目录节点带服务端声明；`undefined` = 未表态（`stat` 上就是如此） */
  function listWith(items: AdrNode[], search: boolean | undefined) {
    mocks.listAdr.mockResolvedValue({
      path: MSG_DIR,
      node: { ...msgNode('__dir'), access: 'l', ext: undefined, search },
      items,
    })
  }

  it('声明 true 才启用；未表态 / false 一律不启用', async () => {
    listWith([msgNode('m1')], undefined)
    const a = mountHost(MSG_DIR)
    await settle()
    expect(a.api.searchable.value, '未声明的功能不自己长出来').toBe(false)
    a.wrapper.unmount()

    vi.resetAllMocks()
    mocks.subscribeAdrChanged.mockReturnValue(() => {})
    listWith([msgNode('m1')], false)
    const b = mountHost(MSG_DIR)
    await settle()
    expect(b.api.searchable.value, '服务端明确不启用').toBe(false)
    b.wrapper.unmount()
  })

  it('声明 true 时筛选是纯投影：只筛已加载条目的名称 / 标题 / 描述 / 标签', async () => {
    listWith([msgNode('m1', '苹果'), msgNode('m2', '香蕉')], true)
    const { api, wrapper } = mountHost(MSG_DIR)
    await settle()

    expect(api.searchable.value).toBe(true)
    api.filter.value = '香'
    await nextTick()
    expect(api.filteredItems.value.map((n) => n.name)).toEqual(['m2'])
    // 底层数据与游标不动（筛选不是重读）
    expect(api.items.value.map((n) => n.name)).toEqual(['m1', 'm2'])
    expect(api.filterEmpty.value).toBe(false)
    wrapper.unmount()
  })

  it('入口从启用变为不启用时清掉筛选词（否则列表被一个看不见的词过滤）', async () => {
    vi.useFakeTimers()
    try {
      listWith([msgNode('m1', '苹果'), msgNode('m2', '香蕉')], true)
      const { api, wrapper } = mountHost(MSG_DIR)
      await settle()
      api.filter.value = '香'
      await nextTick()
      expect(api.filteredItems.value).toHaveLength(1)

      // 服务端收回入口（换到条目很少的目录 / provider 覆盖），重拉收敛
      listWith([msgNode('m1', '苹果'), msgNode('m2', '香蕉')], false)
      emitChange({ path: MSG_DIR })
      await vi.advanceTimersByTimeAsync(500)
      await settle()

      expect(api.searchable.value).toBe(false)
      expect(api.filter.value, '看不见的筛选词必须清掉').toBe('')
      expect(api.filteredItems.value).toHaveLength(2)
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })
})

/**
 * 深链选中（路由 `?select=<末段名>`）：打开文件的唯一形态 =「父目录 + 选中项」。
 *
 * 三条判据都不是「选中了没有」这么简单：
 *
 * 1. **当前目录定在绑定地址自身**——三栏的缺省是「选第一个子目录」，不钉住的话
 *    文件所在的那一层根本不在中栏里；
 * 2. **只应用一次**——刷新收敛（重同步 / 轮末）不得把用户随后自己选的目录抢回深链
 *    目标；
 * 3. **不在有界列表里也要能选中**——打开旧智能体里一个很早之前的文件时，那一项
 *    可能落在更早的页里；按地址 `stat` 一次比「先加载到它」便宜得多。
 */
describe('useAdr 深链选中（`?select=`：父目录 + 选中项）', () => {
  const WORKDIR = `@vfs/agent/abc/workdir`
  const DOCS = `${WORKDIR}/docs`

  function subdir(name: string): AdrNode {
    return {
      path: `${WORKDIR}/${name}`,
      name,
      title: name,
      kind: 'dir',
      status: 'active',
      access: 'l',
    }
  }

  function file(name: string): AdrNode {
    return {
      path: `${WORKDIR}/${name}`,
      name,
      title: name,
      kind: 'file',
      status: 'active',
      access: 'r',
      ext: 'text',
    }
  }

  /** 按**被请求的地址**回答（导航层与内容层共用同一个入口，不能按调用次序排） */
  function serves(map: Record<string, AdrNode[]>) {
    mocks.listAdr.mockImplementation(async (pathOrReason: string, maybePath?: string) => {
      const path = maybePath ?? pathOrReason
      return {
        path,
        node: { path, name: path.split('/').pop() ?? '', kind: 'dir', access: 'l' },
        items: map[path] ?? [],
      }
    })
  }

  it('★ 当前目录定在绑定地址自身，并选中深链指向的文件', async () => {
    serves({ [WORKDIR]: [subdir('docs'), file('README.md')], [DOCS]: [] })

    const select = ref<string | null>('README.md')
    const { api, wrapper } = mountHost(WORKDIR, select)
    await settle()

    expect(api.cwd.value, '不得被「缺省第一个子目录」抢走').toBe(WORKDIR)
    expect(api.selectedNode.value?.path).toBe(`${WORKDIR}/README.md`)
    expect(
      api.navItems.value.some((i) => i.active),
      '当前目录就是绑定地址自身 ⇒ 左栏没有高亮项',
    ).toBe(false)

    wrapper.unmount()
  })

  it('目标不在本页（有界列表 / 很早的文件）⇒ 按地址 stat 一次，仍选中它', async () => {
    serves({ [WORKDIR]: [subdir('docs')], [DOCS]: [] })
    mocks.statAdr.mockResolvedValue(file('old.md'))

    const select = ref<string | null>('old.md')
    const { api, wrapper } = mountHost(WORKDIR, select)
    await settle()
    await settle()

    expect(mocks.statAdr).toHaveBeenCalledWith(READBACK_REASON.VDFS_BROWSER, `${WORKDIR}/old.md`)
    expect(api.selectedNode.value?.path).toBe(`${WORKDIR}/old.md`)

    wrapper.unmount()
  })

  it('形状不对的选中项（带分隔符 / 上跳）一律当作没选中，落到目录页', async () => {
    serves({ [WORKDIR]: [subdir('docs')], [DOCS]: [] })

    const select = ref<string | null>('../etc/passwd')
    const { api, wrapper } = mountHost(WORKDIR, select)
    await settle()

    expect(api.cwd.value).toBe(DOCS)
    expect(api.selectedNode.value).toBeNull()
    expect(mocks.statAdr, '不拿一个能拼出界外地址的字符串去读').not.toHaveBeenCalled()

    wrapper.unmount()
  })

  it('用户点了左栏 ⇒ 离开到达态；之后的重载不把路由里的选中项重放回来', async () => {
    serves({ [WORKDIR]: [subdir('docs'), file('README.md')], [DOCS]: [] })

    const select = ref<string | null>('README.md')
    const { api, wrapper } = mountHost(WORKDIR, select)
    await settle()
    expect(api.selectedNode.value?.path).toBe(`${WORKDIR}/README.md`)

    await api.selectDir('docs')
    expect(api.cwd.value).toBe(DOCS)

    await api.reload()
    expect(api.cwd.value, '用户的选择比路由里那次到达更能代表他现在想看的东西').toBe(DOCS)
    expect(api.selectedNode.value).toBeNull()

    wrapper.unmount()
  })

  it('只有选中项变（地址没变）⇒ 重新落位，但不重换订阅', async () => {
    serves({
      [WORKDIR]: [subdir('docs'), file('README.md'), file('CHANGELOG.md')],
      [DOCS]: [],
    })

    const select = ref<string | null>('README.md')
    const { api, wrapper } = mountHost(WORKDIR, select)
    await settle()
    expect(mocks.subscribeAdrChanged).toHaveBeenCalledTimes(1)

    select.value = 'CHANGELOG.md'
    await settle()

    expect(api.cwd.value).toBe(WORKDIR)
    expect(api.selectedNode.value?.path).toBe(`${WORKDIR}/CHANGELOG.md`)
    expect(mocks.subscribeAdrChanged, '地址没变 ⇒ 订阅范围没变').toHaveBeenCalledTimes(1)

    wrapper.unmount()
  })
})

/**
 * 进入下一级再返回的选中恢复：选中态属于工作台，不属于 URL。
 *
 * 之前把智能体名写进 `?select=` 看似能恢复，实际改写了当前历史条目，返回键的来源
 * 与焦点落位一起漂移（左栏类别高亮丢失、中栏落到资源根）。这里用工作台自己的
 * 记忆恢复，URL 保持不动。
 */
describe('useAdr 返回选中记忆（进入下一级 → 返回）', () => {
  const AGENT_DIR = '@vfs/agent/memo-return'
  const INNER = `${AGENT_DIR}/workdir`
  const agentItem: AdrItem = {
    path: `${AGENT_DIR}/s1`,
    name: 's1',
    title: 's1',
    kind: 'file',
    status: 'active',
    access: 'r',
    ext: 'agent',
  }

  function serves(map: Record<string, AdrItem[]>) {
    mocks.listAdr.mockImplementation(async (reasonOrPath: string, maybePath?: string) => {
      const path = maybePath ?? reasonOrPath
      return {
        path,
        node: { path, name: path.split('/').pop() ?? '', kind: 'dir', status: '', access: 'l' },
        items: map[path] ?? [],
      }
    })
  }

  it('离开地址页再回来 ⇒ 恢复原智能体，不靠 URL 的 ?select=', async () => {
    serves({ [AGENT_DIR]: [agentItem], [INNER]: [] })
    const { api, wrapper, addrRef } = mountHost(ref(AGENT_DIR))
    await settle()
    await api.select(agentItem)
    expect(api.selectedNode.value?.path).toBe(agentItem.path)

    addrRef.value = INNER
    await settle()
    expect(api.selectedNode.value, '进入下一级 ⇒ 右栏暂时收起').toBeNull()

    addrRef.value = AGENT_DIR
    await settle()
    await settle()
    expect(api.selectedNode.value?.path, '返回 ⇒ 原智能体必须重新选中').toBe(agentItem.path)
    expect(mocks.statAdr, '记忆里的项在当前列表里 ⇒ 不必再 stat').not.toHaveBeenCalled()

    wrapper.unmount()
  })

  /**
   * 打开智能体自己的详情页再返回：地址是 `<智能体>/?select=<子项>`，选中项已经是
   * **新目录**本身（`<智能体>`），而右栏随后换成了子项（definition）。返回上一层时
   * 清理“已不在本页”的选中项**不能**把这一层记住的智能体一起删掉——那正是用户
   * 看到的「从编辑/状态返回后右边变回‘从左侧选择一项’」。
   */
  it('从智能体自己的详情页返回 ⇒ 仍恢复原智能体（清理失效选中不牵连本层记忆）', async () => {
    const definitionItem: AdrItem = {
      path: `${agentItem.path}/definition`,
      name: 'definition',
      title: 'definition',
      kind: 'file',
      status: 'active',
      access: 'rw',
      ext: 'form',
    }
    serves({ [AGENT_DIR]: [agentItem], [agentItem.path]: [definitionItem], [INNER]: [] })
    const selectRef = ref<string | null>(null)
    const { api, wrapper, addrRef } = mountHost(ref(AGENT_DIR), selectRef)
    await settle()
    await api.select(agentItem)

    // 进入智能体自己的详情页：地址是智能体本身 + 选中子项
    addrRef.value = agentItem.path
    selectRef.value = 'definition'
    await settle()
    await settle()
    expect(api.selectedNode.value?.path, '详情页里右栏是子项').toBe(definitionItem.path)

    // 返回：子项不属于上一层目录，但它清理失败不能把智能体的记忆一并忘掉
    addrRef.value = AGENT_DIR
    selectRef.value = null
    await settle()
    await settle()
    expect(api.selectedNode.value?.path, '返回 ⇒ 原智能体必须重新选中').toBe(agentItem.path)

    wrapper.unmount()
  })
})

/**
 * 工作区树只装当前层。这里覆盖按需加载、缓存、失败重试、并发去重、迟到响应、
 * 深层选中与实时刷新；任何一条都不能退化成进入目录时预取整棵树。
 */
describe('useAdr 工作区树按需加载', () => {
  const TREE_PARENT = '@vfs/agent/tree-abc'
  const TREE_ROOT = `${TREE_PARENT}/workdir`
  const workdirItem: AdrItem = {
    path: TREE_ROOT,
    name: 'workdir',
    title: 'workdir',
    kind: 'dir',
    status: '',
    access: 'lt',
    ext: 'dir',
  }
  const dirItem: AdrItem = {
    path: `${TREE_ROOT}/docs`,
    name: 'docs',
    title: 'docs',
    kind: 'dir',
    status: '',
    access: 'lt',
    ext: 'dir',
  }
  const productItem: AdrItem = {
    path: `${TREE_ROOT}/docs/product`,
    name: 'product',
    title: 'product',
    kind: 'dir',
    status: '',
    access: 'lt',
    ext: 'dir',
  }
  const fileItem: AdrItem = {
    path: `${TREE_ROOT}/docs/product/a.md`,
    name: 'a.md',
    title: 'a.md',
    kind: 'file',
    status: '',
    access: 'rw',
    ext: 'text',
  }

  function listResponse(path: string, items: AdrItem[]) {
    return {
      path,
      node: {
        path,
        name: path.split('/').pop() ?? '',
        kind: 'dir',
        status: '',
        access: path === TREE_ROOT ? 'lt' : 'l',
      },
      items,
    }
  }

  function installTreeListing(
    branches: Record<string, AdrItem[]> = {},
    rootItems: AdrItem[] = [dirItem],
  ) {
    mocks.listAdr.mockImplementation(async (_reason: unknown, path: string) =>
      listResponse(path, path === TREE_ROOT ? rootItems : path === TREE_PARENT ? [workdirItem] : branches[path] ?? []),
    )
    return branches
  }

  function callsFor(path: string): number {
    return mocks.listAdr.mock.calls.filter((call) => call[1] === path).length
  }

  it('进入工作区只读当前层，不预取目录子树', async () => {
    installTreeListing()
    const { api, wrapper } = mountHost(TREE_PARENT)
    await settle()
    await settle()

    expect(api.cwd.value).toBe(TREE_ROOT)
    expect(api.treeMode.value).toBe(true)
    expect(api.treeNodes.value).toHaveLength(1)
    expect(api.treeNodes.value[0]).toMatchObject({ item: dirItem, children: [], loaded: false })
    expect(callsFor(dirItem.path)).toBe(0)
    expect(callsFor(productItem.path)).toBe(0)
    wrapper.unmount()
  })

  it('展开只挂直接子项，已加载目录不重复读取', async () => {
    const branches = installTreeListing({ [dirItem.path]: [productItem] })
    const { api, wrapper } = mountHost(TREE_PARENT)
    await settle()
    await settle()

    const pending = api.loadTreeChildren(dirItem.path)
    expect(api.treeNodes.value[0].loading).toBe(true)
    await pending

    expect(api.treeNodes.value[0]).toMatchObject({
      loaded: true,
      loading: false,
      children: [{ item: productItem, children: [], loaded: false }],
    })
    expect(callsFor(dirItem.path)).toBe(1)
    expect(callsFor(productItem.path)).toBe(0)

    await api.loadTreeChildren(dirItem.path)
    expect(callsFor(dirItem.path)).toBe(1)
    expect(branches[dirItem.path]).toEqual([productItem])
    wrapper.unmount()
  })

  it('读取失败与空目录分开，失败节点保留并允许重试', async () => {
    const branches = installTreeListing()
    mocks.listAdr.mockImplementation(async (_reason, path, _opts, onFallback) => {
      if (path === dirItem.path && !branches[path]) {
        onFallback?.(new Error('offline'))
        return listResponse(path, [])
      }
      return listResponse(path, path === TREE_ROOT ? [dirItem] : path === TREE_PARENT ? [workdirItem] : branches[path] ?? [])
    })
    const { api, wrapper } = mountHost(TREE_PARENT)
    await settle()
    await settle()

    await api.loadTreeChildren(dirItem.path)
    expect(api.treeNodes.value[0]).toMatchObject({ loaded: false, loading: false })
    expect(api.treeNodes.value[0].loadError).toContain('offline')

    branches[dirItem.path] = [productItem]
    await api.loadTreeChildren(dirItem.path)
    expect(api.treeNodes.value[0].loaded).toBe(true)
    expect(api.treeNodes.value[0].loadError).toBe('')
    expect(api.treeNodes.value[0].children[0].item.path).toBe(productItem.path)
    wrapper.unmount()
  })

  it('同目录并发展开只发一个请求', async () => {
    installTreeListing()
    let release!: (value: ReturnType<typeof listResponse>) => void
    const gate = new Promise<ReturnType<typeof listResponse>>((resolve) => { release = resolve })
    mocks.listAdr.mockImplementation(async (_reason: unknown, path: string) => {
      if (path === dirItem.path) return gate
      return listResponse(path, path === TREE_ROOT ? [dirItem] : path === TREE_PARENT ? [workdirItem] : [])
    })
    const { api, wrapper } = mountHost(TREE_PARENT)
    await settle()
    await settle()

    const first = api.loadTreeChildren(dirItem.path)
    const second = api.loadTreeChildren(dirItem.path)
    expect(callsFor(dirItem.path)).toBe(1)

    release(listResponse(dirItem.path, [productItem]))
    await Promise.all([first, second])
    expect(api.treeNodes.value[0].children).toHaveLength(1)
    wrapper.unmount()
  })

  it('换目录后迟到的子层响应不得挂回旧树', async () => {
    installTreeListing()
    let release!: (value: ReturnType<typeof listResponse>) => void
    const gate = new Promise<ReturnType<typeof listResponse>>((resolve) => { release = resolve })
    mocks.listAdr.mockImplementation(async (_reason: unknown, path: string) => {
      if (path === dirItem.path) return gate
      return listResponse(path, path === TREE_ROOT ? [dirItem] : path === TREE_PARENT ? [workdirItem] : [])
    })
    const addrRef = ref(TREE_PARENT)
    const { api, wrapper } = mountHost(addrRef)
    await settle()
    await settle()

    const pending = api.loadTreeChildren(dirItem.path)
    addrRef.value = '@vfs/agent/other'
    await settle()
    release(listResponse(dirItem.path, [productItem]))
    await pending
    await settle()

    expect(api.cwd.value).not.toBe(TREE_ROOT)
    expect(api.treeNodes.value).toEqual([])
    wrapper.unmount()
  })

  it('当前层刷新保留已加载分支及其缓存', async () => {
    installTreeListing({ [dirItem.path]: [productItem] })
    const { api, wrapper } = mountHost(TREE_PARENT)
    await settle()
    await settle()
    await api.loadTreeChildren(dirItem.path)

    await api.refresh()
    expect(api.treeNodes.value[0]).toMatchObject({
      loaded: true,
      children: [{ item: productItem, children: [], loaded: false }],
    })
    wrapper.unmount()
  })

  it('已加载目录局部刷新保留更深层的展开缓存', async () => {
    vi.useFakeTimers()
    try {
      const nestedItem: AdrItem = {
        path: `${productItem.path}/nested`,
        name: 'nested',
        title: 'nested',
        kind: 'dir',
        status: '',
        access: 'lt',
        ext: 'dir',
      }
      installTreeListing({
        [dirItem.path]: [productItem],
        [productItem.path]: [nestedItem],
        [nestedItem.path]: [fileItem],
      })
      const { api, wrapper } = mountHost(TREE_PARENT)
      await settle()
      await settle()
      await api.loadTreeChildren(dirItem.path)
      await api.loadTreeChildren(productItem.path)
      await api.loadTreeChildren(nestedItem.path)
      const productCalls = callsFor(productItem.path)
      const nestedCalls = callsFor(nestedItem.path)

      emitChange({ path: `${dirItem.path}/new.md` })
      await vi.advanceTimersByTimeAsync(500)
      await settle()

      expect(callsFor(dirItem.path)).toBe(2)
      expect(callsFor(productItem.path)).toBe(productCalls)
      expect(callsFor(nestedItem.path)).toBe(nestedCalls)
      expect(api.treeNodes.value[0].children[0]).toMatchObject({
        loaded: true,
        children: [{
          item: { path: nestedItem.path },
          loaded: true,
          children: [{ item: fileItem }],
        }],
      })
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })

  it('深层文件选中后，当前目录刷新不得清空正文', async () => {
    vi.useFakeTimers()
    try {
      installTreeListing({
        [dirItem.path]: [productItem],
        [productItem.path]: [fileItem],
      })
      mocks.readAdr.mockResolvedValue({ path: '', text: '# 正文', binary: false, size: 8 })
      const { api, wrapper } = mountHost(TREE_PARENT)
      await settle()
      await settle()

      await api.select(fileItem)
      await settle()
      expect(api.selectedNode.value?.path).toBe(fileItem.path)
      expect(api.nodeText.value).toBe('# 正文')

      emitChange({ path: TREE_ROOT })
      await vi.advanceTimersByTimeAsync(500)
      await settle()

      expect(api.selectedNode.value?.path).toBe(fileItem.path)
      expect(api.nodeText.value).toBe('# 正文')
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })

  it('实时变更只刷新实际受影响的已加载目录', async () => {
    vi.useFakeTimers()
    try {
      installTreeListing({
        [dirItem.path]: [productItem],
        [productItem.path]: [fileItem],
      })
      const { api, wrapper } = mountHost(TREE_PARENT)
      await settle()
      await settle()
      await api.loadTreeChildren(dirItem.path)
      await api.loadTreeChildren(productItem.path)
      const rootCalls = callsFor(TREE_ROOT)
      const productCalls = callsFor(productItem.path)

      emitChange({ path: fileItem.path })
      await vi.advanceTimersByTimeAsync(500)
      await settle()

      expect(callsFor(TREE_ROOT)).toBe(rootCalls)
      expect(callsFor(productItem.path)).toBe(productCalls + 1)
      wrapper.unmount()
    } finally {
      vi.useRealTimers()
    }
  })

  it('返回工作区时用 stat 恢复深层记忆项，并补齐尚未加载的祖先', async () => {
    installTreeListing({
      [dirItem.path]: [productItem],
      [productItem.path]: [fileItem],
    })
    mocks.statAdr.mockResolvedValue(fileItem)
    const addrRef = ref(TREE_PARENT)
    const { api, wrapper } = mountHost(addrRef)
    await settle()
    await settle()
    await api.select(fileItem)
    await settle()

    addrRef.value = '@vfs/agent/other'
    await settle()
    addrRef.value = TREE_PARENT
    await settle()
    await settle()

    expect(mocks.statAdr).toHaveBeenCalledWith(READBACK_REASON.VDFS_BROWSER, fileItem.path)
    expect(api.selectedNode.value?.path).toBe(fileItem.path)
    expect(api.treeNodes.value[0].children[0].children[0].item.path).toBe(fileItem.path)
    wrapper.unmount()
  })
})

/**
 * `cwdAddr` —— 当前目录自述**对应哪个地址**。
 *
 * 「能不能新建 / 是不是智能体空间 / 树形态」全都按目录自述判，而换目录时 `cwd`
 * 立刻变、旧自述立即清空，新自述要等 `refresh()` 回来。两者错位的那一拍若无人记录，
 * 消费方就会把上一栏的自述套到这一栏（真实事故：进入智能体后点开 `message`，工作台拿智能体节点的
 * `new_type.ext = agent` 把 `<aid>/message` 声明成了「当前智能体空间」）。
 *
 * 这里只钉住**登记**这一半：`cwdAddr` 必须等于本次 list 回执的 `path`，而不是
 * 请求发起时的 `cwd`（回执才是自述的来源）。「拿它拒绝套用」那一半在
 * `AdrWorkbench.spec.ts` 的「当前空间声明」里。
 */
describe('cwdAddr：目录自述的来源地址', () => {
  it('等于 list 回执的 path（自述与请求同源登记）', async () => {
    mocks.listAdr.mockImplementation(async (_reason: unknown, path: string) => ({
      path,
      node: { ...msgNode('__dir'), access: 'l', ext: undefined },
      items: [],
    }))

    const { api, wrapper } = mountHost(MSG_DIR)
    await settle()

    expect(api.cwdAddr.value).toBe(MSG_DIR)
    wrapper.unmount()
  })

  it('换地址时立即清空旧自述，回执到了才对齐', async () => {
    // 到达 `sub` 的那次 list 先扣住不回，好把「错位的那一拍」固定住看。
    const gates: Array<() => void> = []
    let gated = true
    mocks.listAdr.mockImplementation(async (_reason: unknown, path: string) => {
      if (gated && path !== MSG_DIR) await new Promise<void>((resolve) => gates.push(resolve))
      return {
        path,
        node: { ...msgNode('__dir'), access: 'l', ext: undefined },
        // 不给子目录 ⇒ 三栏不自动落位（`refreshNav` 缺省会选第一个子目录），
        // `cwd` 就恒等于绑定地址，错位才看得见。
        items: [],
      }
    })

    const addrRef = ref(MSG_DIR)
    const { api, wrapper } = mountHost(addrRef)
    await settle()
    expect(api.cwdAddr.value).toBe(MSG_DIR)

    addrRef.value = `${MSG_DIR}/sub`
    await nextTick()
    expect(api.cwd.value).toBe(`${MSG_DIR}/sub`)
    // 这一拍旧自述已清空；消费方靠「两者不等」拒绝把上一份自述套到新目录。
    expect(api.cwdAddr.value, '旧自述不得继续冒充新目录').toBe('')

    // 放行：此后（含被扣住的那几条）一律直接回执
    gated = false
    for (const open of gates) open()
    await settle()
    await settle()
    expect(api.cwdAddr.value, '回执到了就对齐').toBe(`${MSG_DIR}/sub`)
    wrapper.unmount()
  })
})

describe('useAdr 新建落点与失效地址（表单族同类问题）', () => {
  it('新建回执只给 adr 时按完整地址定位（不再只按名字找）', async () => {
    const created: AdrItem = {
      path: '@vfs/skill/pdf-extract',
      name: 'pdf-extract',
      title: 'PDF 提取',
      kind: 'file',
      status: '',
      access: 'rw',
    }
    // 第一次 list = 进目录（空），写完 refresh = 已含新条目
    mocks.listAdr
      .mockResolvedValueOnce({
        path: '@vfs/skill',
        node: {
          ...msgNode('__dir'),
          access: 'l',
          ext: undefined,
          new_type: { ext: 'skill', title: '技能', direct: true },
        },
        items: [],
      })
      .mockResolvedValue({
        path: '@vfs/skill',
        node: {
          ...msgNode('__dir'),
          access: 'l',
          ext: undefined,
          new_type: { ext: 'skill', title: '技能', direct: true },
        },
        items: [created],
      })
    const { api, wrapper } = mountHost('@vfs/skill')
    await settle()

    // 访问层保证 write 回执带 adr；dir 型新建的 name 可能为空
    mocks.writeAdr.mockResolvedValue({ adr: created.path, created: true })
    await api.startNew()
    await settle()

    expect(api.selectedNode.value?.path, '回执给的是可路由地址，按地址落点').toBe(created.path)
    wrapper.unmount()
  })

  it('草稿保存的落点同样按回执 adr 定位（两条新建路径同一判据）', async () => {
    const created: AdrItem = {
      path: '@vfs/skill/new-from-draft',
      name: 'new-from-draft',
      title: '新技能',
      kind: 'file',
      status: '',
      access: 'rw',
    }
    const dir = {
      path: '@vfs/skill',
      node: {
        ...msgNode('__dir'),
        access: 'l',
        ext: undefined,
        new_type: { ext: 'skill', title: '技能' },
      },
      items: [created],
    }
    mocks.listAdr.mockResolvedValue(dir)
    const { api, wrapper } = mountHost('@vfs/skill')
    await settle()
    await api.startNew()
    await settle()

    mocks.writeAdr.mockResolvedValue({ adr: created.path, created: true })
    await api.saveFields({ name: '新技能' })
    await settle()
    expect(api.selectedNode.value?.path).toBe(created.path)
    wrapper.unmount()
  })

  it('绑定地址整份读不出来才判 addressBroken，目录里还有条目时只是临时故障', async () => {
    const dir = {
      path: MSG_DIR,
      node: { ...msgNode('__dir'), access: 'l', ext: undefined },
      items: [msgNode('m1')],
    }
    mocks.listAdr.mockImplementation(
      async (_reason: unknown, path: string, _opts: unknown, onError?: (e: Error) => void) => {
        onError?.(new Error('智能体不存在'))
        return { ...dir, path }
      },
    )
    const { api, wrapper } = mountHost(MSG_DIR)
    await settle()
    expect(api.addressBroken.value, '有条目 ⇒ 还能导航，不是死胡同').toBe(false)

    mocks.listAdr.mockImplementation(
      async (_reason: unknown, path: string, _opts: unknown, onError?: (e: Error) => void) => {
        onError?.(new Error('智能体不存在'))
        return { ...dir, path, items: [] }
      },
    )
    await api.refresh()
    await settle()
    expect(api.addressBroken.value, '读失败且无条目 ⇒ 页面必须给出出口').toBe(true)
    wrapper.unmount()
  })
})
