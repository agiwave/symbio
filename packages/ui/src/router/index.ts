import { createRouter, createWebHistory } from 'vue-router'
import MainLayout from '../views/MainLayout.vue'
import AdrView from '../views/AdrView.vue'
import { ensureAgentMountDir } from '../services/adrScheme'
import { ADR_HOME_PATH, adrBrowserPathOf } from '../schemas/adrAddress'
import { logger } from '../utils/logger'

const MODULE_TAG = 'router'

/** 打包入口可能落在任意前缀的 `index.html`；它是启动地址，不是资源地址。 */
function isPackagedEntryPath(path: string): boolean {
  return /(?:^|\/)index\.html\/?$/i.test(path)
}

/**
 * 冷启动落点：**恒为智能体目录**（不是资源根）。
 *
 * 「打开应用就开始一段新对话」——冷启动不该落在资源根让用户自己找智能体在哪，
 * 也不该去猜他上次在哪儿（见下）。
 *
 * ## 为什么不再「回到上次浏览的地址」
 *
 * 曾有过一级「有位置记忆 ⇒ 回上次地址」，**已整体下线**（2026-09-28）。它先后
 * 露出两个不可能在本机制内修好的毛病：
 *
 * 1. **判据拿不到真实的入口地址**：打包后的 webview 里 `location.pathname` 不是
 *    `/`，守卫的 `to.path !== '/'` 判据每次提前 return，记忆从未被读过——
 *    现象是「无论上次关在哪，每次都进智能体」；
 * 2. **修好判据之后它反而是"正确地做错事"**：用户退出某智能体内部、重启后又被
 *    送回该智能体——那正是他上次停留的地方，还原**成功了**，只是用户要的不是
 *    这个。缺的是「回到中性位置」的入口，而那属于导航模型，不属于落点机制。
 *
 * 判「该不该回上次」需要一个**稳定的"中性位置"概念**，而 VAP 的地址是分形的
 * （子空间与根空间的挂载名完全同名），纯地址形状分不出两者。与其继续加判据，
 * 不如把这一级去掉：**落点只有智能体目录一个**，行为恒定、可预测。
 *
 * 盘上若残留旧版本的 `symbio.nav`，它已无人读取，不影响启动（不主动清理：
 * 那是用户存储，删别人的键比留着更糟）。
 *
 * 为什么落点要去解析挂载目录而不是写死 `/agent`：智能体挂载段的段名由后端
 * provider 决定（前端零硬编码是全局约定），写死会在段名变更时静默跳到空目录。
 * 解析失败（根清单为空 / 列目录失败）退回 `/`——**降级不能阻断启动**，落在资源
 * 根仍可用，只是少了那一步「已经在智能体里了」的便利。
 *
 * ⚠️ 本函数是 **async，故只能用在导航守卫里，不能用作 `redirect`**：
 * vue-router（5.x 实测）的 `redirect` 返回值类型**不允许 Promise**（写
 * `redirect: () => coldStartPath()` 会直接 `TS2322`）。守卫是它提供的异步口子。
 */
async function coldStartPath(): Promise<string> {
  try {
    // 挂载目录是**数据地址**（`<根>/agent`），浏览器地址换算只有
    // `adrBrowserPathOf` 一处实现——这里曾自己按段裁根锚点，那是第二份实现。
    return adrBrowserPathOf(await ensureAgentMountDir())
  } catch (e) {
    logger.info(MODULE_TAG, 'cold start: agent mount unresolved, falling back to /', e)
    return ADR_HOME_PATH
  }
}

const router = createRouter({
  history: createWebHistory(),
  routes: [
    {
      path: '/',
      component: MainLayout,
      children: [
        // 首页的**落点**（智能体目录，解析失败退资源根）由 `beforeEach` 决定
        // （见 `coldStartPath`）——此处留空路径，由守卫 replace 过去。
        { path: '', component: AdrView, name: 'home' },
        // 浏览器路径 = **VAP 地址去掉 scheme**：`<方案>://agent/abc` ↔ `/agent/abc`。
        // 首页 `/` = 方案根 `<根>` 本身。两者都是同一个 AdrView：它把浏览器地址
        // 换算成**数据地址**绑定给唯一的三栏控件 AdrWorkbench——数据地址与浏览器
        // 地址是两个概念，路由只做承载。
        // :dir 可选 = `<根>` 之下的相对路径（可多级，如 /agent/<id>/workdir），
        // 深链与「浏览内部」push 出来的地址页都由本路由承接。
        { path: ':dir(.*)*', name: 'adr', component: AdrView },
      ],
    },
    // 容器内部的整页入口不再需要：内部结构由 VDFS 的
    // `<id>/<子类别>/<条目>` 寻址承担（钻入 = push 一个地址页，见 ../../../../docs/003-design/009-VDFS规范.md）。
  ],
})

/**
 * 冷启动落地的**唯一实现**：把 `home` 路由镜像到实际落点。
 *
 * ## 判据为什么同时看路由名与路径
 *
 * 打包后的浏览器可能从 `index.html`（甚至 `C:/…/index.html`）启动，那类路径
 * 不是资源地址，必须先静默回首页；否则 `:dir(.*)*` 会把它当成相对地址去打开
 * 一个空页面。首页的判据保留路由名（`home`）与 `/` 两条：名字由本文件配置，
 * 与运行环境的 URL 形状无关；`/` 兜住名字尚未解析的极早期调用。
 *
 * ## 为什么用守卫而不是 `redirect`
 *
 * 落点要**异步**解析（`ensureAgentMountDir` 是一次目录读取），而 vue-router 的
 * `redirect` 不接受 Promise（见 coldStartPath 的注释）。守卫的 `return <path>`
 * 天然支持它返回的 Promise 被 await。
 *
 * `replace: true` 是刻意的：首页不该留在历史里——否则用户按返回键会回到首页，
 * 又被守卫重定向一次，形成「返回键无效」的死循环观感。
 *
 * 只在**首次导航**且落点是首页时介入：其余地址（深链、刷新当前页）是用户
 * 明确所在的位置，不该被落点改写；启动完成后 `/` 就是真正的首页，用户从
 * 任何页面点“回首页”都应停在根，而不是再次被送去智能体目录。
 */
let coldStartPending = true

router.beforeEach(async (to) => {
  // 打包入口不是资源地址：静默回首页，交给冷启动落点，不让它被当成资源路径。
  if (isPackagedEntryPath(to.path)) return { path: ADR_HOME_PATH, replace: true }
  if (!coldStartPending) return true
  // 首次导航落在深链上：那是用户明确打开的地址，放行并结束冷启动窗口，
  // 否则之后的“回首页”会被误当成又一次冷启动。
  if (to.name !== 'home' && to.path !== ADR_HOME_PATH) {
    coldStartPending = false
    return true
  }
  // 先关闭窗口再 await：解析期间若又发生导航，不该启动第二次冷启动。
  coldStartPending = false
  const target = await coldStartPath()
  // 解析失败时落点就是 `/` 本身：再返回一次 `{ path: '/' }` 会自我重定向。
  if (target === to.path) return true
  return { path: target, replace: true }
})

export default router
