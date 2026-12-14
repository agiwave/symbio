/**
 * 智能体地址方案的**运行期解析**
 *
 * ## 为什么有这个模块
 *
 * 智能体在 VDFS 上的地址是 `<挂载目录>/<aid>/<集合段>/<项 id>`。挂载目录的段名与
 * 集合段的段名都由后端 provider 决定（挂载段 = `PLUGIN_ID_AGENT`，转写段 =
 * `SEG_MESSAGES`，收件箱段 = `SEG_INBOX`），前端**不该**把它们写进自己的地址
 * 模板——写进去就是一份第二真相。
 *
 * 三者都能从数据里认出来，不需要任何字面量：
 * - **挂载目录**：composite 把各 provider **根节点自述里的 `new_type`** 挂到了
 *   挂载点节点上（`plugins/composite/vdfs.rs` 的 `dir_node_full`——它向 provider
 *   发一次 `Stat("")` 取 `new_type`），智能体 provider 声明的是
 *   `AdrNewType::new(VDFS_EXT_AGENT, …)` ⇒ 列虚拟根，找 `new_type.ext`
 *   等于 `'agent'` 的子节点即可。
 * - **集合段**：智能体内部的子目录里，转写列表的 `seg` 是 `VDFS_SEG_VALUE_MESSAGES`、
 *   收件箱的 `seg` 是 `VDFS_SEG_VALUE_INBOX`（稳定 ASCII 协议词，与展示名解耦）
 *   ⇒ 列任一智能体，找 `seg` 命中的子节点。
 *
 * ## 挂载目录**不是唯一的一份**，因此按它缓存
 *
 * 子智能体空间（`agent/<id>/…`）是一棵**完整的子树**，内部有自己的 `agent`
 * 挂载（`agent/<id>/agent`）。于是「智能体住在哪个空间」是地址的一部分——
 * 只缓存一份全局挂载目录会让子空间的智能体**既送不进也收不到**（它的变更地址
 * 匹配不上那个前缀）。本模块因此按挂载目录缓存方案，而不是全局一份。
 *
 * `ensureAgentMountDir()` 仍是**默认**入口（根清单里那份），现有只碰根空间的
 * 调用方行为不变。
 *
 * ## 两者**可解析性不同**，因此分开缓存
 *
 * 挂载目录只依赖根清单，**永远解析得到**；集合段在智能体内部，**至少要有一个智能体**
 * 才能推导（且解析的是「挂载目录级」的事实，同一挂载下所有智能体同形）。所以
 * `ensureAgentMountDir()` 与 `ensureAgentScheme()` 是两个入口：只碰智能体叶子
 * 的操作（列清单 / 读智能体 / 删智能体 / 改 metadata）用前者，在零智能体的全新环境里
 * 照样能跑；碰集合的操作（清空 / 删消息 / 改消息 / 发言）用后者。
 *
 * ## 已知代价（写清楚，别把它当成免费）
 *
 * 解析要列目录（IPC），因此存在一段**引导窗口**：应用刚起来、还没拿到智能体清单时
 * 集合段尚未解析，此间到达的转写变更无法路由（会被跳过）。写死常量时不存在这个
 * 窗口。影响被压到最小——`MainLayout` 启动即触发解析，`refreshList` 拿到智能体后
 * 再补一次，新建智能体后也补一次；而引导窗口内没有任何智能体被展示。
 */

import { listAdr, statAdr } from './adr'
import { READBACK_REASON } from './readback'
import {
  VDFS_EXT_AGENT,
  VDFS_SEG_VALUE_INBOX,
  VDFS_SEG_VALUE_MESSAGES,
  isAdrSystemAddr,
  adrJoin,
  adrParent,
  type AdrAgentScheme,
} from '@/schemas/adr'
import { isInboxSeg, isMessagesSeg, isAgentExt, isAgentNode } from '@/registry/adrTypes'
import { adrRoot } from '@/schemas/adrRoot'
import { logger } from '@/utils/logger'

const MODULE_TAG = 'vdfs-scheme'

/** 零智能体是合法状态；调用方等首个智能体出现后再解析集合段。 */
export class NoAgentForSchemeError extends Error {
  constructor(mountDir: string) {
    super(`集合段未解析：${mountDir} 下没有任何智能体可供推导`)
    this.name = 'NoAgentForSchemeError'
  }
}

/**
 * 节点的**全路径**。
 *
 * 后端两种口径都出现过：挂载点节点给的是段名（`agent`，相对于根），
 * 智能体节点给的是展示全路径（`<根>/agent/abc`）。一律按「已是全路径则直接用，
 * 否则按父地址拼」处理——不加这道判断就会拼出 `<根>/<根>/agent/…`
 * （真实事故：读取智能体转写直接 404）。
 */
function fullAddr(parent: string, node: { path?: string; name: string }): string {
  const p = node.path
  if (!p) return adrJoin(parent, node.name)
  if (isAdrSystemAddr(p)) return p
  return adrJoin(parent, p)
}

let cachedMountDir: string | null = null
/** 挂载目录 → 集合段方案（**按挂载目录**缓存，见模块头） */
const cachedSegs = new Map<string, { messagesSeg: string; inboxSeg: string }>()

/** 已解析的方案（两者都就绪才返回）；引导窗口内返回 `null` */
export function adrAgentScheme(mountDir?: string): AdrAgentScheme | null {
  const dir = mountDir ?? cachedMountDir
  if (!dir) return null
  const segs = cachedSegs.get(dir)
  if (!segs) return null
  return { mountDir: dir, ...segs }
}

/** 清空缓存（测试用） */
export function resetAdrAgentScheme(): void {
  cachedMountDir = null
  cachedSegs.clear()
}

/**
 * 智能体挂载目录（幂等、带缓存）。零智能体时也能解析——它只依赖根清单。
 *
 * @throws 根清单里没有声明「可新建 `ext = agent`」的子节点时抛错
 *   （那是智能体 provider 没注册，属实打实的配置问题）。
 */
/**
 * 在根清单里按「可新建类型的**呈现扩展名**」认出挂载目录；认不出返回 `null`。
 *
 * 这是「某个类别挂在哪」的**唯一实现**：`ensureAgentMountDir` 与需要别的类别的
 * 消费方（如首启引导里「配一个模型」）都走它——免得各自列一次根目录、各自写一遍
 * `fullAddr`，那两处一旦漂移，认出来的地址形状就会不一致（`fullAddr` 的注释记着
 * 一次「读出 `<根>/<根>/agent` 直接 404」的真实事故）。
 *
 * `ext` 取的是节点自述里的 `new_type.ext`（与 `PLUGIN_ID_*` 同族的契约词），
 * 不是目录名——目录名可改，认出来的是**类型**。
 */
export async function findMountDirByNewTypeExt(ext: string): Promise<string | null> {
  const resp = await listAdr(READBACK_REASON.BOOTSTRAP)
  const hit = (resp.items ?? []).find((n) => n.new_type?.ext === ext)
  return hit ? fullAddr(adrRoot(), hit) : null
}

/**
 * 某个地址是不是**智能体挂载目录**。
 *
 * 判据与 [`ensureAgentMountDir`] 认出根挂载用的是同一个契约词——节点自述里的
 * `new_type.ext`。这里做的是「按地址复核一次」，因为调用方常常只拿到一个**地址**
 * （例如详情页选中的节点路径的父目录），而「它是不是空间」必须由后端自述回答。
 *
 * 为什么需要它：智能体节点的 `ext` 也是 `agent`，但它是**叶子**。若把
 * `<挂载目录>/<id>` 当成"空间"，后续每一次寻址（清单 / 转写 / 收件箱 / 工作目录）
 * 都会按 `<挂载目录>/<id>/…` 拼，得到的是一串
 * 「智能体内部不存在该路径」「没有 seg=messages 的子节点」。
 * 目录节点的 `new_type` 只有挂载目录才有，因此 stat 一次即可分辨。
 *
 * @returns `true` / `false` = 后端明确回答；`null` = 读不到自述（IPC 抖动 / 节点刚
 *   被删）。调用方**不得**把 `null` 当成 `false`——「读不到」不等于「不是」，
 *   据此否决会让一次抖动就把正常智能体显示成不可用。
 */
export async function isAgentMountDir(addr: string): Promise<boolean | null> {
  if (!addr) return false
  // 已解析过的挂载（根空间那份 + 子智能体空间各自那份）不必再 stat
  if (cachedMountDir === addr || cachedSegs.has(addr)) return true
  const node = await statAdr(READBACK_REASON.BOOTSTRAP, addr)
  if (!node) return null
  return isAgentExt(node.new_type?.ext)
}

/**
 * 向上找空间的最大层数。
 *
 * 真实形状只有 `subagent` 那一层需要多走两步；给 8 层是余量——同时它是**上界**
 * 而不是「必须走满」：地址再怪也不会在这里绕圈（每轮 `adrParent` 都严格变短，
 * 但把上界写明，将来若地址方案允许环状引用也不会变成死循环）。
 */
const AGENT_SPACE_MAX_DEPTH = 8

/**
 * 某个**智能体条目**属于哪个智能体挂载目录（智能体空间）。
 *
 * 为什么地址里的一段前缀不够：智能体可以嵌在**另一个智能体内部**——子智能体的地址是
 * `<挂载目录>/<父智能体>/subagent/<子>`，它和父智能体住在**同一个空间**里，只是
 * 寻址路径长了两段。若把「父目录」当成空间（机械切分地址末两段
 * 就是这样），后续每一次寻址（清单 / 转写 / 收件箱 / 工作目录 / 发消息）都会
 * 按一个**不存在的空间**拼，得到一串「智能体内部不存在该路径」「没有 seg=messages
 * 的子节点」「该路径不可写入」。
 *
 * 判据因此是**节点自述**：从条目所在目录开始逐级向上，第一个自述为
 * 「可新建 agent」的目录就是空间（`new_type` 只有挂载目录才有，见
 * [`isAgentMountDir`]）。这是机制层唯一认识的形状——前端不认识 `subagent`
 * 这个段名，也不该认识。
 *
 * @returns 空间地址；向上找不到、或自述读不到时 `null`（调用方不得据此否决，
 *   见 [`isAgentMountDir`] 关于 `null` 的约定）
 */
export async function agentSpaceOf(addr: string): Promise<string | null> {
  let cur = addr ? adrParent(addr) : ''
  for (let depth = 0; depth < AGENT_SPACE_MAX_DEPTH && cur; depth += 1) {
    const hit = await isAgentMountDir(cur)
    if (hit === true) return cur
    if (hit === null) return null
    const up = adrParent(cur)
    if (!up || up === cur) return null
    cur = up
  }
  return null
}

export async function ensureAgentMountDir(): Promise<string> {
  if (cachedMountDir) return cachedMountDir
  const dir = await findMountDirByNewTypeExt(VDFS_EXT_AGENT)
  if (!dir) {
    // 注意：`listAdr` 失败时是**吞掉异常返回空列表**的，所以这里可能是「真没有
    // 挂载点」，也可能是「列目录失败了」。两种都说出来——只报前一种会让人去查
    // 后端注册，而真正的故障在网络 / IPC。
    throw new Error(
      `智能体挂载点未找到：根目录下没有声明可新建 ${VDFS_EXT_AGENT} 的子节点` +
        `（根清单为空或列目录失败——后者会被 listAdr 吞成空列表，见 services/adr.ts）`,
    )
  }
  cachedMountDir = dir
  logger.info(MODULE_TAG, 'mount resolved', cachedMountDir)
  return cachedMountDir
}

/**
 * 完整方案（挂载目录 + 集合段），幂等、带缓存。
 *
 * `mountDir` 省略 = 默认挂载目录（[`ensureAgentMountDir`]）——即根空间那份，
 * 与从前逐字节一致。子智能体空间传 `agent/<id>/agent`。
 *
 * @throws 该挂载目录下没有任何智能体可供推导集合段时抛错。此时也不可能有转写事件，
 *   调用方（新建智能体后 / 清单刷新后 / 进入子空间后）补一次即可。
 */
export async function ensureAgentScheme(mountDir?: string): Promise<AdrAgentScheme> {
  const dir = mountDir ?? (await ensureAgentMountDir())
  const cached = cachedSegs.get(dir)
  if (cached) return { mountDir: dir, ...cached }
  const segs = await resolveSegs(dir)
  cachedSegs.set(dir, segs)
  return { mountDir: dir, ...segs }
}

/** 旧名（默认挂载目录那份）。保留给只碰根空间的调用方，语义与从前一致。 */
export async function ensureAdrAgentScheme(): Promise<AdrAgentScheme> {
  return ensureAgentScheme()
}

/**
 * 集合段：列一个智能体的内部子项，取 `seg` 命中 `VDFS_SEG_VALUE_MESSAGES` /
 * `VDFS_SEG_VALUE_INBOX` 的那两个。
 *
 * 按 `seg`（场景语义）而不是名字——段名是**展示名**（可能随文案调整），`seg`
 * 才是对外承诺的标识。这也是后端给这些目录声明 seg 的唯一理由。
 * 不按 `kind`：它已收敛成机制形态位（`file` / `dir`），认不出「这是哪一段」。
 *
 * 两个段**一次列目录同时取**：它们住在同一个父下，分两次解析就是两次 IPC
 * 换同一份列表。
 */
async function resolveSegs(mountDir: string): Promise<{ messagesSeg: string; inboxSeg: string }> {
  const agents = (await listAdr(READBACK_REASON.BOOTSTRAP, mountDir)).items ?? []
  const first = agents.find(isAgentNode)
  if (!first) {
    throw new NoAgentForSchemeError(mountDir)
  }
  const agentPath = fullAddr(mountDir, first)
  // 段目录在导航里是隐藏的（转写已在智能体正文显示，收件箱是内部机制），因此这一次
  // list 要带 `withHidden`：导航问「有什么可浏览」，发现问「这一段叫什么」——
  // 后者只能看清单，隐藏只挡前者。
  const children =
    (await listAdr(READBACK_REASON.BOOTSTRAP, agentPath, { withHidden: true })).items ?? []
  const messages = children.find(isMessagesSeg)
  const inbox = children.find(isInboxSeg)
  if (!messages) {
    throw new Error(`转写段未找到：${agentPath} 下没有 seg=${VDFS_SEG_VALUE_MESSAGES} 的子节点`)
  }
  if (!inbox) {
    throw new Error(`收件箱段未找到：${agentPath} 下没有 seg=${VDFS_SEG_VALUE_INBOX} 的子节点`)
  }
  return { messagesSeg: messages.name, inboxSeg: inbox.name }
}
