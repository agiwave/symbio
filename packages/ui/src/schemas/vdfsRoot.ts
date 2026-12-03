/**
 * VDFS **根地址锚点** —— 全前端唯一一处「根叫什么」的持有地
 *
 * ## 为什么是运行期数据
 *
 * 根名是后端 vdfs 插件的挂载规则（`plugins/vdfs/fs.rs::VDFS_ADDR_ROOT`，
 * 全后端唯一的字面量），前端**不该写死它**：后端改名（如 `<根>` → `<根>v3`）
 * 前端必须零改动照常工作。于是根地址与挂载目录、转写段名一样，是**启动期从
 * 后端取回的数据**（`vdfs/root` 操作，见 `services/vdfs.ensureVdfsRoot`）。
 *
 * ## 为什么是一个模块级变量而不是响应式 ref
 *
 * 引导发生在**挂载之前**（`main.ts` 顶层 await），此后只读——不存在
 * 「中途变化需要触发重渲染」的场景，响应式包装只会引入假信号风险。
 * 路径代数（`schemas/vdfs` / `schemas/vdfsAddress`）读它，签名不变。
 *
 * ## 未引导时
 *
 * `vdfsRoot()` 返回空串：地址代数全部退化为「无虚拟半」——判虚拟恒假、
 * 拼接退化为裸相对地址。这是**可诊断的降级**（首页会显示物理半），
 * 不是错误；真正的引导失败会在 `ensureVdfsRoot` 里记日志。
 */

let anchor = ''

/** 已引导的根地址（未引导时为空串） */
export function vdfsRoot(): string {
  return anchor
}

/** 登记根地址（引导入口调用；幂等，重复登记以最后一次为准） */
export function setVdfsRoot(root: string): void {
  const trimmed = (root ?? '').trim()
  // 方案形态的根（`<scheme>://`）：`//` 是方案分隔，不是可折叠的尾斜杠；
  // 根名之后多写的斜杠（`<scheme>:///`）只是冗余分隔，折掉。
  const scheme = trimmed.match(/^[A-Za-z][A-Za-z0-9+.-]*:\/\//)?.[0] ?? ''
  if (scheme) {
    anchor = scheme + trimmed.slice(scheme.length).replace(/\/+$/, '')
    return
  }
  anchor = trimmed.replace(/\/+$/, '')
}

/** 根是否方案形态（`<scheme>://`，与 `http://` / `file://` 同类） */
export function vdfsRootIsScheme(root = anchor): boolean {
  return root.endsWith('://')
}

/**
 * 地址是否落在根之下（含根自身）。
 *
 * 根可以是路径段（`@vfs`）或方案前缀（`<scheme>://`）：前者要求段边界
 * （`@vfsx` 不在 `@vfs` 之下），后者根名之后直接就是相对路径。
 */
export function isUnderVdfsRoot(path: string, root = anchor): boolean {
  if (!root || !path) return false
  if (path === root) return true
  if (!path.startsWith(root)) return false
  return vdfsRootIsScheme(root) || path[root.length] === '/'
}

/** 根之下的相对路径（根自身 → `''`）；不在根之下 ⇒ `null` */
export function vdfsRootRel(path: string, root = anchor): string | null {
  if (!isUnderVdfsRoot(path, root)) return null
  return path.slice(root.length).replace(/^\/+|\/+$/g, '')
}

/** 是否已引导（测试与诊断用） */
export function vdfsRootResolved(): boolean {
  return anchor !== ''
}

/** 清空锚点（测试用） */
export function resetVdfsRoot(): void {
  anchor = ''
}
