// dead-code-allow R-003: 本文件是跨栈协议常量与形状的契约面；前端由后端下发的详情动作驱动，
// 不直接拼 `plugin.enable` / `plugin.disable` 等键，保留它们是为了让镜像审计覆盖完整动作面。
/**
 * ADR 资源协议（前端侧类型契约）
 *
 * 域类型与常量对齐后端纯接口：crates/symbio-platform/src/kernel/vdfs/
 * 操作路径/信封对齐后端线路层：crates/symbio-plugin-vdfs/src/response.rs
 * 规范：../../../../docs/003-design/009-资源树规范.md
 *
 * 前端只消费协议形状；**资源类型、能力、标签、路径模板一律来自后端**，
 * 前端仅持有 ext → 渲染器、资源类别 → 图标这类纯 UI 映射（见 registry/adrTypes.ts）。
 *
 * `ext = form` 节点的 `schema` 携带宿主方言（呈现描述），其类型见
 * `schemas/adrForm.ts`，并由本文件**统一出口**再导出一份
 * （消费方一律 `import ... from '@/schemas/adr'`）。
 */

import {
  NODE_STATUS_ABORTED,
  NODE_STATUS_COMPLETED,
  NODE_STATUS_FAILED,
  NODE_STATUS_PENDING,
  NODE_STATUS_REMOVED,
  NODE_STATUS_STREAMING,
  NODE_STATUS_WAITING_USER_ACTION,
} from './chat_node'

export * from './adrForm'

// 操作名与地址常量**必须**定义在本文件：`scripts/audits/mechanism-audit.mjs` 的 M-007
// 禁止在别处再定义一份（导入使用是允许的）。理由是它们是 VDFS **契约**的一部分，
// 要与下面的响应类型、变更词汇、地址代数同处一个文件——拆开就是把契约拆成两半。
// 控制面路由（`home/*` / `event_bus/*` / `gateway/*`）不在此列，
// 它们在 `constants/routes.gen.ts`——那份由后端路由注册表生成，不是手写登记处。
//
// ## 「地址 + 动作」（与后端 contract 层的 ACTION_KEY 逐字对齐）
//
// 资源调用 = **route 路径**（地址即 route，空地址 = 体系根）+ **动作**
// （metadata.action，取下面这些键）+ **载荷**（body = 对应契约字段，无参数动作
// 发空对象）。VDFS 只是文件系统动作族的名字，不是第二套地址或信封。
/**
 * 读一个地址（`vdfs.read`）——**读只有一个动作**。
 *
 * 以前是三个（`list` / `stat` / `read`）：调用方拿到地址时并不知道它是「像文档一样
 * 有正文」还是「像目录一样有子项」，只能先猜一次、错了再换一个——那是每读一个陌生
 * 地址平均两次往返的来源。合并后一次调用给齐三面：
 *
 * - `node`：节点自述（恒有）；
 * - `children`：子项（节点可列 `l` 时）；
 * - `body`：正文（节点可读 `r` 时）。
 *
 * 载荷 `{parts?: ('node'|'children'|'body')[], limit?, before?, with_hidden?}`：
 * `parts` **只能收窄，不能发明**——点名一个节点给不出的面不报错，那一面就是不给。
 */
export const VDFS_ACT_READ = 'vdfs.read'
/** 写内容（载荷 {content: {text | b64, create?}}，与后端 AdrWriteRequest 对齐） */
export const VDFS_ACT_WRITE = 'vdfs.write'
export const VDFS_ACT_DELETE = 'vdfs.delete'
/**
 * 地址调用的 route 路径：**地址就是 route**，动作进 metadata。
 *
 * 整棵资源树归容器，地址本身就是分发键——方案根下的 `agent/s1` 由容器直接交给
 * `agent` 节点，中间没有「转发层」。空地址 = 体系根（列顶层节点）。
 *
 * 名字保留 `adrRouteOf`：它是「地址 → 路由」的唯一口径点，将来路由形态再变，
 * 改这一处即可。
 */
export function adrRouteOf(addr: string): string {
  return addr
}

/**
 * 节点状态词。
 *
 * **消息类状态（`pending` / `streaming` / `waiting_user_action` / `completed` /
 * `failed` / `aborted`）的权威定义在 `schemas/chat_node.ts`**——它们本就是消息
 * 状态词，只是经节点 `status` 承载（后端 `message_status()` 直接把 `NodeStatus`
 * 的序列化名写成节点 `status`）。此处**只做别名导出**，让 VDFS 侧消费方继续用
 * `VDFS_STATUS_*` 命名，同时保证值只有一个来源：改一个词的字面量、或新增一个
 * 消息状态词，**都不需要动本文件**。
 *
 * 本文件自己持有的是**智能体类**状态（`working` / `active`）：它们不属于消息，
 * 是长驻智能体容器的运行态。
 */
/** 智能体状态：进行中（其余状态词由 provider 自定，前端只做呈现映射） */
export const VDFS_STATUS_WORKING = 'working'
/** 智能体状态：空闲 / 正常 */
export const VDFS_STATUS_ACTIVE = 'active'

/** 节点状态：**以错误结束**（消息与智能体共用这个词）。
 *
 * 智能体用它取代「`active` + `last_failed` 布尔」这种「状态 + 平行标志位」写法：
 * 「上一轮失败了吗」= `status == VDFS_STATUS_FAILED`，一处判定，不会漏读。
 * 见 `../../../../crates/symbio-plugin-agent/src/docs/105-node-state-streaming.md` §2.3.1。 */
export const VDFS_STATUS_FAILED = NODE_STATUS_FAILED
/** 节点状态：未开始（消息；智能体没有这个态——它是长驻容器） */
export const VDFS_STATUS_PENDING = NODE_STATUS_PENDING
/** 节点状态：正在产生内容（消息的「运行中」） */
export const VDFS_STATUS_STREAMING = NODE_STATUS_STREAMING
/** 节点状态：等待用户响应（审批 / 提问） */
export const VDFS_STATUS_WAITING_USER_ACTION = NODE_STATUS_WAITING_USER_ACTION
/** 节点状态：已结束（消息的终态）。
 *
 * **不与 `VDFS_STATUS_ACTIVE` 合并**：`active` 是「无特殊状态」，`completed`
 * 是「终态」，二者曾被后端映射成同一个字符串，导致消费端必须把 `active`
 * **猜回** `completed`（一次信息丢失 + 一次猜测还原）。现在状态原样透传。 */
export const VDFS_STATUS_COMPLETED = NODE_STATUS_COMPLETED
/** 节点状态：**用户主动终止**（消息的终态，根级骨架用）。
 *
 * 与 `VDFS_STATUS_COMPLETED` / `VDFS_STATUS_FAILED` 并列的**第三个终态**：
 * 没有跑完（不是 `completed`），也没有出错（不是 `failed`）。它的语义是
 * **可重试**——前端的重试入口正是挂在这个终态上。
 *
 * 后端 `NodeStatus::as_str()` 早已产出这个词；前端曾漏在状态词表里，导致
 * 消费端把整条变更的状态**静默丢弃**（当时消费端的 `messageStatusOf` 未做透传），
 * 中止后重试入口不出现。现在它是 `NODE_STATUS_ABORTED` 的别名——**漏改这件事
 * 已不可能发生**（词表只有一份），而未知词仍由该映射**显式告警**兜底。 */
export const VDFS_STATUS_ABORTED = NODE_STATUS_ABORTED
/** 节点状态：**已被删除**（消息；智能体没有这个态——它是长驻容器）。
 *
 * 删除在协议里是一次状态迁移（没有 `remove` 操作），与出现 / 增长 / 完成同走一帧。
 * 落到这个状态的帧在接收端**就地移除**该节点；VDFS 节点投影是 `NodeStatus`
 * 的**全量**映射（`nodes.rs::message_status` 直接取 `as_str()`），故本词同样是
 * 该全集的成员——不给它别名就等于让「消息状态词表」与「VDFS 可达词」分叉，
 * 正是下面 `vdfs.spec.ts` 那条集合相等断言要拦住的。 */
export const VDFS_STATUS_REMOVED = NODE_STATUS_REMOVED

/** 「运行中」的唯一判据：节点 `status == working`。
 *
 * 「智能体忙不忙」不是智能体的私有布尔，它就是节点状态的一个取值——
 * 因此任何地方都不要另设 `is_working` 字段，一律由此函数派生，
 * 免得同一份真相出现两种写法（且新增 error / disabled 时不必再加布尔）。 */
export function isWorkingStatus(status?: string | null): boolean {
  return status === VDFS_STATUS_WORKING
}

/** 「上一轮失败」的唯一判据：节点 `status == failed`。 */
export function isFailedStatus(status?: string | null): boolean {
  return status === VDFS_STATUS_FAILED
}

/** 约定呈现扩展名（宿主可自行扩展） */
export const VDFS_EXT_FORM = 'form'
export const VDFS_EXT_AGENT = 'agent'
/**
 * 群聊房间（`ext = room`）：消息流 + 成员 + 输入面组成的工作区。
 *
 * 与 `agent` 同一分工——房间不是一张表单，它是**工作区资源**；`form` 只留给
 * 新建草稿（那时确实只有「叫什么」一个字段可问）。两个常量都在这里，是因为
 * 「房间是工作区」这条判据前端要能问出口，而不是靠场景名字面量判断。
 */
export const VDFS_EXT_ROOM = 'room'
/**
 * 「模型」类别的挂载点自述（`new_type.ext`）。
 *
 * 前端**不持有类别清单**——左栏、列表、详情由后端下发，这里多一个常量只因为
 * 首启引导需要知道「模型配在哪」才能把用户送过去（与智能体那个的用途同族：
 * 认出某个类别的挂载目录，见 `services/adrScheme.findMountDirByNewTypeExt`）。
 * 它是**契约词**（后端 `PLUGIN_ID_MODEL`），不是某条路由的字面量。
 */
export const VDFS_EXT_MODEL = 'model'
/** 单条对话消息（**列表项**：正文在内容里，结构在 `attributes` 里） */
export const VDFS_EXT_MESSAGE = 'message'
export const VDFS_EXT_TEXT = 'text'
export const VDFS_EXT_JSON = 'json'
export const VDFS_EXT_MARKDOWN = 'md'
export const VDFS_EXT_DIR = 'dir'
/** 只读读数面板（`ReadingPanel` 方言）：状态页用它，前端只排版不认数字口径 */
export const VDFS_EXT_READING = 'reading'

/** 变更事件的总线 kind（后端 host::VDFS_EVENT_KIND） */
export const VDFS_EVENT_KIND = 'vdfs'

/** 访问位解析结果 */
export interface AdrAccess {
  /** r：读取内容 */
  read: boolean
  /** w：写入内容 */
  write: boolean
  /** l：列出直接子节点（目录） */
  list: boolean
  /** t：树状递归遍历（目录） */
  traverse: boolean
}

/**
 * 目录可接受的**新建元素类型**（「新建」入口的类型）——**至多一个**。
 *
 * 对齐后端 `crates/symbio-platform/src/kernel/vdfs/node.rs` 的 `AdrNewType`。
 *
 * 一个目录接受的是**一类**东西（`agent` 目录只收智能体、`model` 目录只收模型），
 * 所以节点上声明的是 `new_type?: AdrNewType` 而不是一张清单。
 *
 * ## 它只说「落成后长什么样」
 *
 * 本结构是**纯呈现定义**：`ext` / `title` / `icon` / `node_ext` / `schema`。
 * 「怎么把它造出来」不在这里——**导入整包是详情页上的一条动作**
 * （`VDFS_ACTION_IMPORT`，载荷见 `DetailAction.pack`），与「导出」「删除」同级。
 * 曾经它带 `source` / `import` 两个字段承载导入，那让一个呈现结构承担了操作语义，
 * 也让动作分发上多出一个系统级接口。
 *
 * ## 两条独立的键：`ext` 与 `node_ext`
 *
 * `ext` 是**呈现扩展名**——地址末段可能带的后缀（后端 `id_of` 按它剥出条目 id），
 * 它**不**决定详情怎么渲染：配置型资源（model / mcp / skill）落成后统一是
 * `ext = form`。`node_ext` 才是**新元素落成后的节点 `ext`**（渲染器键），
 * 缺省 = 用 `ext`。
 *
 * 分开声明是为了让**草稿节点**（还没创建、无 id 无名字）能用上与该类型落成后
 * **完全相同**的渲染器与 `schema`——这正是「点新建与选中一项进入同一个详情页」。
 */
export interface AdrNewType {
  /** 新元素**呈现扩展名**（地址末段后缀；**不是**渲染器键） */
  ext: string
  /** 展示标题（如「智能体」「模型」） */
  title: string
  /** 语义说明 */
  description?: string
  /** 图标名（纯 UI 映射） */
  icon?: string
  /** 新元素落成后的节点 `ext`（**详情渲染器键**）；缺省 = 与 `ext` 相同 */
  node_ext?: string
  /** 新元素的呈现描述（与节点 `schema` 同义）；草稿详情页据此渲染出同一张详情 */
  schema?: unknown
  /**
   * **点新建即落成**：不打开草稿页，直接把空载荷 `create` 到当前目录，名字 / 标题
   * 等由 provider 自己给（群聊：没有配置，标题自动生成，之后可重命名）。
   *
   * 缺省 = 先开草稿页（绝大多数类型）。与 `schema` 是两件事：智能体的草稿就是一张
   * 空的对话面，它有 `schema`（动作区来自它）却仍要先开草稿页。
   */
  direct?: boolean
}

/**
 * 虚拟文件系统节点（文件或目录）——**一份自述，不含地址**。
 *
 * 目录与文件不做类型区分：`access.list` 为真即可列（目录），`access.read` 为真
 * 即可读（文件）。[`AdrNode.kind`] 只是这个形态的**词面投影**（`file` / `dir`），
 * 不得用于能力判定；「这是哪一类东西」是场景语义，读 {@link adrSegOf}。
 *
 * ## 为什么这里没有 `path`
 *
 * 地址是**某一份列表**给这个节点的定位，不是节点自己的属性——同一个节点可以在
 * 不同列表里以不同地址出现（实证：设置页的一项指向插件自己那份配置文档
 * `<目录名>/PLUGIN.yml`，而同一份文档在自己的目录里就叫 `PLUGIN.yml`）。
 * 于是地址落在**条目**上（{@link AdrItem}），由分发层按 `<父地址>/<name>`
 * 回填；需要「可寻址的一项」时用 `AdrItem`。
 *
 * 与后端 `symbio_platform::kernel::vdfs::AdrNode` 逐字同构（`scripts/audits/protocol-mirror-audit.mjs` 校验）。
 */
export interface AdrNode {
  /** 父节点内的唯一标识（路径段） */
  name: string
  title: string
  description?: string
  /** **机制形态位**：只认 `file` / `dir`（形态判据看 `access`，不是这里） */
  kind: string
  status: string
  /** 访问位紧凑表示（如 'rw' / 'lt'），由 adrAccessOf 解析 */
  access: string
  /** 呈现扩展名 —— 前端选择详情渲染器的唯一键 */
  ext?: string
  size?: number
  updated_at?: number
  children?: number
  binary?: boolean
  /**
   * 呈现描述（宿主方言，VDFS 只透传）。
   * ext = 'form' 时本字段为 DetailDefinition（schemas/adrForm.ts）。
   */
  schema?: unknown
  /**
   * 本目录清单的**检索入口**（服务端声明）——`true` 才给筛选框。
   *
   * 三级语义（后端 `AdrNode::search`）：`undefined` = 未表态（`stat` 上就是如此）、
   * `true` / `false` = 服务端已判定。**列表响应**上的目录节点总是一个明确的布尔
   * （分发层按条目数把「不表态」解析成结论），因此使用方只需读一位，不自己设
   * 「多少条目才值得搜索」的阀值。
   */
  search?: boolean
  /**
   * 本目录可接受的**新建元素类型**（至多一个；缺省 = 不可新建）。
   *
   * 一个目录接受的是**一类**东西——「可新建两类」是伪命题：那其实是同一个类型的
   * 两种落盘路径，而第二条（整包导入）是详情页上的一条**动作**，不是第二种类型
   * （见 {@link AdrNewType} 与 ）。
   */
  new_type?: AdrNewType
  /** 场景扩展字段（flatten 到顶层） */
  [attribute: string]: unknown
}

/**
 * 列表条目 = **地址 + 节点**（后端 `AdrItem`）。
 *
 * 线格式与「带 `path` 的节点」逐字节相同（后端用 `#[serde(flatten)]`），所以
 * 消费端读到的仍是同一个 `{path, name, title, …}`——地址只是**从节点挪到了条目上**。
 *
 * 清单（`AdrListResponse.items` / `AdrTreeResponse.nodes`）里给的每一项都是它：
 * 那是唯一「知道自己在哪」的形态。目录自身的 `node` 字段是纯 {@link AdrNode}，
 * 因为它的地址在请求里已经有了。
 */
export interface AdrItem extends AdrNode {
  /** 条目地址（展示口径：根锚点打头的虚拟地址，或工作目录相对地址） */
  path: string
}

/** 节点内容（文本或二进制，互斥）——**不带地址**（内容总是「请求的那个节点」的内容） */
export interface AdrContent {
  text?: string
  b64?: string
  binary: boolean
  size: number
  mime?: string
}

/** 动作回包（与后端 `action::Outcome` 逐字同构）。
 *
 * 动作名是请求标识，**不在回包中回显**；`ok` / `message` 给用户看，`data` 给机器读。 */
export interface ActionOutcome {
  ok: boolean
  /** 结果说明（成功摘要 / 失败原因，可直接展示） */
  message: string
  data?: unknown
}

/**
 * 动作结果带回的**文件载荷**（`ActionOutcome.data` 的宿主方言形状之一）。
 *
 * 与 `AdrContent.b64` 同构：只要结果里同时有 `filename` 与 `b64`，
 * 前端就把它当文件下载——**不必认识「导出」这个动作**，新增带回文件的
 * 动作无需改动前端。
 */
export interface AdrActionFile {
  /** 建议文件名 */
  filename: string
  /** 文件字节（base64） */
  b64: string
}

/**
 * 读取动作结果里的文件载荷（没有则 `null`）。
 *
 * 这是**形状判定**而非动作判定：任何动作只要按此形状回传数据，都能被下载。
 */
export function actionFileOf(data: unknown): AdrActionFile | null {
  if (!data || typeof data !== 'object') return null
  const d = data as Record<string, unknown>
  if (typeof d.filename !== 'string' || typeof d.b64 !== 'string') return null
  if (!d.filename || !d.b64) return null
  return { filename: d.filename, b64: d.b64 }
}

// 前缀约定：`vdfs.*` 用 `VDFS_ACTION_*`；插件自有动作（`agent.*` / `sandbox.*` /
// `plugin.*`）用 `ADR_ACTION_*`。两者都是「地址 + 动作」的标识，不是两套协议。
//
// 投递（`message.post`）**不在这里**：它是跨容器动作（房间 / 智能体两种实现），
// 常量与信封住 `schemas/message_post`，与后端 `contract/message_post.rs` 一对一。
// 这里不保留别名——一个动作两个名字，读的人就要靠对照表才知道它们是一件事。

/** 已知动作标识：连接测试（后端 `vdfs.test`） */
export const VDFS_ACTION_TEST = 'vdfs.test'
/** 已知动作标识：导出打包（后端 `vdfs.export`） */
export const VDFS_ACTION_EXPORT = 'vdfs.export'
/**
 * 已知动作标识：**导入整包**（后端 `vdfs.import`）——与「导出」互为逆向。
 *
 * 它声明 `pack`（载荷是一个本地文件，见 `DetailAction.pack`），因此前端这一侧
 * 只需「取文件 → 交给机制层编码」，**不认识这个动作本身**；反过来「导出」的
 * 结果里带 `filename` + `b64`（见 `actionFileOf`），前端也只认那个形状。
 * 两个方向都是形状判定，故新增同类动作无需改前端。
 */
export const VDFS_ACTION_IMPORT = 'vdfs.import'
/**
 * 已知动作标识：**读数**（后端 `actions::stats::ACTION_KEY`）——读该智能体事实源的
 * 四列（时延 / 兜底 / 成本 / 断点）。从 path 路由 `agent/stats` 搬来：调用方只需
 * 持有智能体 adr，经 `action(<agent_adr>, "agent.stats")` 取用。
 */
export const ADR_ACTION_STATS = 'agent.stats'
/**
 * 已知动作标识：**变更清单**（后端 `actions::changes::ACTION_KEY`）——读该智能体改过
 * 哪些文件。与读数同族，从 path 路由 `agent/changes` 搬来。
 */
export const ADR_ACTION_CHANGES = 'agent.changes'
/**
 * 已知动作标识：**永久放行**（后端 `GrantRequest::ACTION_KEY`）——在沙箱档案地址上
 * 保存一条永久授权。从 `sandbox/grant` 路由搬来：`action(<sandbox_adr>, "sandbox.grant")`。
 */
export const ADR_ACTION_SANDBOX_GRANT = 'sandbox.grant'
/**
 * 已知动作标识：**复制沙箱档案**（后端 `sandbox.copy`）——把内置只读档案
 * 复制成一份可编辑档案。只读节点的动作允许表要按这个真实动作键判断。
 */
export const ADR_ACTION_SANDBOX_COPY = 'sandbox.copy'
/**
 * 已知动作标识：**截断**（后端 `agent.truncate`）——列表资源删除
 * 「该条目及其之后」的全部条目，`data` 带回被删条目 id 列表。
 */
export const ADR_ACTION_TRUNCATE = 'agent.truncate'
/**
 * 已知动作标识：**清空**（后端 `agent.clear`）——列表资源保留容器、
 * 清掉全部条目。
 *
 * 为什么「截断 / 清空」是动作而不是 `delete`：见后端
 * `symbio_platform::contract` 的 `vdfs.delete` 文档——`delete` 是
 * **逐节点**语义，表达不了「从这里删到末尾」这类集合操作；而清空虽然也能用
 * `delete` 表达（`deleted` 落在列表目录上无歧义），仍与截断一起走动作，
 * 好让**同一个区段的删除只有一种入口形态**。
 *
 * 前端当前只在**收件箱**（`<根>/agent/<id>/inbox`）上用它取消排队中的消息。
 * 智能体转写区段上的清空已下线：它与「删除智能体」（`vdfs.delete`）在用户眼里
 * 是同一件事的两种做法，留着只会让人在两条重叠的路径之间犹豫。
 */
export const ADR_ACTION_CLEAR = 'agent.clear'
/**
 * 已知动作标识：**中止**（后端 `agent.abort`）——停止该节点正在进行的
 * 活动。智能体节点（`<挂载目录>/<aid>`）上它表示「中止正在跑的那一轮」。
 *
 * 与「截断 / 清空」不同，它不是集合操作，而是**对一个进行中活动的控制**；
 * 也**不**作用于排队中的条目（取消排队 = 删那条队列项）。两者作用在
 * 两个不同的对象上，因此是两个动词、两个地址。
 */
export const ADR_ACTION_ABORT = 'agent.abort'
/**
 * 已知动作标识：**惰性重取骨架子树**（后端 `agent.expand_skeleton`）——
 * 折叠并本地释放了子节点的骨架，展开时按 `mid` 向后端按需拉回那棵子树。
 * 落点在**那条骨架消息自身**（`<aid>/message/<mid>`），与 `truncate`/恢复同族，
 * 但**只读**：不改存储，只回一段窄帧序列（`data.nodes`）。
 */
export const ADR_ACTION_EXPAND_SKELETON = 'agent.expand_skeleton'
/**
 * 已知动作标识：**切换分支**（后端 `agent.switch_branch`）——同一问题的另一支
 * 答复。落点在成员节点自身（`<aid>/message/<mid>`），载荷 `{"to": 候选 id}`。
 *
 * 它与恢复动词的分界：那些「让这一轮接着走」（开一次往返），这一条**只换读法**
 * ——落一条选择事实，不开轮、不产生消息。
 */
export const ADR_ACTION_SWITCH_BRANCH = 'agent.switch_branch'
/**
 * 已知动作标识：**列出插件注册表**（后端 `plugin.list`）——容器根的
 * 自持动词，回包 `data.plugins` 是全部插件的条目（含没有 VDFS 的与已停用的）。
 *
 * 它答的不是「这里有哪些资源」（那是 `List`），而是「这个智能体由哪些插件组成」：
 * 两个视图成员集合不同，因此不共用动词（见后端 `composite/vdfs.rs` 的
 * 「资源树与插件注册表」）。前端不直接用它——插件管理插件的清单由后端合成，
 * 这里登记它只是让协议词保持一份镜像。
 */
export const ADR_ACTION_PLUGINS = 'plugin.list'
/**
 * 已知动作标识：**启用**（后端 `plugin.enable`）——把停用的插件恢复为已挂载。
 *
 * 作用于容器根下的插件目录，插件名走**载荷**（`VDFS_PLUGIN_NAME_FIELD`）而不是
 * 路径：注册表动词作用在「注册表里的某一项」上，而那一项在资源树里可能根本没有
 * 位置（停用的插件不在资源树里）。
 */
export const ADR_ACTION_ENABLE = 'plugin.enable'
/**
 * 已知动作标识：**停用**（后端 `plugin.disable`）——插件连同配置与数据留在
 * 插件根，但不再挂载（与「卸载」的区别正是删不删那些东西）。
 */
export const ADR_ACTION_DISABLE = 'plugin.disable'
/** [`ADR_ACTION_PLUGINS`] 回包 `data` 的字段名（后端 `VDFS_PLUGINS_FIELD`） */
export const VDFS_PLUGINS_FIELD = 'plugins'
/**
 * 启停载荷里的字段名：**插件名**（后端 `VDFS_PLUGIN_NAME_FIELD`）。
 *
 * 与动作标识分开命名是因为它们是两件事：动作标识是「问什么」，字段名是
 * 「答/带成什么形状」。
 */
export const VDFS_PLUGIN_NAME_FIELD = 'name'

/**
 * 读回包（`vdfs.read` 的线上形状）：三面装在一个信封里，按访问位给。
 *
 * 它是**协议形状**，不是页面模型——页面要的是「这一层有哪些条目」或「这一份正文」，
 * 由服务层摊平成 [`AdrListResponse`] / [`AdrContent`]（见 `services/adr.ts`）。
 */
export interface AdrReadResponse {
  /** 请求地址（回显） */
  path: string
  /** 节点自述：恒有 */
  node: AdrNode
  /** 子项面：节点可列（`l` 位）时才有 */
  children?: {
    items: AdrItem[]
    /** 被窗口截断（还有下一页） */
    truncated?: boolean
    /** 下一页游标 */
    next?: string
  }
  /** 正文面：节点可读（`r` 位）时才有 */
  body?: {
    content: AdrContent
    /** 网络回执的 HTTP 状态（本地 / 虚拟资源没有） */
    status?: number
    content_type?: string
    /** 响应体被上限截断 */
    truncated?: boolean
  }
}

export interface AdrListResponse {
  /** **本列表自身**的地址——唯一必须保留的地址字段：空地址读一次的调用方无从知道根叫什么 */
  path: string
  /** 目录自身节点（纯自述；它的地址就是上面的 `path`） */
  node: AdrNode
  /** 条目（地址 + 节点） */
  items: AdrItem[]
  /** 被窗口截断（还有下一页）——两个 `truncated` 的并集，对调用方是同一句话：还有更多 */
  truncated?: boolean
  /** 下一页游标（有才给） */
  next?: string
}

/**
 * 子树遍历回执（`walkAdr` 逐层读的产物）——**扁平**条目列表，层级由
 * 每条的 `path` 表达。
 *
 * 截断三件套（`truncated` / `pending` / `message`）是后端刻意的自证设计：一次遍历
 * 没走完时**点名的目录**要交回调用方，否则消费者只能照名字猜子路径。前端把
 * `truncated` 原样呈现给用户，不自己判「够不够多」。
 */
export interface AdrTreeResponse {
  /** 条目（地址 + 节点，扁平） */
  nodes: AdrItem[]
  /** 是否因深度 / 数量上限被截断 */
  truncated: boolean
  /** 因配额耗尽而没能展开的目录（截断时才非空） */
  pending?: string[]
  /** 自解释说明（截断时给出规模 + 续查指引） */
  message?: string
}

/** 树视图的一个节点：原始条目 + 已组装的子节点。 */
export interface AdrTreeNode {
  item: AdrItem
  children: AdrTreeNode[]
  /** 目录直接子项是否已加载；缺省视为已加载（兼容预装树）。 */
  loaded?: boolean
  /** 当前目录是否正在按需读取直接子项。 */
  loading?: boolean
  /** 直接子项读取失败；空串 = 没有失败。 */
  loadError?: string
}

/**
 * 把扁平条目（子树遍历的产物）组装成树（层级由 `path` 表达，不是嵌套载荷）。
 *
 * `root` 是树的绑定地址（如工作目录根），回执里的条目路径都在它之下。判据只有
 * 一个：`adrParent(node.path)` 指向谁——落在另一个条目上就挂成它的子节点，
 * 不在清单里（等于 `root` 或中途缺失）就作为顶层。于是**不知道任何类型 / 段名**，
 * 任意 provider 的树都能组装。
 *
 * - 只按 path 的父子关系连边；孤儿（父不在清单）落顶层而不是丢弃，避免一棵被
 *   截断 / 只取了部分页的树把子项整支藏掉。
 * - 同名路径去重（后端正常不会给重复 path，但变更收敛可能重复投递）。
 * - 兄弟顺序保持入参顺序（后端 BFS 已按目录优先 + 名称排序）。
 */
export function assembleAdrTree(nodes: AdrItem[], root: string): AdrTreeNode[] {
  const byPath = new Map<string, AdrTreeNode>()
  for (const item of nodes ?? []) {
    if (!item.path || byPath.has(item.path)) continue
    byPath.set(item.path, { item, children: [] })
  }
  const tops: AdrTreeNode[] = []
  for (const node of byPath.values()) {
    const parentPath = adrParent(node.item.path)
    const parent = parentPath !== root ? byPath.get(parentPath) : undefined
    if (parent) parent.children.push(node)
    else tops.push(node)
  }
  return tops
}

/**
 * 写入回执。`adr` 是写入节点的完整可路由地址；调用方保存并原样用于后续读取、
 * 动作和授权，不拿 `name` 拼接资源地址。`name` 只用于展示与诊断。
 */
export interface AdrWriteResponse {
  /** 新建时 provider 生成的节点名；不作为跨模块资源身份。 */
  name?: string
  /** 写入节点的完整地址。 */
  adr?: string
  created: boolean
}

/** **重同步指令**：后端通道曾满，消费端可能漏了变更，请按自己的作用域重读。
 *
 *  它是一条**指令**而不是一条变更（后端 `symbio_platform::sdk::event_bus::RESYNC_MARKER_TYPE`）。
 *
 *  它刻意**不带 `path`**——消费端的作用域判定要求 `path` 是字符串，因此本指令会
 *  被既有消费者自然忽略，只在显式登记了重读动作的地方生效（`subscribeAdrChanged`
 *  的 `onResync`）。与转写流的 `transcript_resync` 同构：都是「别猜漏了哪一段，
 *  按作用域整份重读」。 */
export const VDFS_BUS_RESYNC = 'resync'

/** 数据变更事件（总线上下发的形状；与后端 `AdrChange` 逐字同构，由
 *  `scripts/audits/protocol-mirror-audit.mjs` 校验）。
 *
 *  路径即对外展示地址（根锚点打头的虚拟地址，或工作目录相对地址），消费方直接比对。
 *
 *  ## 形状：`path` + 可选 `data`——**信封没有操作枚举**
 *
 *  信封只回答「**哪条路径、带来了什么**」；`data` 是该路径的**业务载荷**：
 *
 *  | `data` 形状 | 生产者 | 消费端动作 |
 *  |---|---|---|
 *  | `ChatNode`（含 `delta`） | 消息域（`Transcript::apply`） | **按字段落地，零回读**：`delta` 追加 / `content` 替换 / `status = removed` 移除 |
 *  | `ChatNode`（全量） | 同上（首帧发合并后的全量副本） | **零回读**就地替换该消息 |
 *  | `ChatNode`（只有状态） | 同上（`llm_state_frame` 剥掉了正文） | 本地已有 ⇒ 零回读迁移状态；身份未知 ⇒ 回读补基线 |
 *  | `AdrNode` | 智能体运行态（`emit_agent_state`） | 就地收敛节点状态，零回读 |
 *  | 缺失 | 全部资源信号（`vdfs_notify_change`） | 回读 / 重拉（幂等）；对资源删除，回读 `NotFound` 即删除 |
 *
 *  **path 的含义**：**恒为被变更节点自身的地址**。智能体是**容器**，其下是若干**并列的
 *  集合**（消息 / 子智能体 / 记忆 / 工作目录，后续还会有任务列表、请求队列……），因此
 *  集合项的地址形状统一为 `<aid>/<集合段>/<项 id>`——消息的落点是 `<aid>/message/<mid>`
 *  这个节点，**身份就是地址末段**（与 `data.id` 是同一个事实，以地址为准）。
 *  无载荷变更的 `path` 同样是节点自身地址。
 *
 *  早先这里发的是**目录**（`<aid>/message`）而把身份交给 `data.id`：那样 `path` 的含义
 *  随帧类型漂移（资源信号是节点自身、消息是它所在的目录），消费端必须**反推地址**
 *  才能回读，且这种寻址**推广不到第二类集合**。
 *
 *  ## 为什么没有操作枚举
 *
 *  「资源层面发生了什么」与「业务数据变成了什么」是同一件事的两种说法，而消费端
 *  真正消费的只有后者——保留枚举只会让每个消费端都背上一次「枚举 → 分派」的翻译。
 *  消息的删除由 `ChatNode.status = removed` 承载（消息词汇本就有它），资源删除
 *  由「载荷缺失 + 回读 `NotFound`」表达。
 */
export interface AdrChange {
  /** **被变更节点自身**的地址（集合项形状 `<aid>/<集合段>/<项 id>`，身份即末段） */
  path: string
  /** 业务载荷（`ChatNode` / `AdrNode` 的 JSON）；缺失 = 无载荷（回读收敛） */
  data?: unknown
}

/**
 * 从变更载荷里读出**全量节点视图**（`AdrNode`）；不是节点视图 ⇒ `null`。
 *
 * 判据是**形状**，不是路径也不是动作：节点视图必须有 `name` / `kind` / `status` /
 * `access` 四个自述字段，而消息帧（`ChatNode`）没有 `name` / `kind` / `access`。
 * 这与信封「没有操作枚举、语义全在 `data` 的字段上」是同一条纪律——消费端按形状
 * 落地，不从帧的来路推断它是什么。
 *
 * 为什么值得单独成一个判据：视图是后端在**变更那一刻**从权威源构造的幂等副本
 * （与 `list` / `stat` 同一构造点），消费端据它**零回读**收敛。智能体运行态尤其
 * 只能这么读——`working` 是执行侧的进程局部量、不落事实，回读 `list` / `stat`
 * 只会读到「空闲」（见 DE-105 §3.3）。
 */
export function adrNodeViewOf(data: unknown): AdrNode | null {
  if (!data || typeof data !== 'object' || Array.isArray(data)) return null
  const node = data as Record<string, unknown>
  if (typeof node.name !== 'string') return null
  if (typeof node.kind !== 'string') return null
  if (typeof node.status !== 'string') return null
  if (typeof node.access !== 'string') return null
  return data as AdrNode
}

/** 字段级校验错误（provider 自持校验的产物） */
export interface AdrFieldError {
  field: string
  message: string
}

export interface AdrValidationError {
  message: string
  fields: AdrFieldError[]
}

// ==================== 路径代数（纯函数，机制级唯一实现） ====================
//
// 虚拟路径是 VDFS 的唯一寻址方式；下列函数是全部路径运算的单一来源，
// 任何模块不得再手写字符串拼接/切分。**口径恒为「根锚点」**（§3）：根叫什么
// 由 `schemas/adrRoot` 在启动期引导，这里不持有它的字面量。

import { isUnderAdrRoot, adrRoot, adrRootIsScheme, adrRootRel } from './adrRoot'

/** 规整目录段：空 / 根 → 根；否则去尾部斜杠 */
function normalizeDir(dir: string): string {
  const root = adrRoot()
  if (!dir || dir === root) return root
  const trimmed = dir.replace(/\/+$/, '')
  return trimmed || root
}

/** 拼接（父目录 + 单段名；自动规整多余斜杠） */
export function adrJoin(dir: string, name: string): string {
  const d = normalizeDir(dir)
  const n = name.replace(/^\/+|\/+$/g, '')
  if (!n) return d
  // 方案根（`<scheme>://`）：根名之后直接接相对路径——与 `http://` / `file://` 同类。
  if (d === adrRoot() && adrRootIsScheme()) return `${d}${n}`
  return `${d}/${n}`
}

/** 父目录（类别根的父 = 虚拟根；虚拟根的父 = 虚拟根） */
export function adrParent(path: string): string {
  const root = adrRoot()
  const p = path.replace(/\/+$/, '')
  if (!p || p === root) return root
  const rel = adrRootRel(p)
  if (rel !== null) {
    if (!rel) return root
    const i = rel.lastIndexOf('/')
    return i < 0 ? root : adrJoin(root, rel.slice(0, i))
  }
  const i = p.lastIndexOf('/')
  return i <= 0 ? root : p.slice(0, i)
}

/** 末段名（虚拟根 → 虚拟根） */
export function adrBase(path: string): string {
  const root = adrRoot()
  const p = path.replace(/\/+$/, '')
  if (!p || p === root) return root
  const rel = adrRootRel(p)
  if (rel !== null) {
    if (!rel) return root
    const i = rel.lastIndexOf('/')
    return i < 0 ? rel : rel.slice(i + 1)
  }
  const i = p.lastIndexOf('/')
  return i < 0 ? p : p.slice(i + 1)
}

/** 解析访问位紧凑串（'rw' → { read, write, list: false, traverse: false }） */
export function adrAccessOf(node: { access?: string } | null | undefined): AdrAccess {
  const flags = node?.access ?? ''
  return {
    read: flags.includes('r'),
    write: flags.includes('w'),
    list: flags.includes('l'),
    traverse: flags.includes('t'),
  }
}

/** 节点是否为目录（机制判定只看访问位） */
export function isAdrDir(node: { access?: string } | null | undefined): boolean {
  return adrAccessOf(node).list
}

/**
 * 是否**系统资源地址**（根锚点打头）。
 *
 * 地址空间只有两个半边：根之下是各 provider 挂载的虚拟资源，其余是工作目录里的
 * 物理文件。移动不是核心原语（跨子树时它是 copy+delete，见后端 `AdrRequest` 的
 * 「没有 `Move`」一节），两半不因此产生能力差异。本函数**不参与能力判定**，只作为
 * 「这个地址是不是系统资源」的判据保留。
 */
export function isAdrSystemAddr(path: string): boolean {
  // 根可以是路径段或方案前缀（`<scheme>://`）：判据统一在 `isUnderAdrRoot`。
  return isUnderAdrRoot(path)
}

/**
 * 草稿节点（机制「新建」态）的**唯一判据**：没有路径。
 *
 * 草稿还没落盘，于是没有地址、也没有名字——三者说的是同一件事，但只有
 * `path` 是**定义**（地址唯一标识一个节点），「没有名字」是它的推论。
 * 此前这条判据在四处各写了一遍（`!node.path` / `!node.name`），当前取值恰好
 * 等价，靠注释解释而非靠机制保证；收敛到这里后，各处一律引用本函数。
 */
export function isAdrDraft(node: { path?: string } | null | undefined): boolean {
  return !node?.path
}

/**
 * `path` 是否落在 `dir` **之下**（含 `dir` 自身）。
 *
 * 「这个选中项还属不属于当前目录」的判据：目录一换（切左栏类别 / 换绑定地址），
 * 旧选中项必须立刻作废，否则右栏会一直挂着**上一个目录**的详情（「切了侧边栏，
 * 详情页还是别的类别的内容」）。
 *
 * 为什么按**归属**判而不是按「它还在不在已加载的列表里」判：后者要等列表回来才
 * 判得出（中间那一拍右栏还是旧的），且在有更早分页时根本判不了。
 *
 * ⚠️ 必须按**段**判（等于 `dir` 或以 `dir/` 打头）：裸 `startsWith(dir)` 会把
 * `@vfs/agent-2/x` 误判为 `@vfs/agent` 的后代。
 */
export function isAdrUnder(path: string | null | undefined, dir: string): boolean {
  if (!path || !dir) return false
  return path === dir || path.startsWith(`${dir}/`)
}

// ==================== 智能体集合的场景语义（方案由运行期发现） ====================
//
// 智能体在 VDFS 上是「叶子 + 内部集合」：叶子地址由节点 `path` / 写入回执 `adr`
// 给出，集合段名（转写 / 收件箱）由 provider 决定、按节点的**场景语义**认出来
// （`services/adrScheme`）。前端**不拼接、不解析**智能体内部地址——一律原样
// 使用完整地址。
//
// ## 为什么不是 `kind`
//
// 后端的 `kind` 已收敛成**机制形态位**（只认 `file` / `dir`）：形态判据本来只看
// 访问位，`kind` 只是它的词面投影。「这是转写段」「这是收件箱」是**场景语义**，
// 挂节点的 `seg` 键（`attributes` flatten 到顶层，字段名不变）。

/** 转写列表的场景语义（后端 `KIND_MESSAGES`，挂节点的 `seg`）。
 *
 * 稳定 ASCII 协议词：**与展示名解耦**——段名可以随文案调整，
 * `seg` 才是对外承诺的标识。跨栈一致性由
 * `scripts/audits/protocol-mirror-audit.mjs` 的 A 组校验。 */
export const VDFS_SEG_VALUE_MESSAGES = 'messages'

/**
 * 收件箱的场景语义（后端 `KIND_INBOX`，挂节点的 `seg`）。
 *
 * 与 [`VDFS_SEG_VALUE_MESSAGES`] 同款：段名是展示名（随后端文案可变），`seg`
 * 才是对外承诺的标识。前端按它把收件箱从智能体内部的若干并列集合里认出来。
 */
export const VDFS_SEG_VALUE_INBOX = 'inbox'

/**
 * 智能体地址方案（**运行期数据**）。
 *
 * - `mountDir`    挂载目录地址（如 `<根>/agent`、`agent/<id>/agent`）
 * - `messagesSeg` 转写列表的段名（展示名，随后端下发）
 * - `inboxSeg`    收件箱的段名（同上，按 `VDFS_SEG_VALUE_INBOX` 认出）
 *
 * 解析见 `services/adrScheme.ensureAgentScheme()`。之所以是值而不是
 * 常量：`schemas/` 不允许反向依赖 `services/`，而这几项是列目录才能拿到的。
 *
 * **挂载目录不是唯一的**（子智能体空间各有一份 `agent` 挂载），因此方案
 * **按挂载目录**缓存，而不是全局一份——「智能体住在哪个空间」是地址的一部分。
 */
export interface AdrAgentScheme {
  mountDir: string
  messagesSeg: string
  inboxSeg: string
}

// ==================== 智能体运行态（智能体节点的场景属性） ====================
//
// 智能体「忙不忙 / 上一轮怎么结束的」是**智能体节点的属性**，不是事件：
//
//   status             = 'working' | 'active' | 'failed'
//   attributes.outcome = 'completed' | 'aborted' | 'failed'   （上一轮的结局）
//   attributes.error   = "<面向用户的短消息>"                   （仅 failed 时存在）
//
// 于是前端不需要「知道上一条事件是什么」就能渲染正确——这正是
// `eventBus.replayBuffer`（切智能体防乱序缓冲）可以被删掉的原因。
// 见 `../../../../crates/symbio-plugin-agent/src/docs/105-node-state-streaming.md` §3.3。

/** 结局：正常结束 */
export const OUTCOME_COMPLETED = 'completed'
/** 结局：用户中止 */
export const OUTCOME_ABORTED = 'aborted'
/** 结局：以错误结束 */
export const OUTCOME_FAILED = 'failed'

export type AgentOutcome = 'completed' | 'aborted' | 'failed'

/**
 * 结束提示音的类型 —— **就是** `AgentOutcome`（音色由结局决定，故取别名而非另写一份）。
 *
 * 用别名的收益是**穷尽性检查**：提示音表是 `Record<CompletionKind, …>`，后端若
 * 新增一个结局取值，音色表会**编译报错**，逼着人决定它该响什么——比静默落到
 * 默认音色好。此前这三个取值有三份独立定义（`stores/soundSettings.ts` 一份、
 * `services/completionChime.ts` 引用它、`Appearance.vue` 里还有一份内联字面量联合）。
 */
export type CompletionKind = AgentOutcome

/** 智能体运行态（智能体节点的三个取值 + 三个场景属性） */
export interface AgentRuntime {
  /** 节点状态：`working` / `active` / `failed` */
  status: string
  /** 上一轮的结局（从未跑过任何一轮时为 undefined） */
  outcome?: AgentOutcome
  /** 面向用户的错误短消息（仅 `failed` 时存在） */
  error?: string
}

/**
 * 从节点视图读出智能体运行态（纯函数：缺字段即缺省，**不做推断**）。
 *
 * `error` 取节点自述的 `attributes.error`——它覆盖「状态发生在任何消息节点
 * 创建之前」这一类（能力收集失败 / provider 解析失败 / transport 级失败），
 * 此时没有任何失败节点可承载它。
 *
 * **漏读一个属性的代价不是"少显示一条"，而是整条状态被静默丢弃**：后端
 * `AgentStateChange` 写进节点、前端却读不出来，UI 永远看不到它，且不报错。
 * 两个属性（`outcome` / `error`）都必须在此落地。
 */
export function agentRuntimeOf(
  node: Partial<Pick<AdrNode, 'status' | 'outcome' | 'error'>>,
): AgentRuntime {
  const attrs = node as unknown as Record<string, unknown>
  const outcome = attrs.outcome
  const error = attrs.error
  const rt: AgentRuntime = { status: node.status ?? 'active' }
  if (outcome === OUTCOME_COMPLETED || outcome === OUTCOME_ABORTED || outcome === OUTCOME_FAILED) {
    rt.outcome = outcome
  }
  if (typeof error === 'string' && error) rt.error = error
  return rt
}

/** 结局 → 提示音音色（纯映射；未知结局按正常结束处理） */
export function chimeKindOfOutcome(outcome?: AgentOutcome): CompletionKind {
  if (outcome === OUTCOME_ABORTED) return 'aborted'
  if (outcome === OUTCOME_FAILED) return 'failed'
  return 'completed'
}

/**
 * 节点自报的**场景语义**（后端 `NODE_KEY_SEG`，经 `attributes` flatten 到顶层）。
 *
 * 与 {@link AdrNode.kind} 的分工是硬的：`kind` 只答**形态**（`file` / `dir`），
 * 本函数答**是哪一类东西**（转写段 / 收件箱 / 子智能体清单…）。机制不读它，
 * 读它的是消费方——因此后端加一种场景，前端不必改内核，只需在这里认。
 */
export function adrSegOf(node: Record<string, unknown> | null | undefined): string | undefined {
  const seg = node?.seg
  return typeof seg === 'string' && seg ? seg : undefined
}

/** 生效的呈现扩展名：显式 ext 优先，否则由 name 推导 */
export function adrExtOf(node: AdrNode): string | undefined {
  const explicit = node.ext?.trim()
  if (explicit) return explicit
  const base = node.name.split('/').pop() ?? node.name
  const dot = base.lastIndexOf('.')
  if (dot <= 0 || dot === base.length - 1) return undefined
  return base.slice(dot + 1).toLowerCase()
}

/**
 * 从插件错误文案位还原字段级校验错误。
 *
 * 后端把 `AdrValidationError` 序列化为 JSON 放在错误文案里；非本协议载荷
 * （纯文本）返回 null，调用方按纯文本展示。
 */
export function parseAdrValidation(raw: unknown): AdrValidationError | null {
  const text = typeof raw === 'string' ? raw : String((raw as Error)?.message ?? '')
  // 后端错误前缀（PluginError::ValidationError 的 Display）后接 JSON 载荷
  const start = text.indexOf('{')
  if (start < 0) return null
  try {
    const parsed = JSON.parse(text.slice(start)) as AdrValidationError
    if (Array.isArray(parsed?.fields) || typeof parsed?.message === 'string') return parsed
    return null
  } catch {
    return null
  }
}
