// @vitest-environment happy-dom
/**
 * 冷启动落点单测
 *
 * 浏览器路径就是 **VAP 地址去掉 scheme**：`<方案>://agent/abc` ↔ `/agent/abc`，
 * 首页 `/` = 方案根。落点**恒为智能体目录**（不是资源根）。钉住三条，它们
 * **错了都不报错**，只会让用户每次启动被拽去别处：
 *
 * 1. 落到**智能体目录**（由后端挂载点解析，不硬编码段名）；
 * 2. 挂载点解析失败 ⇒ 降级 `/`（**不阻断启动**）；
 * 3. **不还原旧的位置记忆**——「回上次地址」整条已下线（见下）。
 *
 * 另一条同样静默的约定：守卫只在**首次导航且落点为首页**时介入（深链 `/...`
 * 原样放行），且用 `replace` 落点（否则返回键会在 `/` 上死循环）；启动完成后
 * `/` 是真正的首页，用户回首页必须停在根，不能再触发一次落点。
 *
 * ## 「回上次地址」已下线（2026-09-28）
 *
 * 它先后露出两个**不可能在本机制内修好**的毛病，故整体去掉而不是继续加判据：
 *
 * 1. 打包后的 webview 里 `location.pathname` 不是 `/`，守卫的 `to.path !== '/'`
 *    判据每次提前 return ⇒ 记忆从未被读过（现象：每次都进智能体）；
 * 2. 修好判据后它**反而"正确地做错事"**：退出某智能体再重启，又被送回该智能体
 *    ——那正是上次停留的地方，还原成功了，只是用户要的不是这个。
 *
 * 判「该不该回上次」需要一个稳定的**中性位置**概念，而 VAP 地址是分形的
 * （子空间与根空间的挂载名完全同名），纯地址形状分不出两者。
 *
 * ⚠️ 因此下面**必须**有一条用例断言「盘上残留旧记忆也不还原」：老用户升级后
 * localStorage 里仍有 `symbio.nav`，那是本文件唯一能证明功能真关掉了的地方。
 *
 * ## 之所以值得单独测
 *
 * `coldStartPath` 是 **async**，而 vue-router 的 `redirect` 不接受 Promise——
 * 写法稍一变（改回 `redirect: () => coldStartPath()`）就直接 `TS2322`，但
 * **「守卫忘记 return」这类错误类型系统看不见**，运行时表现为「停在空白页」。
 * 故用真 router 跑真实导航。
 *
 * ## 为什么每个用例自带超时
 *
 * 用例要拿一份**全新**的 router（守卫挂在实例上，复用会串状态），于是每个 `it`
 * 都 `vi.resetModules()` + 重新 `import('../index')`——这会把整棵路由 / 视图依赖
 * 图重新实例化一遍，单个用例实测 2.4s。默认 5s 超时**贴着这个量级**：全量并发跑
 * （50 个文件抢 CPU）时就会偶发超时。超时值因此按**这个用例在满负载下的耗时**给，
 * 而不是按它空跑时的耗时给——否则就是一条随机变红的测试，最后一定被人加
 * `retry` 了事。
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

/** 单独跑 2.4s；全量并发下要留足余量（见文件头） */
// 门禁的 vitest 带 coverage 且 72 个文件并发：模块图的重载（resetModules + 动态
// import 整条路由）在这种负载下会远慢于单跑（实测门禁里越过 30s 上限一次）。
// 这是上限不是预期值，放宽只影响「负载尖峰时算不算失败」。
const ROUTER_RELOAD_TIMEOUT = 120_000

const hoisted = vi.hoisted(() => ({
  ensureAgentMountDir: vi.fn(async () => '@vfs/agent'),
  loggerInfo: vi.fn(),
}))

vi.mock('@/services/adrScheme', () => ({
  ensureAgentMountDir: hoisted.ensureAgentMountDir,
  // 路由图里挂着 MainLayout → 首启引导（`stores/onboarding`），它按「类别挂在哪」
  // 判定就绪状态。本用例不触达那条路径，但替身仍是**同一个模块的完整面**——
  // 缺一个导出会让任何一次未来的调用在测试里炸成 `No export is defined`。
  findMountDirByNewTypeExt: vi.fn(async () => null),
}))
vi.mock('@/utils/logger', () => ({
  logger: { info: hoisted.loggerInfo, warn: vi.fn(), error: vi.fn() },
}))

/** 每次取一份**全新**的 router（守卫挂在实例上，复用会串状态） */
async function freshRouter() {
  vi.resetModules()
  // 落点的地址换算走的是**真实现**（`adrBrowserPathOf`），而它读运行期根锚点。
  // 生产里引导在挂载之前（`main.ts` 顶层 await），这里必须先把根登记上——
  // 未引导时判不出虚拟，任何地址都只能兜底回 `/`（那正是它该做的）。
  const { setAdrRoot } = await import('@/schemas/adrRoot')
  setAdrRoot('@vfs')
  const mod = await import('../index')
  return mod.default
}

beforeEach(() => {
  setActivePinia(createPinia())
  localStorage.clear()
  hoisted.ensureAgentMountDir.mockReset()
  hoisted.ensureAgentMountDir.mockResolvedValue('@vfs/agent')
  hoisted.loggerInfo.mockClear()
})

describe('冷启动落点', () => {
  it('落到智能体目录（由后端挂载点解析，不硬编码段名）', async () => {
    const router = await freshRouter()
    await router.push('/')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/agent')
    expect(router.currentRoute.value.query).toEqual({})
    expect(hoisted.ensureAgentMountDir).toHaveBeenCalled()
  }, ROUTER_RELOAD_TIMEOUT)

  /**
   * ★ 「不硬编码段名」的验收：把挂载目录换成另一个段名，落点必须跟着走。
   *
   * 只断言 `=== '/agent'` 的第一条用例证明不了这件事——夹具与断言写的是
   * 同一个词，把落点改回字面量 `/agent` 它照样绿。这条换掉段名，字面量
   * 实现立刻红。
   */
  it('挂载段名换了 ⇒ 落点跟着换（不是把 "agent" 写死在落点里）', async () => {
    hoisted.ensureAgentMountDir.mockResolvedValue('@vfs/chat')
    const router = await freshRouter()
    await router.push('/')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/chat')
  }, ROUTER_RELOAD_TIMEOUT)

  /**
   * ★ 「回上次地址」已下线的**验收用例**。
   *
   * 老用户升级后 localStorage 里仍留着旧版本写下的 `symbio.nav`。这条断言
   * 「即使它在，也一律走智能体目录」——是本文件唯一能证明那级真被去掉的地方。
   * 若有人日后把记忆接回来，这条会红，那正是它该做的。
   */
  it('★ 盘上残留旧位置记忆 ⇒ 一律不还原，仍落智能体目录', async () => {
    localStorage.setItem('symbio.nav', JSON.stringify({ lastPath: '/agent/abc123' }))
    const router = await freshRouter()
    await router.push('/')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/agent')
    // 仍走解析（证明记忆分支真的没了，而不是"恰好解析出同一个值"）
    expect(hoisted.ensureAgentMountDir).toHaveBeenCalled()
  }, ROUTER_RELOAD_TIMEOUT)

  it('挂载点解析失败 ⇒ 降级 / 且不阻断启动', async () => {
    hoisted.ensureAgentMountDir.mockRejectedValue(new Error('根清单为空'))
    const router = await freshRouter()
    await router.push('/')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/')
    expect(hoisted.loggerInfo).toHaveBeenCalled()
  }, ROUTER_RELOAD_TIMEOUT)

  it('深链 /model 不被冷启动落点改写', async () => {
    const router = await freshRouter()
    await router.push('/model')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/model')
    expect(router.currentRoute.value.query).toEqual({})
    expect(hoisted.ensureAgentMountDir).not.toHaveBeenCalled()
  }, ROUTER_RELOAD_TIMEOUT)

  /**
   * 冷启动只在**首次导航**发生。启动完成后 `/` 是真正的首页，不是「再来一次
   * 冷启动」的触发器——否则用户点「回首页 / 去资源根配置」永远停在智能体目录，
   * 绑 `<根>` 的首页（以及它左栏的类别清单）成了不可达页面。
   */
  it('冷启动后显式回首页 ⇒ 停在 `/`，不再被落点改写', async () => {
    const router = await freshRouter()
    await router.push('/')
    await router.isReady()
    expect(router.currentRoute.value.path).toBe('/agent')

    await router.push('/')
    await router.isReady()
    expect(router.currentRoute.value.path).toBe('/')
    // 第二次没有重新解析落点：冷启动窗口已经关闭。
    expect(hoisted.ensureAgentMountDir).toHaveBeenCalledTimes(1)
  }, ROUTER_RELOAD_TIMEOUT)

  it('首次从深链进入后回首页 ⇒ 也停在 `/`（深链不开启冷启动窗口）', async () => {
    const router = await freshRouter()
    await router.push('/model')
    await router.isReady()
    expect(router.currentRoute.value.path).toBe('/model')

    await router.push('/')
    await router.isReady()
    expect(router.currentRoute.value.path).toBe('/')
    expect(hoisted.ensureAgentMountDir).not.toHaveBeenCalled()
  }, ROUTER_RELOAD_TIMEOUT)

  /**
   * 返回键显示的**前提**：冷启动落点是 `replace` 进去的，`history.state.back` 为空
   * ——没有来源页可返，左上角不该显示返回键（`shouldShowBack` 的第二条件）。
   *
   * 用「栈里只有初始项」的真正冷启动来钉：若落点改成 push，`back` 会变成 `/`，
   * 用户按返回键就会在 `/` 与落点之间来回，观感是「返回键无效」。
   */
  it('真正冷启动：落点用 replace 且无上一页 ⇒ history.state.back 为空', async () => {
    window.history.replaceState(null, '', '/')
    const router = await freshRouter()
    await router.push('/')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/agent')
    const state = (router.options.history as unknown as { state?: { back?: string | null } }).state
    expect(state?.back ?? null).toBeNull()
  }, ROUTER_RELOAD_TIMEOUT)

  it('用户 push 进子页 ⇒ history.state.back 指向来源页（返回键该显示）', async () => {
    window.history.replaceState(null, '', '/')
    const router = await freshRouter()
    await router.push('/')
    await router.isReady()
    await router.push('/agent/abc123')

    const state = (router.options.history as unknown as { state?: { back?: string | null } }).state
    expect(state?.back).toBe('/agent')
  }, ROUTER_RELOAD_TIMEOUT)

  /**
   * 以下三条是**回归用例**，对应打包后的浏览器 SPA 里「落点根本没执行」。
   *
   * 真实现场是：打包环境用自定义协议加载资源，`createWebHistory()` 拿到的
   * `location.pathname` **不是 `'/'`**（实测 `/index.html`、`C:/…/index.html`）。
   * 浏览器路径现在就是资源地址，因此这类入口会被 `:dir(.*)*` 当成地址页；
   * 守卫必须先识别打包入口、把落点接回首页，而不是渲染一个空地址页。
   */
  describe('打包环境回归（index.html 不是资源地址）', () => {
    it('index.html 被守卫接回首页，再落到智能体目录', async () => {
      const router = await freshRouter()
      await router.push('/index.html')
      await router.isReady()

      expect(router.currentRoute.value.path).toBe('/agent')
      expect(router.currentRoute.value.query).toEqual({})
    }, ROUTER_RELOAD_TIMEOUT)

    it('Windows 打包路径的 index.html 同样被接回首页', async () => {
      const router = await freshRouter()
      await router.push('/C:/Program Files/Symbio/index.html')
      await router.isReady()

      expect(router.currentRoute.value.path).toBe('/agent')
      expect(router.currentRoute.value.query).toEqual({})
    }, ROUTER_RELOAD_TIMEOUT)

    it('显式导航到具名 home 也能触发落点', async () => {
      const router = await freshRouter()
      await router.push({ name: 'home' })
      await router.isReady()

      expect(router.currentRoute.value.path).toBe('/agent')
    }, ROUTER_RELOAD_TIMEOUT)
  })
})
