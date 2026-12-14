/**
 * ADR 服务层 —— 统一资源与数据访问的前端入口
 *
 * 与后端对齐：crates/symbio-plugin-vdfs/src/actions.rs（分发）+ plugins/vdfs（协议入口）
 * 规范：../../../../docs/003-design/009-资源树规范.md（机制）、../../../../docs/003-design/010-ADR前端页面规范.md（前端页面规范）
 *
 * 设计：本层只做「地址 → 请求」的机械翻译，不含任何资源类型知识。
 * 全部资源共用同一组函数；新增一类资源无需改动本文件。
 *
 * 地址口径前后端同源：根锚点打头 = 系统资源，其余 = 磁盘文件
 * （后端 `UnifiedFs` 一处分流），本层不再做任何地址翻译。
 */

import { callPlugin, type PluginOptions } from './plugin'
import {
  VDFS_ACT_DELETE,
  VDFS_ACT_READ,
  VDFS_ACT_WRITE,
  adrRouteOf,
  isAdrDir,
  type ActionOutcome,
  type AdrContent,
  type AdrListResponse,
  type AdrNode,
  type AdrReadResponse,
  type AdrTreeResponse,
  type AdrWriteResponse,
  type AdrItem,
} from '../schemas/adr'
import { setAdrRoot, adrRoot, adrRootResolved } from '../schemas/adrRoot'
import { logger } from '@/utils/logger'
import { withFallback } from './fallback'
// 回读理由是**词表**，不是本层的服务——从它的独立模块取，消费方也走同一处
// （见 `services/readback.ts` 的「为什么单独成一个模块」）。
import type { ReadbackReason } from './readback'

/** 有界列表的窗口参数：`limit` 条、游标 `before` 之后 */
export interface AdrListOptions {
  limit?: number
  before?: string
  /**
   * 连 `hidden` 的子节点一起列出（缺省只列可见的）。
   *
   * 清单有两种读法：**导航**问「这里有什么可浏览的」，**发现**问「这一段叫什么
   * 名字」（段名不进地址模板，只能从清单里认）。隐藏的子节点只从后者的清单里消失。
   */
  withHidden?: boolean
}

/**
 * 三个回读动词共用的调用口——把**理由**放进 `metadata.origin`。
 *
 * 走的是 [`callPlugin`] 这一条既有出口（**不是第二套实现**）：超时、握手、错误
 * 口径全部复用，因此「带理由的调用」与「不带理由的调用」不可能行为分叉。
 *
 * 超时显式给出是因为它在 `callPlugin` 的形参里排在 options 之前——写死一个与
 * 缺省值相同的数，好过让调用方以为这里换了一套超时。
 */
const READBACK_TIMEOUT_MS = 30_000

/**
 * 动作调用的等待预算：`callPlugin` 缺省的 30s 只够回读，不够动作。
 *
 * 动作会等外部世界：测试连接要等模型服务加载模型（本地推理端冷加载十几秒起步，
 * 实测可达 15s 以上）、导入要解包、删除要递归。30s 截断的后果是回执还没到就报
 * `[Timeout]`，把「服务端还在跑」显示成失败。服务端那边的探测上限比本值小
 * （`model` 插件的 `probe_timeout` 封顶 120s），因此不会出现前端先放弃。
 */
const ACTION_TIMEOUT_MS = 180_000

function callReadback<TOutput>(
  reason: ReadbackReason,
  action: string,
  addr: string,
  input: unknown
): Promise<TOutput> {
  return callPlugin<TOutput>(adrRouteOf(addr), input, READBACK_TIMEOUT_MS, {
    origin: reason,
    metadata: { action },
  })
}

/**
 * **引导根锚点**（幂等）：对空地址读一次，把回包里的根地址登记进
 * `schemas/adrRoot`。这是前端与「根叫什么」的唯一接触点——之后所有模块
 * 都从锚点读，后端改挂载名前端零改动。
 *
 * `main.ts` 在挂载前 `await` 本函数：路由换算（`adrAddress`）读锚点，
 * 必须先于首次导航就绪。失败（无 vdfs 插件 / IPC 断开）不抛错——锚点留空，
 * 地址代数退化为「无虚拟半」，页面仍可渲染物理半；错误已记日志可诊断。
 *
 * **并发去重**：冷启动路径（`cold-start: agent mount unresolved`）与挂载前
 * 引导会同时打进来。两次请求除了多一次 IPC 没有别的后果，但真正的坑在
 * `listAdr()` 默认地址 = 锚点：锚点还没就绪时它会拿**空地址**发请求，后端按
 * 「裸地址属于物理层」去解析，报出与本次调用毫无关系的
 * `缺少 workdir 参数（访问层未透传工作目录）`。让所有入口共用一个在途
 * Promise，锚点就绪之前不再有人拿空地址出站。
 */
let rootBootstrap: Promise<void> | null = null

export async function ensureAdrRoot(): Promise<void> {
  if (adrRootResolved()) return
  rootBootstrap ??= withFallback(
    async () => {
      // 空地址读一次就是根自述 + 根清单：route 为空 = 体系根，回包 `path` 即根地址。
      const resp = await callPlugin<AdrReadResponse>('', {}, READBACK_TIMEOUT_MS, {
        metadata: { action: VDFS_ACT_READ },
      })
      if (resp?.path) {
        setAdrRoot(resp.path)
        logger.info('vdfs-service', 'root anchored:', resp.path)
      } else {
        logger.error('vdfs-service', '空地址读未返回根地址，虚拟半不可用')
      }
    },
    () => {},
    { tag: 'vdfs-service', what: 'root bootstrap failed，虚拟半不可用' }
  ).finally(() => {
    rootBootstrap = null
  })
  await rootBootstrap
}

/**
 * 列表地址的**兜底解析**：没给地址 = 虚拟根，但根锚点必须先就绪。
 *
 * 直接拿 `adrRoot()` 当缺省值会在冷启动窗口里发出空地址请求（空地址按协议
 * 归物理层，只会得到一条与调用方无关的 `缺少 workdir 参数`）。锚点仍解析不出来
 * 时返回空串，由调用方按「无虚拟半」处理——不发那条注定无意义的请求。
 */
async function listAddrOf(path: string | undefined): Promise<string> {
  if (path) return path
  await ensureAdrRoot()
  return adrRoot()
}

/**
 * 列目录。`path` 缺省 = 虚拟根目录（左栏导航的来源）。
 * 失败返回空目录（含最小节点），不抛错——列表页永远可渲染。
 *
 * **线上只有读一个动作**：这里读一次、只取 `children` 面（`parts` 收窄），再把
 * 信封摊平成页面模型（`items`）——页面模型不需要知道「三面」这层组织。
 *
 * `opts` 只在给了字段时才发出对应键：**不传参数时请求形状与从前一致**
 * （多一个 `limit: undefined` 也会被序列化成键，改变请求体形状）。
 */
export async function listAdr(
  reason: ReadbackReason,
  path?: string,
  opts?: AdrListOptions,
  /** 失败观测器：读失败仍吞成空列表，但可据此把「读不到」上报给 UI（区别于「真没有」）。 */
  onFallback?: (err: unknown) => void
): Promise<AdrListResponse> {
  const addr = await listAddrOf(path)
  if (!addr) {
    // 根锚点都没解析出来：不发请求（见 `listAddrOf`），但必须留下可诊断的一行
    logger.warn('vdfs-service', `listAdr 缺地址且根锚点未就绪，返回空列表（${reason}）`)
    return { path: '', node: emptyNode(''), items: [] }
  }
  const payload: Record<string, unknown> = { parts: ['children'] }
  if (opts?.limit !== undefined) payload.limit = opts.limit
  if (opts?.before) payload.before = opts.before
  if (opts?.withHidden) payload.with_hidden = true
  // 空目录要带上 `path`，故兜底是 thunk（惰性）而非常量
  const empty = (): AdrListResponse => ({ path: addr, node: emptyNode(addr), items: [] })
  return withFallback(
    async () => {
      const resp = await callReadback<AdrReadResponse>(reason, VDFS_ACT_READ, addr, payload)
      if (!resp) return empty()
      const children = resp.children
      return {
        path: resp.path || addr,
        node: resp.node ?? emptyNode(addr),
        items: children?.items ?? [],
        truncated: children?.truncated,
        next: children?.next,
      }
    },
    empty,
    { tag: 'vdfs-service', what: `listAdr(${addr}) failed` },
    onFallback
  )
}

/**
 * 子树遍历（**调用层组合**：一层层读下去）。
 *
 * 遍历不是原子动作——它等于「列一层、对可列的子目录再列一层」，所以由调用方
 * 组合：同一条读动作既铺左栏的懒加载，也能一次走出一份扁平清单，后端不必
 * 再答一遍「整棵树长什么样」。往下走的判据是 **`l` 位（可列）**：`list` 能列出
 * 子项就能继续走；`t` 位是「左栏渲染成树」的自述，与能不能列无关——拿 `t` 当闸门
 * 会让绝大多数只带 `l` 的类别原地止步，子层条目（命令面板要搜的资源）永远取不到
 * （实测踩过：面板搜索只剩命令、资源一条不中）。
 *
 * 命令面板用它而不是 `vdfs.search`：后者的匹配对象只有**文件**，而资源条目
 * （智能体 / 模型 / 智能体……）在这个地址空间里就是目录——用文件搜索去找它们必然
 * 一无所获。层级由每条的 `path` 表达，前端不需要认识任何拓扑。
 *
 * `depth` / `limit` 在这里收口：走到第 `depth` 层或凑满 `limit` 个节点就停；截断时
 * `truncated` 说出来——**不要**把「没返回」读成「不存在」。
 * 读失败仍吞成空清单（服务层口径不变），`onFallback` 可把「读不到」与「真没有」分开。
 */
export async function walkAdr(
  reason: ReadbackReason,
  path?: string,
  opts?: { depth?: number; limit?: number },
  /** 失败观测器：读失败仍吞成空清单，但可据此把「读不到」上报给 UI（区别于「真没有」）。 */
  onFallback?: (err: unknown) => void
): Promise<AdrTreeResponse> {
  const root = await listAddrOf(path)
  if (!root) {
    logger.warn('vdfs-service', `walkAdr 缺地址且根锚点未就绪，返回空清单（${reason}）`)
    return { nodes: [], truncated: false }
  }
  const depth = opts?.depth ?? 3
  const limit = opts?.limit ?? 500
  const nodes: AdrItem[] = []
  let truncated = false
  // frontier 装的是**下一轮要展开的目录**；第一轮 = 根自身。
  let frontier: string[] = [root]
  for (let level = 0; level < depth && frontier.length && !truncated; level += 1) {
    const next: string[] = []
    for (const dir of frontier) {
      const page = await listAdr(reason, dir, undefined, onFallback)
      for (const item of page.items) {
        if (nodes.length >= limit) {
          truncated = true
          break
        }
        nodes.push(item)
        if (isAdrDir(item)) next.push(item.path)
      }
      if (truncated) break
    }
    frontier = next
  }
  // 还留着没展开的目录 ⇒ 清单不完整
  if (frontier.length) truncated = true
  return { nodes, truncated }
}

/** 读元数据（只要 `node` 面）；失败返回 null。`reason` 见 [`READBACK_REASON`]（必填，进路由留痕）。 */
export function statAdr(reason: ReadbackReason, path: string): Promise<AdrNode | null> {
  // 节点不存在是**预期内**的失败（探一下有没有就是 stat 的常规用法），故降为 debug。
  // `parts` 收窄到 `node`：探一个地址不该顺手把整个目录列一遍。
  return withFallback(
    async () => {
      const resp = await callReadback<AdrReadResponse>(reason, VDFS_ACT_READ, path, {
        parts: ['node'],
      })
      return resp?.node ?? null
    },
    () => null,
    {
      tag: 'vdfs-service',
      what: `statAdr(${path}) failed`,
      level: 'debug',
    }
  )
}

/** 读内容（只要 `body` 面）；失败返回 null。`reason` 见 [`READBACK_REASON`]（必填，进路由留痕）。 */
export function readAdr(
  reason: ReadbackReason,
  path: string,
  onFallback?: (err: unknown) => void
): Promise<AdrContent | null> {
  return withFallback(
    async () => {
      const resp = await callReadback<AdrReadResponse>(reason, VDFS_ACT_READ, path, {
        parts: ['body'],
      })
      return resp?.body?.content ?? null
    },
    () => null,
    { tag: 'vdfs-service', what: `readAdr(${path}) failed` },
    onFallback
  )
}

/**
 * 写内容（创建或覆盖）。
 *
 * 校验失败时**抛错**（错误带字段级信息，用 parseAdrValidation 还原），
 * 调用方据此逐字段提示——这是 provider 自持校验的消费端约定。
 *
 * `opts.ctx` 是**调用上下文**（`workdir` / `agent_adr` 等）。多数写入不需要它
 * （目标地址已经说明了一切），但智能体收件箱的写入需要：后端把它作为
 * `start_turn` 回退链的第一档工作目录（`vdfs_host_ctx(ctx).get(WORKDIR)`），
 * 丢了它就只能靠智能体 metadata——而「智能体还没绑过 workdir」正是新建智能体那一刻。
 */
export async function writeAdr(
  path: string,
  text: string,
  opts?: { create?: boolean; ctx?: PluginOptions }
): Promise<AdrWriteResponse> {
  return callPlugin<AdrWriteResponse>(
    adrRouteOf(path),
    { content: { text, create: opts?.create } },
    undefined,
    { ...opts?.ctx, metadata: { ...(opts?.ctx?.metadata ?? {}), action: VDFS_ACT_WRITE } }
  )
}

/**
 * ArrayBuffer → base64（二进制写入通道的载荷编码）。
 *
 * 分块拼接：整包（zip）可能上兆，一次性 `String.fromCharCode(...bytes)` 会爆栈。
 */
export function arrayBufferToBase64(buf: ArrayBuffer): string {
  const bytes = new Uint8Array(buf)
  const CHUNK = 0x8000
  let out = ''
  for (let i = 0; i < bytes.length; i += CHUNK) {
    out += String.fromCharCode(...bytes.subarray(i, i + CHUNK))
  }
  return btoa(out)
}

/** base64 → 字节（与 `arrayBufferToBase64` 互逆；动作带回的文件载荷用它落地） */
export function base64ToBytes(b64: string): Uint8Array<ArrayBuffer> {
  const bin = atob(b64.trim())
  const out = new Uint8Array(new ArrayBuffer(bin.length))
  for (let i = 0; i < bin.length; i += 1) out[i] = bin.charCodeAt(i)
  return out
}

/**
 * 触发一次文件下载（动作结果带回的文件落地）。
 *
 * 只用标准 DOM API：三端浏览器行为一致。文件**内容**由 provider
 * 产出（如「导出」打包的 zip），本层只负责把字节交给用户。
 */
export function downloadBlob(filename: string, data: BlobPart, mime = 'application/zip'): void {
  const url = URL.createObjectURL(new Blob([data], { type: mime }))
  const a = document.createElement('a')
  a.href = url
  a.download = filename
  a.click()
  // 立即 revoke 会让部分 webview 下载落空，下一轮事件循环再释放
  setTimeout(() => URL.revokeObjectURL(url), 0)
}

/**
 * 删除节点（目录需 recursive）。
 *
 * **无回执载荷**：删哪儿是调用方自己说的，回执里没有信息量（成功即成功）。
 */
export async function deleteAdr(path: string, recursive = false): Promise<void> {
  await callPlugin(adrRouteOf(path), { recursive }, undefined, {
    metadata: { action: VDFS_ACT_DELETE },
  })
}

/**
 * 对 adr 执行一个带 `{ payload }` 信封的 provider 动作（如「测试连接」）。
 *
 * `action` 是动作标识（契约层 `ACTION_KEY` 或 provider 自持）：本层只做地址传递，
 * **不解释语义**，也不认识任何具体动作——按钮由详情定义声明、结果由 provider 回答。
 *
 * 无回执载荷的动作（如 `vdfs.delete`）成功时后端回 `Data(null)`：传输成功就已经
 * 是成功，缺省 `ok` 不能读成失败——空值归一为 `{ ok: true }`，调用方才有统一的
 * `ActionOutcome` 可判。真正的失败仍由传输层 `Error` 帧抛出。
 *
 * `ctx` 是调用上下文，与 [`writeAdr`] 同款（少数动作需要它，如智能体恢复需要
 * 把 `mode` / `risk_level` 之外的运行上下文带给编排）。
 */
export async function runAction(
  path: string,
  action: string,
  payload?: unknown,
  ctx?: PluginOptions
): Promise<ActionOutcome> {
  const result = await callPlugin<ActionOutcome | null | undefined>(
    adrRouteOf(path),
    payload === undefined ? {} : { payload },
    ACTION_TIMEOUT_MS,
    { ...ctx, metadata: { ...(ctx?.metadata ?? {}), action } }
  )
  return result ?? { ok: true, message: '' }
}

/**
 * 对 adr 发一个动作，**Body 原样透传**，返回后端 data（不假设 Outcome 包裹）。
 *
 * 与 [`runAction`] 的区别只在载荷形状：`runAction` 把 body 塞进 `{ payload }`
 * （供 `ctx.payload::<ActionRequest>()` 解包的 provider 动作）；而读数类动作
 * （`agent.stats` / `agent.changes`）的载荷就是顶层字段本身，owner 直接
 * `ctx.payload::<ViewerRequest>()`。两者都是「地址 + 动作」同一条机制，
 * 区别属于动作自己的契约，不属于传输层。
 */
export async function callAction<T = unknown>(
  addr: string,
  action: string,
  body?: unknown,
  ctx?: PluginOptions
): Promise<T> {
  return callPlugin<T>(adrRouteOf(addr), body, undefined, {
    ...ctx,
    metadata: { ...(ctx?.metadata ?? {}), action },
  })
}

/** 列目录失败时的兜底节点：纯自述，**不带地址**（地址由 `AdrListResponse.path` 承载） */
function emptyNode(path: string): AdrNode {
  return {
    name: path,
    title: path,
    kind: 'dir',
    status: 'unknown',
    access: 'l',
  }
}
