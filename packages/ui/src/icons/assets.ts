/**
 * `vap` 图标的取图与缓存 —— 图标机制里**唯一**会发请求的地方
 *
 * 后端可以把图标声明成一条 VDFS 地址（`vap` 方案，`<插件>/<路径>.svg`），图形本体是
 * 那个地址上的文件。消费方不关心这件事：渲染件（`components/common/Icon.vue`）
 * 调 {@link resolveIcon} 拿到图元片段就画。
 *
 * ## 为什么在这里做缓存
 *
 * 同一张图标会同时出现在侧栏、列表卡片与详情里，且每帧重渲染都会问一次。
 * 按地址缓存「取回来的规范片段」（含**取不到**这个结论），再加一层在途去重，
 * 于是一张图标在整个智能体里最多读一次、并发请求合成一次。
 *
 * 取不到不重试：图标是**静态资产**，文件在就一直在；把「读失败」缓存成
 * 空结论，比每次重渲染都打一次 `vdfs.read` 更接近事实。要重来（如用户刚补上
 * 文件）调 {@link clearIconCache}——那是显式的、有理由的动作。
 *
 * ## 为什么读文件也走 `readAdr`
 *
 * 前端读 VDFS 只有一条出口（`services/adr`），超时 / 握手 / 错误口径全在那一层。
 * 图标不是第二套协议：它就是「读一个文本文件」，只是理由不同（`ICON_ASSET`）。
 */

import { readAdr } from '@/services/adr'
import { READBACK_REASON } from '@/services/readback'
import { iconSvgOf, isRemoteIcon, normalizeSvg, parseIcon } from './spec'

/** 地址 → 图元片段（`null` = 已确认取不到） */
const resolved = new Map<string, string | null>()
/** 地址 → 在途请求（并发去重） */
const inflight = new Map<string, Promise<string | undefined>>()

/**
 * 解析任意图标字符串，返回可直接画的 SVG 图元片段。
 *
 * - `svg` / `builtin`：同步可得，返回已 resolve 的 Promise（调用方不必分支）；
 * - `vap`：读一次资源文件（带缓存），内容走同一条白名单剪枝；
 * - 其它：`undefined`。
 */
export async function resolveIcon(value: unknown): Promise<string | undefined> {
  const sync = iconSvgOf(value)
  if (sync) return sync

  const parsed = parseIcon(value)
  if (!parsed || parsed.form !== 'vap') return undefined
  const addr = parsed.text

  const cached = resolved.get(addr)
  if (cached !== undefined) return cached ?? undefined

  const running = inflight.get(addr)
  if (running) return running

  const task = loadIconAsset(addr).finally(() => inflight.delete(addr))
  inflight.set(addr, task)
  return task
}

/** 是否为「需要异步取图」的图标（渲染件据此决定要不要等） */
export { isRemoteIcon }

async function loadIconAsset(addr: string): Promise<string | undefined> {
  const content = await readAdr(READBACK_REASON.ICON_ASSET, addr)
  // 二进制内容不当图标：图标是文本 SVG；`binary` 位由 provider 判，这里只认文本。
  const text = content && !content.binary ? content.text : undefined
  const svg = text ? normalizeSvg(text) : undefined
  resolved.set(addr, svg ?? null)
  return svg
}

/** 清空缓存（测试与「用户刚补上图标文件」这类显式重来用） */
export function clearIconCache(): void {
  resolved.clear()
  inflight.clear()
}
