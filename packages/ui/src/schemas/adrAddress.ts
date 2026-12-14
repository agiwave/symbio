/**
 * ADR 地址换算 —— 「浏览器地址 ↔ 数据地址」的**唯一来源**
 *
 * 数据地址（`<方案>://agent/abc`）与浏览器地址（`/agent/abc`）是两个概念：
 * 前者是资源地址空间（控件只认它），后者只是路由的承载形式——浏览器地址就是
 * VAP 地址去掉 `<方案>://` 后的相对路径。换算规则原先内联在 `views/AdrView.vue`
 * 里——那里是路由宿主，装配多、依赖多（vue-router / store / 子组件），换算规则
 * 因此**测不到**。搬到这里之后规则与实现同处，回归由
 * `schemas/__tests__/adrAddress.spec.ts` 钉住。
 *
 * ## 三条规则
 *
 * 1. **相对路径 → 数据地址**：空 → 根锚点；否则 `<根>/<rel>`。
 *    vue-router 的 `:dir(.*)*` 参数在**多级**时给数组、单级时给字符串、缺省时给
 *    空串，这里统一收口，调用方不必分辨。
 * 2. **数据地址 → 浏览器地址**：根 → `/`；根之下 → `/<rel>`。
 *    ⚠️ 非虚拟地址（不在根之下）**一律兜底 `/`**，绝不把外来地址拼进 URL——
 *    拼错的地址会静默打开一个空页面。
 * 3. **深地址判定**：`/<something>` 才是深地址，但深地址 ≠ 该显示返回键——
 *    冷启动 `replace` 落点也是深地址却没有来源页；**一级类别页**（`/<挂载名>`，
 *    左栏切类别得到）虽有来源页，也不是「进入子页」。返回键判据见 `shouldShowBack`。
 *
 * 根叫什么不归本文件：一律读 [`adrRoot`]（启动期经空地址 `vdfs.read` 引导）。
 *
 * 规范：../../../../docs/003-design/010-ADR前端页面规范.md（路由宿主只做承载）
 */

import { isUnderAdrRoot, adrRoot, adrRootRel } from './adrRoot'
import { adrBase, adrJoin, adrParent } from './adr'

/** 首页的浏览器地址（VAP 方案根本身） */
export const ADR_HOME_PATH = '/'

/**
 * 路由参数（相对路径）→ 数据地址。
 *
 * `:dir(.*)*` 的取值有三种形态：多级 = `string[]`、单级 = `string`、
 * 缺省 = `''`。这里统一成「相对路径字符串」再拼。
 */
export function adrAddrOf(rel: string | string[] | undefined | null): string {
  const root = adrRoot()
  const joined = Array.isArray(rel)
    ? rel.filter(Boolean).join('/')
    : (rel ?? '').trim()
  // 拼接走唯一规则 `adrJoin`：方案根（`<scheme>://`）后不另加分隔符。
  return joined ? adrJoin(root, joined) : root
}

/**
 * 数据地址 → 浏览器地址。
 *
 * ⚠️ 非虚拟地址兜底 `/`：宁可回首页，也不把外来地址拼进 URL。
 * ⚠️ 根**未引导**时同样兜底：此时前缀判据退化成「以 `/` 开头」，而那正是
 *    **浏览器地址**自己的形状——外来地址会被当成虚拟地址接出去，得到一个
 *    谁也打不开的空页面。判不出虚拟就不是虚拟。
 */
export function adrBrowserPathOf(addr: string): string {
  const root = adrRoot()
  const a = (addr ?? '').trim()
  if (!root || !isUnderAdrRoot(a)) return ADR_HOME_PATH
  const rel = adrRootRel(a) ?? ''
  if (!rel) return ADR_HOME_PATH
  // 首页是 `/`：拼相对路径时不能得到 `//<rel>` 这样的双斜杠。
  const base = ADR_HOME_PATH.endsWith('/') ? ADR_HOME_PATH.slice(0, -1) : ADR_HOME_PATH
  return `${base}/${rel}`
}

/** 控件绑定：**绑哪个目录** + 选中的是它下面哪一项（`null` = 不选） */
export interface AdrBinding {
  addr: string
  select: string | null
}

/**
 * 数据地址是否是**条目地址**（`<根>/<挂载>/<名字>` 恰好两级）。
 *
 * 一级是类别页（`<根>/agent`），三级是类别内部的目录（`<根>/agent/<id>/workdir`）。
 * 只有恰好两级的地址「就是一条资源」，才需要按条目打开。
 */
export function isAdrEntryAddr(addr: string): boolean {
  const root = adrRoot()
  const a = (addr ?? '').trim().replace(/\/+$/, '')
  if (!root || !a || a === root) return false
  const parent = adrParent(a)
  return parent !== root && adrParent(parent) === root
}

/**
 * 浏览器地址 → 控件绑定。
 *
 * 一条规则：**地址页打开的就是那个节点**。
 *
 * - 地址是一条**条目**（`/agent/<id>`、`/model/<名字>`、`/chat/<房间>`）⇒ 绑它的
 *   父目录并把这一项选中。这就是 `?select=` 的同一形态，右栏因此是这一项自己的
 *   详情：智能体是对话页，模型是配置表单。
 * - 带 `dir`（`?dir=1`，由 `open-container` 那种「进入下一级」声明产生）⇒ 明确要
 *   **浏览它的内部**：绑地址本身，中栏列子项。
 * - 其余（根、一级类别页、类别内部更深的地址如 `<id>/workdir`）⇒ 绑地址本身。
 *
 * 为什么不两种条目各写一条规则：那会让同一形状的地址分叉成三种行为（条目当目录、
 * 目录当条目、什么都不显示），用户拿到一条地址无法预料会看到什么。
 */
export function adrBindingOf(
  addr: string,
  opts: { select?: string | null; dir?: boolean } = {},
): AdrBinding {
  const a = (addr ?? '').trim()
  // 深链已给出选中项：它就是这一层的选中项，不再把地址本身当条目。
  const select = (opts.select ?? '').trim() || null
  if (select) return { addr: a, select }
  if (opts.dir) return { addr: a, select: null }
  if (!isAdrEntryAddr(a)) return { addr: a, select: null }
  return { addr: adrParent(a), select: adrBase(a) }
}

/**
 * 是否**深地址页**（`/<…>` 形态，而非首页 `/`）。
 *
 * ⚠️ 这只是「地址形状」判定，**不等于**「该显示返回键」——冷启动 `replace` 落点
 * 也是深地址，却没有来源页可返。要判返回键，用 [`shouldShowBack`]。
 */
export function isAdrDeepPage(path: string): boolean {
  const clean = (path ?? '').split(/[?#]/, 1)[0]
  return clean.startsWith('/') && clean !== ADR_HOME_PATH
}

/**
 * 左上角返回键该不该出现。
 *
 * 三个条件缺一不可：
 * 1. **深地址**（`isAdrDeepPage`）——首页恒不显示；
 * 2. **有 push 来源**——`window.history.state.back` 非空。冷启动落点虽是深地址
 *    （智能体目录），却是 `replace` 进去的、没有上一页，不是「进入子页面」，
 *    因此不显示；
 * 3. **地址深过一级类别页**——`/<挂载名>`（如 `/agent` / `/model`）是**左栏
 *    切类别**得到的平级页面，不是子页。菜单切换本身就是导航，给它配返回键等于
 *    在每条类别之间塞一个无意义的「回上一类」；只有 `/<挂载名>/<…>`（点开
 *    容器 / 智能体 / 工作目录钻进去）才是子页。
 *
 * 第 2、3 条是两件事：只看来源会把「智能体 → 模型」这类平级切换误判成钻入
 * （push 当然有来源），只看段数又会在冷启动落点上误显。两者同时成立才算
 * 「用户从上一个页面钻进了这里」。
 *
 * `hasBackSource` 由调用方从 `window.history.state?.back != null` 求出并传入：
 * 判据本体因此不碰 DOM，可在 `adrAddress.spec.ts` 里直接测。与 `AdrView.goBack`
 * 的兜底判据同源——显示与点击走同一份真相，不会出现「有键却无处可返」。
 *
 * @param path 浏览器地址（传 `route.path` 或 `route.fullPath` 均可，query 不影响段数判定）
 * @param hasBackSource 是否存在真实的 push 来源页
 */
export function shouldShowBack(path: string, hasBackSource: boolean): boolean {
  if (!hasBackSource || !isAdrDeepPage(path)) return false
  // 去掉 query / hash 再数段；空段（`/model/`）不算一级子页。
  const clean = (path ?? '').split(/[?#]/, 1)[0]
  const rel = clean.slice(1)
  return rel.split('/').filter(Boolean).length >= 2
}
