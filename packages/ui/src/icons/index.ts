/**
 * 图标机制的**公共入口** —— 消费方只从这里取
 *
 * 一个图标 = 一个字符串，四种合法形态（内联 SVG 片段 / `vap` 资源地址 /
 * emoji / 前端内置标识）。语法与剪枝见 `./spec`，内置图元见 `./glyphs`，
 * `vap` 取图与缓存见 `./assets`。
 *
 * 消费方的用法只有两种：
 *
 * - **要画**：`<Icon :value="…" />`（`components/common/Icon.vue`）——组件内部
 *   完成形态解析，模板里不出现任何解析分支；
 * - **要搬运**：`iconValueOf(raw)` 只校验「这是不是一个图标」，把原串转交给
 *   渲染件；不要自己拆形态、也不要自己拼 `<svg>`。
 *
 * 本模块**不含组件**：`registry/` 与 `composables/` 可以依赖它而不引入视图
 * （机制审计 M-004 的边界），`Icon.vue` 反过来依赖它。
 */

export {
  ICON_VAP_PREFIX,
  iconSvgOf,
  iconValueOf,
  isEmojiIcon,
  isRemoteIcon,
  normalizeSvg,
  parseIcon,
  type IconForm,
  type ParsedIcon,
} from './spec'
export { ICON_GLYPHS } from './glyphs'
export { clearIconCache, resolveIcon } from './assets'
