#!/usr/bin/env node
/**
 * protocol-mirror-audit — 跨栈协议常量的**镜像一致性**守卫
 *
 * ## 它守的是什么（五组）
 *
 * **A. 常量镜像**（后端与前端必须**逐字相等**）
 *   前端持有的 `VDFS_*` / `ADR_ACTION_*` 常量是后端协议词的**副本**——它拿这些词拼地址、认目录、
 *   选渲染器、判状态。副本漂移不会有任何测试变红，只会在运行期表现为
 *   「消息读不到 / 渲染器选错 / 状态判反」，所以要有专门的检查。
 *
 *   本组**自动发现**：扫后端两个常量源 + 前端 `schemas/adr.ts`，取同名交集逐条
 *   比对。新增一个常量即自动进入守卫——**不需要改本脚本**。此前是手工登记 3 条，
 *   剩下 26 条无人看守（一次性的体检报告只在 `git log`，条目 F-5）。
 *   名字不同的镜像登记在 `ALIASES`；前端自持（后端无对应）的常量必须登记在
 *   `LOCAL_ONLY` 并写明理由——**"没登记"会报错**，所以不会有静默的漏网。
 *
 * **B. 缺席检查**（前端**不得再出现**）
 *   会话的两个地址段（挂载段 `agent`、转写段 `消息`）已改为**运行期发现**
 *   （见 `packages/ui/src/services/adrScheme.ts`），前端不再持有它们。这两条保证
 *   它们不会悄悄回来——回来就是第二份真相。
 *
 * **C. 闭集词表**（取值**集合**必须相等）
 *   后端 `#[serde(rename_all = "snake_case")]` 的**闭集枚举**是跨栈契约：前端按
 *   这些词分发渲染与业务规则。枚举加一个变体而前端词表没跟，那条变更会被前端
 *   当成「未知词」静默丢弃——`aborted` 曾因此让中止后的 Turn 显示成已完成、
 *   重试入口不出现。
 *
 *   比对的是**取值集合**，不是顺序（顺序对前端无意义，故不比）。
 *   只查 `rename_all = "snake_case"` 的枚举：少了这个声明，serde 会用变体名原名
 *   （`ToolCall`），下面那套转换就会「看起来正确」而实际全错——所以声明本身也是
 *   被检查项。
 *
 * **D. 结构体字段**（前端字段必须能在后端找到）
 *   A / C 两组守的是**取值**，这一组守**字段名**。后端把 `parent_id` 改名、前端
 *   还读旧名时，读到的永远是 `undefined`——**编译期不报、运行期不报**，只表现为
 *   "某个功能悄悄不工作了"。它比常量漂移更难发现，所以要有守卫。
 *
 *   只查一个方向：**前端持有的字段必须在后端线格式里存在**（或登记在 `tsLocal`
 *   作为"前端自持"）。反方向不查——前端不必镜像后端全部字段，多一个字段不构成
 *   问题，少一个才是。只比字段名不比类型：类型映射正则读不出来，而"改字段名"本就是
 *   后端最常见的契约变更。
 *
 *   线路层信封（`PluginMessageWire` ↔ `PluginMessage`）也登记在这一组：它是**唯一**
 *   一份手写 TS 副本、又不属于任何业务 schema，此前只被 E 组指针指着。两个 `enum`
 *   （`PluginFrame` / `PluginPayloadWire`）的**变体集合**读不出来，由前端运行期的帧
 *   白名单兜底——那里收窄成 `Data|Error`，多一个变体会当场抛错，不是静默。
 *
 * **E. 跨栈导航头**（`Corresponding Frontend` / `Corresponding Backend` 必须指向真实文件）
 *   后端协议文件顶部写 `// Corresponding Frontend: <路径>`，前端镜像文件顶部写
 *   `// Corresponding Backend: <路径>`，两个方向都是**人**在两边之间跳转的入口。
 *   它腐烂得很安静：对面改名 / 删除后，头照旧指向旧路径，没人会被告知。实测 8 条里 **7 条悬空**，其中 6 条指向
 *   doc-link-allow D-010: 下一行的目录正是 E 组判出的那批悬空，史实叙述不是入链
 *   `packages/ui/src/protocols/`，而那个目录**从未在版本史里出现过**。
 *
 *   约定因此收紧为：**写了就必须指向真实文件；前端没有镜像就别写**——假指针比
 *   没有更糟（不写只是缺个跳转，写假的会让人以为那边有人在看）。
 *
 * ## 它**不**声称什么
 *
 * 判定基于正则读源码，不是 AST：注释掉的常量同样会命中（缺席检查因此偏严，
 * 这符合它的意图——连注释里都不该教人写回去）。
 *
 * D 组不解析 `Option<T>` / 泛型 / 嵌套类型，也不处理结构体级 `rename_all`
 * （遇到会**报错**而不是默默算错）。
 *
 * ## 用法
 *
 *   node scripts/audits/protocol-mirror-audit.mjs                # 审计本仓库
 *   node scripts/audits/protocol-mirror-audit.mjs --repo=<dir>   # 换仓库根（回归测试用）
 *
 * 退出码：0 = 全部通过；1 = 存在不一致 / 缺失 / 不应出现的常量。
 */
// @gate guard

import fs from 'node:fs'
import path from 'node:path'
import process from 'node:process'
import { fileURLToPath } from 'node:url'

// 配色统一走 `color.mjs`。**不要**在这里自己写 `\x1b`：本脚本此前手写了一份，
// 且把 `\x1b` 写丢了（`[31m` 少了 ESC）⇒ 终端与 CI 日志里显示的是**字面量**
// `[31m` 而不是红色，而两个回归测试都设了 `NO_COLOR=1`，正好绕过这条分支，
// 于是「守卫的输出坏了但守卫仍绿」。收成一份实现是唯一能根治这件事的办法。
import { red, green, yellow, dim } from '../color.mjs'
import { walkFiles } from '../fs-walk.mjs'
const walk = (dir) => walkFiles(dir, { exts: ['.ts', '.vue'], skipDirs: new Set(['__tests__']), tolerant: true })
const walkRs = (dir) => walkFiles(dir, { exts: ['.rs'], tolerant: true })


const scriptDir = path.dirname(fileURLToPath(import.meta.url))
const defaultRepo = path.resolve(scriptDir, '..', '..')

function argValue(name) {
  const hit = process.argv.find((a) => a.startsWith(`--${name}=`))
  return hit ? hit.slice(name.length + 3) : null
}

const REPO = argValue('repo') ? path.resolve(argValue('repo')) : defaultRepo

const OK = '✓'
const BAD = '✗'

// ==================== A. 常量镜像 ====================

//  C2b：VDFS 全族、`ChatNode` 与呈现读数随语法住 `symbio-kernel` crate，
// 这里的后端真源路径跟着搬（前端镜像不变）。
const VDFS_WORDS_RS = 'crates/symbio-platform/src/kernel/vdfs/words.rs'
const VDFS_ACCESS_RS = 'crates/symbio-platform/src/kernel/vdfs/access.rs'
const VDFS_NODE_RS = 'crates/symbio-platform/src/kernel/vdfs/node.rs'
const VDFS_CONTENT_RS = 'crates/symbio-platform/src/kernel/vdfs/content.rs'
const VDFS_ERROR_RS = 'crates/symbio-platform/src/kernel/vdfs/error.rs'
const VDFS_WRITE_RS = 'crates/symbio-platform/src/contract/vdfs_write.rs'
const VDFS_CHANGE_RS = 'crates/symbio-platform/src/kernel/vdfs/change.rs'
const VDFS_TS = 'packages/ui/src/schemas/adr.ts'

const CHAT_NODE_RS = 'crates/symbio-platform/src/kernel/chat/chat_node.rs'
const CHAT_NODE_TS = 'packages/ui/src/schemas/chat_node.ts'
// 投递信封（`message.post`）：跨容器动作，前端持有一份手写副本（常量 + 请求体 + 回执）。
const MESSAGE_POST_RS = 'crates/symbio-platform/src/contract/message_post.rs'
const MESSAGE_POST_TS = 'packages/ui/src/schemas/message_post.ts'
const DETAIL_RS = 'crates/symbio-platform/src/kernel/present/detail.rs'
const FORM_TS = 'packages/ui/src/schemas/adrForm.ts'
const RISK_LEVEL_RS = 'crates/symbio-platform/src/kernel/capability/mod.rs'
const AGENT_META_TS = 'packages/ui/src/schemas/agent_meta.ts'
const READING_RS = 'crates/symbio-platform/src/kernel/present/reading.rs'
const READING_TS = 'packages/ui/src/schemas/reading.ts'
// home 控制面四条路由：后端一份 `schemas.rs`（四个模块），前端一份 `schemas/home.ts`
// （四个同名 namespace）。见 [] 决策 2。
const HOME_SCHEMAS_RS = 'crates/symbio-plugin-home/src/schemas.rs'
const HOME_TS = 'packages/ui/src/schemas/home.ts'

// 线路层信封：后端 `transport.rs` 是唯一真源，前端 `services/plugin.ts` 是手写副本。
// 四个类型里只有容器字段名（`metadata` / `payload`）能被 D 组的正则读出来；
// 两个 `enum` 的**变体集合**由前端运行期的帧白名单（`ProtocolEnforcer`）兜底。
const TRANSPORT_RS = 'crates/symbio-platform/src/kernel/plugin/transport.rs'
const PLUGIN_TS = 'packages/ui/src/services/plugin.ts'

/** 后端常量源：自动发现其中 `VDFS_*` 前缀的 `&str` 常量 */
const RUST_CONST_FILES = [
  VDFS_WORDS_RS,
  // `vdfs_action` 通用信封已退役：每个动作独立持有 `ACTION_KEY`，前端的
  // `VDFS_ACTION_*` / `ADR_ACTION_*` 常量改由下面的 ALIASES 逐条指向各动作模块的真源。
]

/** 前端常量源 */
const TS_CONST_FILES = [VDFS_TS, MESSAGE_POST_TS]

/**
 * 名字不同、但确实是同一份协议词的镜像对。
 *
 * 为什么会有别名：前端有时要在名字里区分**用途**——`VDFS_ACT_*` 是"某个资源动作
 * 的键"，后端则按契约把动作标识命名为各模块的 `ACTION_KEY`；名字不同 ⇒ 自动发现看不见它们，
 * 因此必须显式登记。
 *
 * 会话域的四条（`VDFS_KIND_MESSAGES` / `VDFS_KIND_INBOX` / `VDFS_EXT_AGENT` /
 * `VDFS_EXT_MESSAGE`）属另一类：会话词表已**下沉**到会话插件
 * （`crates/symbio-plugin-agent/src/plugin/words.rs`，内核词表不再持有），前端仍按旧名镜像它们。
 * 指向那个文件即**继续受本组逐字比对**——下沉不该让镜像失去看守。
 */
const ALIASES = [
  // —— 「地址 + 动作」信封（2026-12）：动作键的单一真相在 contract，
  // 前端按 `VDFS_ACT_*` 镜像。动作键是 route path 之外的另一半，改名同样要两边一起改。
  {
    ts: 'VDFS_ACT_ROOT',
    rust: { file: 'crates/symbio-platform/src/contract/vdfs_root.rs', name: 'ACTION_KEY' },
    what: '进入地址空间：列出虚拟根（不给地址）',
  },
  {
    ts: 'VDFS_ACT_LIST',
    rust: { file: 'crates/symbio-platform/src/contract/vdfs_list.rs', name: 'ACTION_KEY' },
    what: '列目录',
  },
  {
    ts: 'VDFS_ACT_TREE',
    rust: { file: 'crates/symbio-platform/src/contract/vdfs_tree.rs', name: 'ACTION_KEY' },
    what: '树状遍历',
  },
  {
    ts: 'VDFS_ACT_STAT',
    rust: { file: 'crates/symbio-platform/src/contract/vdfs_stat.rs', name: 'ACTION_KEY' },
    what: '读元数据',
  },
  {
    ts: 'VDFS_ACT_READ',
    rust: { file: 'crates/symbio-platform/src/contract/vdfs_read.rs', name: 'ACTION_KEY' },
    what: '读内容',
  },
  {
    ts: 'VDFS_ACT_WRITE',
    rust: { file: 'crates/symbio-platform/src/contract/vdfs_write.rs', name: 'ACTION_KEY' },
    what: '写内容（载荷 `{content:{text|b64,create?}}`）',
  },
  {
    ts: 'VDFS_ACT_DELETE',
    rust: { file: 'crates/symbio-platform/src/contract/vdfs_delete.rs', name: 'ACTION_KEY' },
    what: '删除节点',
  },
  // 通用 `vdfs.action` 信封已退役：节点动作各自拥有动作键与契约载荷，
  // 前端按动作逐条镜像（见下面 VDFS_ACTION_TEST / EXPORT / ... 各条）。
  {
    ts: 'VDFS_ACT_WATCH',
    rust: { file: 'crates/symbio-platform/src/contract/vdfs_watch.rs', name: 'ACTION_KEY' },
    what: '订阅某地址的变更',
  },
  {
    ts: 'VDFS_ACT_UNWATCH',
    rust: { file: 'crates/symbio-platform/src/contract/vdfs_unwatch.rs', name: 'ACTION_KEY' },
    what: '取消订阅某地址的变更',
  },

  // —— 节点动作键（通用 `vdfs.action` 信封已退役，每动作独立持有 ACTION_KEY）。
  // 前端仍按 `VDFS_ACTION_*` 镜像；真源按动作归属分处 contract 各动作模块与
  // agent 的会话动作模块。改名必须两边一起改，这组别名让它们继续受逐字比对。
  {
    ts: 'VDFS_ACTION_TEST',
    rust: { file: 'crates/symbio-platform/src/contract/vdfs_test.rs', name: 'ACTION_KEY' },
    what: '节点动作：连接测试',
  },
  {
    ts: 'VDFS_ACTION_EXPORT',
    rust: { file: 'crates/symbio-platform/src/contract/vdfs_export.rs', name: 'ACTION_KEY' },
    what: '节点动作：导出打包',
  },
  {
    ts: 'VDFS_ACTION_IMPORT',
    rust: { file: 'crates/symbio-platform/src/contract/vdfs_import.rs', name: 'ACTION_KEY' },
    what: '节点动作：导入整包',
  },
  {
    ts: 'MESSAGE_POST',
    rust: { file: MESSAGE_POST_RS, name: 'ACTION_KEY' },
    what: '投递动作：把一条消息交给一个容器（房间 / 会话）',
  },
  {
    ts: 'ADR_ACTION_STATS',
    rust: { file: 'crates/symbio-plugin-agent/src/plugin/actions.rs', name: 'stats' },
    what: '会话动作：读事实源四列读数（原 agent/stats 路由）',
  },
  {
    ts: 'ADR_ACTION_SANDBOX_GRANT',
    rust: { file: 'crates/symbio-plugin-sandbox/src/plugin.rs', name: 'SANDBOX_GRANT_ACTION_KEY' },
    what: '沙箱档案动作：永久放行（原 sandbox/grant 路由）',
  },
  {
    ts: 'ADR_ACTION_SANDBOX_COPY',
    rust: { file: 'crates/symbio-plugin-sandbox/src/detail.rs', name: 'ACTION_COPY' },
    what: '沙箱档案动作：复制为可编辑档案',
  },
  {
    ts: 'ADR_ACTION_CHANGES',
    rust: { file: 'crates/symbio-plugin-agent/src/plugin/actions.rs', name: 'changes' },
    what: '会话动作：读改过的文件清单（原 agent/changes 路由）',
  },
  {
    ts: 'ADR_ACTION_TRUNCATE',
    rust: { file: 'crates/symbio-plugin-agent/src/plugin/actions.rs', name: 'truncate' },
    what: '会话动作：截断（删除该条目及其后全部）',
  },
  {
    ts: 'ADR_ACTION_CLEAR',
    rust: { file: 'crates/symbio-plugin-agent/src/plugin/actions.rs', name: 'clear' },
    what: '会话动作：清空列表',
  },
  {
    ts: 'ADR_ACTION_ABORT',
    rust: { file: 'crates/symbio-plugin-agent/src/plugin/actions.rs', name: 'abort' },
    what: '会话动作：中止活动',
  },
  {
    ts: 'ADR_ACTION_EXPAND_SKELETON',
    rust: { file: 'crates/symbio-plugin-agent/src/plugin/actions.rs', name: 'expand_skeleton' },
    what: '会话动作：惰性重取骨架子树',
  },
  {
    ts: 'ADR_ACTION_SWITCH_BRANCH',
    rust: { file: 'crates/symbio-plugin-agent/src/plugin/actions.rs', name: 'switch_branch' },
    what: '会话动作：切换候选答复分支',
  },
  {
    ts: 'ADR_ACTION_PLUGINS',
    rust: { file: 'crates/symbio-platform/src/contract/plugin_registry.rs', name: 'list' },
    what: '容器根动作：列出插件注册表',
  },
  {
    ts: 'ADR_ACTION_ENABLE',
    rust: { file: 'crates/symbio-platform/src/contract/plugin_registry.rs', name: 'enable' },
    what: '容器根动作：启用插件',
  },
  {
    ts: 'ADR_ACTION_DISABLE',
    rust: { file: 'crates/symbio-platform/src/contract/plugin_registry.rs', name: 'disable' },
    what: '容器根动作：停用插件',
  },
  {
    ts: 'VDFS_PLUGINS_FIELD',
    rust: { file: 'crates/symbio-platform/src/contract/plugin_registry.rs', name: 'PLUGINS_FIELD' },
    what: '插件注册表列表回包 `data` 的字段名',
  },
  {
    ts: 'VDFS_PLUGIN_NAME_FIELD',
    rust: { file: 'crates/symbio-platform/src/contract/plugin_registry.rs', name: 'NAME_FIELD' },
    what: '启停动作载荷 / 安装表单里的插件名字段',
  },
  {
    // ：event_bus 线上契约按规则 B 迁入 symbio-contract（sdk 侧只留投递机制面）。
    ts: 'VDFS_EVENT_KIND',
    rust: { file: 'crates/symbio-platform/src/contract/event_bus.rs', name: 'EVENT_BUS_KIND_VDFS' },
    what: 'VDFS 变更的总线频道名',
  },
  {
    ts: 'VDFS_BUS_RESYNC',
    rust: { file: 'crates/symbio-platform/src/contract/event_bus.rs', name: 'EVENT_BUS_RESYNC_MARKER_TYPE' },
    what: '总线背压指令：通道曾满，消费端请重读作用域（不是一条变更）',
  },
  {
    ts: 'VDFS_KIND_MESSAGES',
    rust: { file: 'crates/symbio-plugin-agent/src/plugin/words.rs', name: 'KIND_MESSAGES' },
    what: '会话转写列表的场景类型（消费端按它发现转写，不硬编码段名）',
  },
  {
    ts: 'VDFS_KIND_INBOX',
    rust: { file: 'crates/symbio-plugin-agent/src/plugin/words.rs', name: 'KIND_INBOX' },
    what: '会话收件箱的场景类型（待发消息与已发生消息靠它区分）',
  },
  {
    ts: 'VDFS_EXT_AGENT',
    rust: { file: 'crates/symbio-plugin-agent/src/plugin/words.rs', name: 'EXT_AGENT' },
    what: '会话工作区（实时对话流）的呈现扩展名',
  },
  {
    ts: 'VDFS_EXT_MESSAGE',
    rust: { file: 'crates/symbio-plugin-agent/src/plugin/words.rs', name: 'EXT_MESSAGE' },
    what: '单条对话消息的呈现扩展名',
  },
  {
    ts: 'VDFS_EXT_ROOM',
    rust: { file: 'crates/symbio-plugin-chat/src/plugin.rs', name: 'EXT_ROOM' },
    what: '群聊房间工作区（消息流 + 成员 + 输入面）的呈现扩展名',
  },
  {
    ts: 'VDFS_EXT_AGENT',
    rust: { file: 'crates/symbio-plugin-agent/src/plugin.rs', name: 'EXT_AGENT' },
    what: '智能体对话工作区（节点流 + 输入面）的呈现扩展名',
  },
  {
    ts: 'VDFS_EXT_READING',
    rust: { file: 'crates/symbio-platform/src/kernel/vdfs/words.rs', name: 'VDFS_EXT_READING' },
    what: '只读读数面板（ReadingPanel 方言）的呈现扩展名',
  },
  {
    ts: 'VDFS_EXT_MODEL',
    rust: { file: 'crates/symbio-plugin-model/src/lib.rs', name: 'PLUGIN_ID_MODEL' },
    what: '「模型」类别的挂载点自述（首启引导据此认出「模型配在哪」）',
  },
]

/**
 * 前端**自持**的 `VDFS_*` 常量（后端没有对应协议词）。
 *
 * 这是逃生舱：能进这里说明它**不是**跨栈契约，而是前端自己的概念。
 * 每条必须写明理由——「后端没有对应」这件事本身要经得起复核。
 *
 * **当前为空**，且这个状态是刚刚挣来的：曾经这里有两条
 * （`VDFS_NEW_ENTRY_TYPE` / `VDFS_NEW_ENTRY_IMPORT`），它们是「新建」提示态里
 * 那两个入口按钮的动作 id。整包导入改走详情页动作（`VDFS_ACTION_IMPORT`，
 * 见 ）之后，前端不再有自己的动作词汇——**每一个动作名都由后端解释**，
 * 于是没有任何一条常量需要留在这个逃生舱里。空着是对的：它意味着「前端不认识
 * 任何后端不认识的动词」这条不变式现在是**结构性成立**的，不是靠登记维持的。
 */
const LOCAL_ONLY = []

// ==================== B. 缺席检查 ====================

/**
 * 前端**不得再出现**的常量。
 *
 * 智能体地址段已改为运行期发现（`services/adrScheme.ts`）：挂载段按「挂载点声明
 * 可新建 `ext = agent`」认出来，转写段按 `kind = VDFS_KIND_MESSAGES` 认出来。
 * 前端持有它们就是第二份真相——这两条防止它们悄悄回来。
 */
const ABSENT = [
  {
    name: 'VDFS_AGENT_DIR',
    what: '会话挂载段常量（应由 adrScheme 运行期发现）',
    pattern: /\bVDFS_AGENT_DIR\b/,
  },
  {
    name: 'VDFS_SEG_MESSAGES',
    what: '转写段常量（应由 adrScheme 按 kind 发现）',
    pattern: /\bVDFS_SEG_MESSAGES\b/,
  },
  {
    name: 'agent_id / agentId / parent_agent_id',
    what: '会话身份只有完整 agent_adr；消息主键 parent_id 不在此列',
    pattern: /\b(?:agent_id|agentId|parent_agent_id|parentAgentId)\b/,
  },
  {
    name: 'model_id / modelId / sandbox_id / sandboxId / room_id / roomId',
    what: '资源选择只传完整 model_adr / sandbox_adr / room_adr；适配器 providerId 不在此列',
    pattern: /\b(?:model_id|modelId|sandbox_id|sandboxId|room_id|roomId)\b/,
  },
  {
    name: 'principal_id / principalId',
    what: '主体身份只有完整 principal_adr；消息与提及的目标主键不在此列',
    pattern: /\b(?:principal_id|principalId)\b/,
  },
  {
    name: 'adrAgentAddr / adrMessageAddr / adrInboxAddr / adrPrincipalAddr / parseAdrAddr（含旧 vdfs 前缀）',
    what: '前端不得拼接或解析会话内部地址；使用节点 path、写回执 adr 或 owner 动作',
    pattern: /\b(?:vdfs|adr)(?:AgentAddr|MessageAddr|InboxAddr|PrincipalAddr)\b|\bparse(?:Vdfs|Adr)AgentAddr\b/,
  },
]

// ==================== C. 闭集词表 ====================

/**
 * 后端**闭集的取值集合** ↔ 前端**词表数组**。
 *
 * 对应关系无法自动推断（`NodeRole` ↔ `CHAT_ROLES` 名字不同），故显式登记；
 * 但登记后**取值**是自动提取比对的——枚举加变体、词表加取值，两边立刻对上账。
 *
 * 后端表达闭集有**两种**手段，两种都收：
 * - `enum` + `#[serde(rename_all = "…")]` —— 按声明的取值转换（见 `CASE_CONVERTERS`）；
 * - `constPrefix`（一组 `pub const PREFIX_*: &str = "…"`）—— 字面即线上取值。
 *
 * 只认第一种会让第二种长期无人看守：当初 `OPTION_PICK_*` 就是这么漏的——它被
 * 登记成「消费方在前端」，而前端那份其实是**独立硬编码**的第二份抄本，与 Rust
 * 常量没有任何引用关系（那套机制已于 2026-09-23 整体下线，闭集迁到
 * `detail.rs::DETAIL_PICK_*` ↔ `vdfs-form.ts::DETAIL_PICKS`）。
 */
const ENUM_SETS = [
  {
    what: '消息角色',
    rust: { file: CHAT_NODE_RS, enum: 'NodeRole' },
    ts: { file: CHAT_NODE_TS, array: 'CHAT_ROLES' },
  },
  {
    what: '消息类型',
    rust: { file: CHAT_NODE_RS, enum: 'NodeKind' },
    ts: { file: CHAT_NODE_TS, array: 'NODE_KINDS' },
  },
  {
    what: '消息状态',
    rust: { file: CHAT_NODE_RS, enum: 'NodeStatus' },
    ts: { file: CHAT_NODE_TS, array: 'NODE_STATUSES' },
  },
  {
    what: '会话恢复动作',
    rust: { file: CHAT_NODE_RS, enum: 'ResumeAction' },
    ts: { file: CHAT_NODE_TS, array: 'RESUME_ACTIONS' },
  },
  {
    what: '工具风险等级',
    // ⚠️ 这条是 `rename_all = "lowercase"`（不是 `snake_case`）：本组**自动读取**
    // 声明的取值并选用对应的转换规则，故两者都能守。此前只认 `snake_case`，
    // 于是它在前端 `schemas/agent_meta.ts` 的镜像（`AGENT_RISK_LEVELS`）
    // 长期无人看守——「枚举类型对了但属性取值没覆盖到」是守卫自己的漏。
    rust: { file: RISK_LEVEL_RS, enum: 'CapabilityRiskLevel' },
    ts: { file: AGENT_META_TS, array: 'AGENT_RISK_LEVELS' },
  },
  {
    what: '机制原生取值原语（详情表单）',
    // 「原生取值」从级联选项体系搬进了**通用方言**：`pick` 现在是任何详情
    // 表单字段都能声明的能力（`DetailField::pick`），不再是选项专属。取值集合的
    // 唯一定义处随之迁到 `schemas/adrForm.ts::DETAIL_PICKS`，本条按 `DETAIL_PICK_`
    // 前缀提取后端取值逐词比对。
    rust: { file: DETAIL_RS, constPrefix: 'DETAIL_PICK_' },
    ts: { file: FORM_TS, array: 'DETAIL_PICKS' },
  },
  {
    what: '读数面板语气',
    // 前端原先写成裸联合 `'normal' | 'warn'`：后端加一档时前端不会红。先有
    // `READING_TONES` 数组再派生类型，本组才能逐词对上账。
    rust: { file: READING_RS, enum: 'ReadingTone' },
    ts: { file: READING_TS, array: 'READING_TONES' },
  },
]

// ==================== D. 结构体字段 ====================

/**
 * 后端**结构体** ↔ 前端**接口**。
 *
 * 登记原则：**前端确实镜像了它、且漂移代价高**的才进来。前端不必镜像全部结构体
 * （很多响应只是取几个字段就用掉了），把没有镜像关系的对塞进来只会制造噪音。
 *
 * 判据是「前端**逐字段**镜像了它」：字段一个不落地抄了一遍，就说明前端把这套形状
 * 当成了自己的契约——此时后端改一个字段名，前端读到的就是 `undefined`。反过来，
 * 前端只挑几个字段用的响应结构不进这里：它本来就该按需取，多抄反而不必。
 *
 * `tsLocal` 是前端**自持**的字段（后端不下发、前端自己组装的）——每条必须写明
 * 理由。没登记又对不上的，一律报错：报错信息里给出三条出路（改名 / 登记 / 删掉）。
 *
 * ## 新增一条登记的步骤（顺序有语义）
 *
 * 1. **先探，再登记**。写个一次性探针复用本文件的 `rustStructFields` /
 *    `tsInterfaceFields` 逐对比对，确认**差异为 0** 再登记。差异非 0 说明前端已经
 *    漂移了——那要**先修前端**（或确认这是有意的自持，走 `tsLocal`），而不是把
 *    红的登记进来。
 * 2. **登记**。加进 `STRUCT_SETS`，`what` 写人话（报错信息里只出现 `what` 与结构体名，
 *    不写清用途等于让人回头读源码）。
 * 3. **同步铺夹具**（`protocol-mirror-audit.test.mjs` 的 `BASE`）。**少铺一对，基线
 *    就会因「结构体 / 接口不存在」变红**——这是刻意的耦合，保证夹具与本清单不脱节。
 * 4. **跑门禁**：`node scripts/gate.mjs --only=docs,facts`（它会先跑本脚本自己的回归
 *    测试，再跑真仓库）。只跑真仓库不够——真仓库全绿只证明"现在没漂"，不证明"漂了
 *    会红"。
 */
const STRUCT_SETS = [
  {
    what: '投递信封（`message.post` 的请求体：一个信封，两个容器按地址解释字段）',
    rust: { file: MESSAGE_POST_RS, struct: 'Request' },
    ts: { file: MESSAGE_POST_TS, interface: 'MessagePostRequest' },
  },
  {
    what: '线路层消息容器（HTTP/WS 与进程内直连共用同一份线上格式）',
    rust: { file: TRANSPORT_RS, struct: 'PluginMessageWire' },
    ts: { file: PLUGIN_TS, interface: 'PluginMessage' },
  },
  {
    what: '会话消息',
    rust: { file: CHAT_NODE_RS, struct: 'ChatNode' },
    ts: { file: CHAT_NODE_TS, interface: 'ChatNode' },
    tsLocal: {
      parent: '树形展开：前端按 parent_id 组装的父引用（后端只给扁平列表）',
      children: '树形展开：前端按 parent_id 组装的子列表（后端只给扁平列表）',
    },
  },
  {
    what: 'VDFS 节点',
    rust: { file: VDFS_NODE_RS, struct: 'VdfsNode' },
    ts: { file: VDFS_TS, interface: 'AdrNode' },
  },
  {
    what: 'VDFS 条目（地址 + 扁平展开的节点；两侧都 flatten，故这里只比 `path`——节点字段由上一对覆盖）',
    rust: { file: VDFS_NODE_RS, struct: 'VdfsItem' },
    ts: { file: VDFS_TS, interface: 'AdrItem' },
  },
  {
    what: 'VDFS 变更',
    rust: { file: VDFS_CHANGE_RS, struct: 'VdfsChange' },
    ts: { file: VDFS_TS, interface: 'AdrChange' },
  },
  {
    what: 'VDFS 访问位',
    rust: { file: VDFS_ACCESS_RS, struct: 'VdfsAccess' },
    ts: { file: VDFS_TS, interface: 'AdrAccess' },
  },
  {
    what: 'VDFS 节点内容',
    rust: { file: VDFS_CONTENT_RS, struct: 'VdfsContent' },
    ts: { file: VDFS_TS, interface: 'AdrContent' },
  },
  {
    what: 'VDFS 可新建类型',
    rust: { file: VDFS_NODE_RS, struct: 'AdrNewType' },
    ts: { file: VDFS_TS, interface: 'AdrNewType' },
  },
  {
    what: 'VDFS 写入响应',
    rust: { file: VDFS_WRITE_RS, struct: 'Response' },
    ts: { file: VDFS_TS, interface: 'AdrWriteResponse' },
  },
  {
    what: 'VDFS 字段错误',
    rust: { file: VDFS_ERROR_RS, struct: 'VdfsFieldError' },
    ts: { file: VDFS_TS, interface: 'AdrFieldError' },
  },
  {
    what: 'VDFS 校验错误',
    rust: { file: VDFS_ERROR_RS, struct: 'VdfsValidationError' },
    ts: { file: VDFS_TS, interface: 'AdrValidationError' },
  },
  {
    what: '详情条件谓词',
    rust: { file: DETAIL_RS, struct: 'DetailCondition' },
    ts: { file: FORM_TS, interface: 'DetailCondition' },
  },
  {
    what: '详情选项',
    rust: { file: DETAIL_RS, struct: 'DetailOption' },
    ts: { file: FORM_TS, interface: 'DetailOption' },
  },
  {
    what: '详情表格列',
    rust: { file: DETAIL_RS, struct: 'DetailColumn' },
    ts: { file: FORM_TS, interface: 'DetailColumn' },
  },
  {
    what: '详情表单字段',
    rust: { file: DETAIL_RS, struct: 'DetailField' },
    ts: { file: FORM_TS, interface: 'DetailField' },
  },
  {
    what: '详情分区',
    rust: { file: DETAIL_RS, struct: 'DetailSection' },
    ts: { file: FORM_TS, interface: 'DetailSection' },
  },
  {
    what: '详情预设项',
    rust: { file: DETAIL_RS, struct: 'DetailPreset' },
    ts: { file: FORM_TS, interface: 'DetailPreset' },
  },
  {
    what: '详情预设联动',
    rust: { file: DETAIL_RS, struct: 'DetailPresetSpec' },
    ts: { file: FORM_TS, interface: 'DetailPresetSpec' },
  },
  {
    what: '详情徽标',
    rust: { file: DETAIL_RS, struct: 'DetailBadge' },
    ts: { file: FORM_TS, interface: 'DetailBadge' },
  },
  {
    what: '详情动作',
    rust: { file: DETAIL_RS, struct: 'DetailAction' },
    ts: { file: FORM_TS, interface: 'DetailAction' },
  },
  {
    what: '详情页定义',
    rust: { file: DETAIL_RS, struct: 'DetailDefinition' },
    ts: { file: FORM_TS, interface: 'DetailDefinition' },
  },
  {
    what: '读数行（读数面板的跨栈契约）',
    rust: { file: READING_RS, struct: 'ReadingRow' },
    ts: { file: READING_TS, interface: 'ReadingRow' },
  },
  {
    what: '读数分区',
    rust: { file: READING_RS, struct: 'ReadingSection' },
    ts: { file: READING_TS, interface: 'ReadingSection' },
  },
  {
    what: '读数条形几何（[]：会话上下文水位复用的通用几何槽，渲染器只认 level/marks/tone）',
    rust: { file: READING_RS, struct: 'ReadingBar' },
    ts: { file: READING_TS, interface: 'ReadingBar' },
  },
  {
    what: '读数面板',
    rust: { file: READING_RS, struct: 'ReadingPanel' },
    ts: { file: READING_TS, interface: 'ReadingPanel' },
  },
  // ── home 四条控制面分支的载荷（相应批次 段二 / [] 决策 2）────────────
  //
  // 这一族**必须**带模块限定：`crates/symbio-plugin-home/src/schemas.rs` 里四个模块各有一个
  // `Response`，不限定就会拿第一个匹配去比四个接口。前端把同名结构体放进**同名
  // namespace**，两侧的类型名与限定词逐字一致。
  {
    what: 'home 重载请求（切 homedir）',
    rust: { file: HOME_SCHEMAS_RS, struct: 'Request', module: 'home_reload' },
    ts: { file: HOME_TS, interface: 'Request', namespace: 'home_reload' },
  },
  {
    what: 'home 重载响应（切 homedir + 重建子插件）',
    rust: { file: HOME_SCHEMAS_RS, struct: 'Response', module: 'home_reload' },
    ts: { file: HOME_TS, interface: 'Response', namespace: 'home_reload' },
  },
  {
    what: 'home 工作区读取响应',
    rust: { file: HOME_SCHEMAS_RS, struct: 'Response', module: 'home_get_workspace' },
    ts: { file: HOME_TS, interface: 'Response', namespace: 'home_get_workspace' },
  },
  {
    what: 'home 工作区切换响应',
    rust: { file: HOME_SCHEMAS_RS, struct: 'Response', module: 'home_set_workspace' },
    ts: { file: HOME_TS, interface: 'Response', namespace: 'home_set_workspace' },
  },
  {
    what: 'home 系统目录读数响应',
    rust: { file: HOME_SCHEMAS_RS, struct: 'Response', module: 'home_get_homedir' },
    ts: { file: HOME_TS, interface: 'Response', namespace: 'home_get_homedir' },
  },
  {
    what: 'home 切换工作区的请求载荷',
    rust: { file: HOME_SCHEMAS_RS, struct: 'Request', module: 'home_set_workspace' },
    ts: { file: HOME_TS, interface: 'Request', namespace: 'home_set_workspace' },
  },
]

// ==================== H. meta 键白名单 ====================

/**
 * 前端从 `ChatNode.meta` 读的键 ↔ 它的后端 owner。
 *
 * **为什么要有这一组**：D 组守 `ChatNode` 的顶层字段，但 `meta` 是一个自由 JSON
 * 键袋——后端改一个键名，前端读到的就是 `undefined`，编译不报、运行不报，
 * 只表现为「少渲染一列」。本组把「前端读的每个 meta 键」变成必须登记的契约：
 *
 * - **读点 ⊆ 白名单**：白名单外出现 `meta.X` / `meta?.X` / `node.meta.X` ⇒ 红。
 *   新增读点必须先登记，登记时写明后端 owner。
 * - **后端拥有的键仍在 owner 文件里**：`owner` 非空时，该键字面必须仍在 owner
 *   文件里出现 ⇒ 否则红（后端改名 / 删除后，前端那条读点会静默读 `undefined`）。
 *   前端自持的键（`owner: null`）只做第一条。
 *   owner 取**当前真正读/写这个键的那一份文件**：写方退场、只剩读方时，owner 就是
 *   读方（环侧旧写方随 B2 删除后就是这种情况，别再挂到已经没有写方的文件上）。
 *
 * **已知边界**：第二条判的是「字面从 owner 文件里整词消失」，不是「语义上不再
 * 产出」——`error` 这类通用词在 owner 文件里另有用途时，改名不会立刻红。
 *
 * **最省的一条清偿是删掉读点**：压缩与记忆的七个数字键（`compact_trigger` /
 * `context_limit` / `before_tokens` / `after_tokens` / `dropped` / `post_tokens` /
 * `transcript_path`）原先在这里登记，因为前端要拿它们自己拼口径；[] 把口径
 * 搬回后端排成 `node.stats` 的行之后，**前端一个都不读了**，登记随之撤掉——
 * 漂移面从两处变成零处，比给键名生成常量更彻底。剩下的键仍是前端真在读的契约。
 *
 * **扫描范围**：只扫「提到了 `ChatNode`」的前端生产文件。`meta` 是同名重灾区
 * （日志对象、VDFS 详情、`import.meta`），按类型用法过滤比按变量名过滤可靠。
 * 注释与字符串在扫描前被掩成空格（保留行号），注释里提字段名不算读点。
 */
const META_KEYS = [
  {
    key: 'compacted',
    owner: 'crates/symbio-plugin-agent/src/stats_reading.rs',
    what: '压缩后的历史记忆标记（后端在读数面按它认快照；渲染成记忆而非用户气泡）',
  },
  {
    // 重试留下的「并存几支 + 一个选中态」在节点上的投影（ 口径 1）。
    key: 'branch',
    owner: 'crates/symbio-plugin-agent/src/projections/branch.rs',
    what: '分支标注 {group, candidates, index, total, selected}：这一支在组里的位置与「此刻读哪一支」',
  },
  {
    // `flat` 档升根的节点没有 `parent_id`，子树同一性靠它补上（「子树同一性只有一份实现」）。
    // /B6：写口由 turn_root 改成 scope_root（未发布产品，无存量需兼容，旧键直接删除）。
    key: 'scope_root',
    owner: 'crates/symbio-plugin-agent/src/projections/node_build.rs',
    what: '本轮升根节点的作用域根锚：子树口径 = `parent_id` ∪ 本键，两侧各写一份必漂',
  },
  {
    key: 'error',
    owner: 'packages/ui/src/registry/messageFacts.ts',
    what: '失败原因（兜底读点：失败文本已由重建面写进父节点顶层 `error`，本键只剩前端兜底）',
  },
  {
    key: 'failure_kind',
    owner: 'crates/symbio-plugin-agent/src/rebuild.rs',
    what: '失败类别（重建面从 `artifact.added` 载荷搬进节点 meta，决定可恢复动作）',
  },
  {
    key: 'started_at',
    owner: 'packages/ui/src/registry/messageFacts.ts',
    what: '工具开始执行的时刻（运行时长锚点；写方随 B2 退场，当前只剩前端读点）',
  },
  {
    key: 'recoverable',
    owner: 'crates/symbio-platform/src/sdk/chat/chat_node.rs',
    what: '该失败可由用户就地重试',
  },
  {
    key: 'tool_name',
    owner: 'crates/symbio-platform/src/kernel/chat/chat_node.rs',
    what: '工具名（顶层 name 退役后的唯一住处）',
  },
  {
    key: 'prompt',
    owner: 'crates/symbio-plugin-agent/src/rebuild.rs',
    what: '待用户响应的载荷（重建面从 `artifact.added` 载荷复刻到结果节点 meta）',
  },
  {
    key: 'principal_adr',
    owner: 'crates/symbio-plugin-agent/src/tools/subagent.rs',
    what: '子会话所选主体的完整地址，供归属、审批恢复与路由原样使用',
  },
  {
    // 智能体对话里用户消息的图片引用（`ConversationImage[]`：地址 / MIME / 大小，
    // 字节在对话目录的 `attachments/` 下）。取值口唯一在
    // `packages/ui/src/registry/messageFacts.ts`（M-001：组件不得直读 meta）。
    key: 'images',
    owner: 'crates/symbio-plugin-chat/src/plugin.rs',
    what: '用户消息带的图片引用（对话工作区按地址惰性读二进制）',
  },
  {
    key: 'heartbeat',
    owner: 'crates/symbio-plugin-heartbeat/src/scheduler.rs',
    what: '系统心跳任务产生的消息',
  },
  {
    key: 'parent_agent_adr',
    owner: 'crates/symbio-plugin-agent/src/tools/subagent.rs',
    what: '父会话完整地址（子会话归属与恢复锚点）',
  },
  {
    key: '__toolRequest',
    owner: null,
    what: '前端渲染期合成的「请求」子节点标记（不落存储）',
  },
  {
    key: 'workdir',
    owner: null,
    what: '会话 metadata 的工作目录（前端写读；不是 ChatNode.meta）',
  },
]

/**
 * 把注释与字符串**掩成空格**（保留换行与偏移）。
 *
 * 不能用「直接删掉」：行号会漂，报错位置就失去意义；也不能不掩——注释里
 * 提到 `meta.agent_name` 会让守卫对着一段说明文字报红。
 */
function maskCommentsAndStrings(src) {
  const out = src.split('')
  let i = 0
  while (i < src.length) {
    const c = src[i]
    const n = src[i + 1]
    if (c === '/' && n === '/') {
      let j = src.indexOf('\n', i)
      if (j < 0) j = src.length
      for (let k = i; k < j; k++) out[k] = ' '
      i = j
      continue
    }
    if (c === '/' && n === '*') {
      let j = src.indexOf('*/', i + 2)
      j = j < 0 ? src.length : j + 2
      for (let k = i; k < j; k++) if (out[k] !== '\n') out[k] = ' '
      i = j
      continue
    }
    if (c === '"' || c === "'" || c === '`') {
      const quote = c
      let j = i + 1
      while (j < src.length) {
        if (src[j] === '\\') {
          j += 2
          continue
        }
        if (src[j] === quote) {
          j++
          break
        }
        j++
      }
      for (let k = i; k < j; k++) if (out[k] !== '\n') out[k] = ' '
      i = j
      continue
    }
    i++
  }
  return out.join('')
}

/** 掩码后的文本里，`meta.<key>` / `meta?.<key>`（含 `as` 类型断言）的读点 */
function metaReads(src) {
  const masked = maskCommentsAndStrings(src)
  const reads = []
  const re = /\bmeta\b(?:\s+as\s+[^;\n]*?)?\s*(\?\.|\.)\s*([A-Za-z_$][\w$]*)/g
  let m
  while ((m = re.exec(masked))) reads.push({ key: m[2], index: m.index })
  // 动态键：`meta[k]` / `meta?.[k]` 无法静态核对，直接判红——白名单的价值全在「可枚举」。
  // 字符串先被掩成空格，故 `ChatNode['meta']` 这类**类型里的字面**不会误报；
  // 类型断言后的动态下标要额外认一次 `)…[` 的形状。
  for (const dyn of [
    /\bmeta\b\s*(?:\?\.|\.)?\s*\[/g,
    /\bmeta\b\s+as\s+[^;\n]*?\)\s*(?:\?\.|\.)?\s*\[/g,
  ]) {
    while ((m = dyn.exec(masked))) reads.push({ key: null, index: m.index })
  }
  return { masked, reads }
}

// ==================== 提取 ====================


/**
 * 后端：全部 `pub const NAME: &str = "v"`（含 `pub(crate)`）。
 *
 * 动作键的单一 owner 在各动作模块，但不少模块用宏批量生成
 * （`agent_action!` / `toggle_action!`）——字面量键写在宏实参里，展开后才是
 * `pub const ACTION_KEY`。这里连宏实参一起读，把「模块名 → 动作键」也登记进结果，
 * 使前端镜像能逐字比对到真源，而不是被迫在别处抄一份具名常量。
 */
function rustConsts(src) {
  const out = new Map()
  const re = /(?:pub|pub\(crate\))\s+const\s+(\w+)\s*:\s*&str\s*=\s*"([^"]*)"/g
  let m
  while ((m = re.exec(src))) out.set(m[1], m[2])
  const macro = /\b(?:agent_action|toggle_action)!\(\s*(\w+)\s*,\s*"([^"]*)"/g
  while ((m = macro.exec(src))) out.set(m[1], m[2])
  // 手写动作模块（载荷形状与宏模板不同，如 `send`）同样把模块名 → 键登记进来：
  // 模块体内的 `ACTION_KEY` 是第一个常量，取它即可。
  const handWritten = /\bmod\s+(\w+)\s*\{[^{}]*?pub\s+const\s+ACTION_KEY\s*:\s*&str\s*=\s*"([^"]*)"/g
  while ((m = handWritten.exec(src))) out.set(m[1], m[2])
  return out
}

/**
 * 后端：按前缀取一组 `pub const PREFIX…: &str = "v"` 的**取值**（不要名字）。
 *
 * 与 `rustConsts` 的区别是：A 组比的是「同名常量的值」，这里比的是「一组常量的
 * 取值集合」——名字对不上无所谓（前端词表本来就不与后端常量同名，如
 * `DETAIL_PICK_*` ↔ `DETAIL_PICKS`），要的是集合相等。
 */
function rustConstGroup(src, prefix) {
  const re = new RegExp(
    `(?:pub|pub\\(crate\\))\\s+const\\s+(${prefix}\\w*)\\s*:\\s*&str\\s*=\\s*"([^"]*)"`,
    'g',
  )
  const out = []
  let m
  while ((m = re.exec(src))) out.push(m[2])
  return out.length > 0 ? out : null
}

/**
 * 前端：全部 `export const NAME = 'v'`。
 *
 * 右侧**必须**是字面量：`export const VDFS_STATUS_FAILED = NODE_STATUS_FAILED`
 * 这类别名不算镜像——它没有第二份真相，值随被别名者走。别名正是**消除**镜像的
 * 手段，不该被当成镜像来守（也因此 `VDFS_STATUS_*` 里只有字面量的两条进 A 组，
 * 其余六条由 C 组经 `NodeStatus` 覆盖）。
 */
function tsConsts(src) {
  const out = new Map()
  const re = /export\s+const\s+(\w+)\s*=\s*'([^']*)'/g
  let m
  while ((m = re.exec(src))) out.set(m[1], m[2])
  return out
}

/** 从 `from` 起第一个 `{` 到配对 `}` 之间的内容（不含花括号本身） */
function braceBlock(src, from) {
  const start = src.indexOf('{', from)
  if (start < 0) return null
  let depth = 0
  for (let i = start; i < src.length; i++) {
    if (src[i] === '{') depth++
    else if (src[i] === '}') {
      depth--
      if (depth === 0) return src.slice(start + 1, i)
    }
  }
  return null
}

/** 找到 `pub enum <name>` 的位置，没有则 null */
function enumHead(src, name) {
  return src.match(new RegExp(`(?:pub|pub\\(crate\\))\\s+enum\\s+${name}\\b`))
}

/**
 * 闭集枚举的变体名。
 *
 * 只认「行首（去空白）大写字母开头、后跟 `,` / `{` / `(`」的行——属性行
 * （`#[default]` / `#[serde(..)]`）与注释行因此自动跳过。枚举体内不会有别的
 * 以大写字母开头的语句，所以不需要 AST。
 */
function rustEnumVariants(src, name) {
  const m = enumHead(src, name)
  if (!m) return null
  const body = braceBlock(src, m.index)
  if (body === null) return null
  const out = []
  for (const raw of body.split(/\r?\n/)) {
    const t = raw.trim()
    if (!t || t.startsWith('#') || t.startsWith('//')) continue
    const vm = t.match(/^([A-Z][A-Za-z0-9]*)\s*(?:,|\{|\()/)
    if (vm) out.push(vm[1])
  }
  return out
}

/**
 * 枚举声明**正上方**的连续属性里，`rename_all` 的取值；没有则 `null`。
 *
 * 从 `enum` 往前逐行收集 `#[...]`，遇到第一个非属性、非空、非注释行即停——
 * 不能只往上看固定字符数，那会跨到上一个枚举的属性上去。
 */
function renameAllOf(src, name) {
  const m = enumHead(src, name)
  if (!m) return null
  for (const a of declAttrs(src, m.index)) {
    const r = a.match(/rename_all\s*=\s*"([^"]+)"/)
    if (r) return r[1]
  }
  return null
}

/**
 * 变体名 → 线格式词，按 `rename_all` 的取值分派。
 *
 * 只支持本仓库**实际用到**的两种。其余取值**报错**而不是猜一个转换规则——
 * 猜错的表现是「看起来正确而实际全错」，那正是这条守卫要防的。
 *
 * 注意 `snake_case` 与 `lowercase` 对**多词**变体结果不同（`ReadOnly` →
 * `read_only` vs `readonly`）；对全单词的枚举两者恰好一致。因为比对的对象是
 * 前端词表，任何**改变线格式词**的属性改动都会被逐词比对抓出来。
 */
const CASE_CONVERTERS = {
  snake_case: (n) =>
    n
      .replace(/([A-Z]+)([A-Z][a-z])/g, '$1_$2')
      .replace(/([a-z0-9])([A-Z])/g, '$1_$2')
      .toLowerCase(),
  lowercase: (n) => n.toLowerCase(),
}

/**
 * 前端词表数组的**取值**。
 *
 * 元素允许两种形态：
 * - **本文件的字符串常量名**（`CHAT_ROLE_USER`）——适用于「这个词还要在别处按名
 *   引用」的情形（组件里写 `role === CHAT_ROLE_ASSISTANT`，名字才有价值）；
 * - **裸字符串字面量**（`'invoke'`）——适用于只在词表里出现一次的词。给这类词
 *   硬造一个常量名，只会得到一层**无人引用的间接**（守卫要的是"取值只有一处"，
 *   不是"每个词都有名字"）。
 *
 * 两者之外一律报错（如漏了引号的 `invoke`）：那既不是常量也不是字面量，说明写错了。
 */
function tsArrayValues(src, name) {
  const m = src.match(new RegExp(`const\\s+${name}\\s*=\\s*\\[([\\s\\S]*?)\\]\\s*as\\s+const`))
  if (!m) return { values: null, problem: `未找到词表数组 ${name}` }
  const consts = tsConsts(src)
  const values = []
  for (const raw of m[1].split(',')) {
    const id = raw.split('//')[0].trim()
    if (!id) continue
    const lit = id.match(/^'([^']*)'$/)
    if (lit) {
      values.push(lit[1])
      continue
    }
    if (!consts.has(id)) {
      return {
        values: null,
        problem: `${name} 的元素 ${id} 既不是本文件的字符串常量，也不是字符串字面量`,
      }
    }
    values.push(consts.get(id))
  }
  if (values.length === 0) return { values: null, problem: `词表数组 ${name} 是空的` }
  return { values, problem: null }
}

/** 声明（enum / struct）**正上方**的连续属性行 */
function declAttrs(src, idx) {
  const lines = src.slice(0, idx).split(/\r?\n/)
  const attrs = []
  for (let i = lines.length - 1; i >= 0; i--) {
    const t = lines[i].trim()
    if (t === '' || t.startsWith('//')) continue
    if (t.startsWith('#[')) {
      attrs.push(t)
      continue
    }
    break
  }
  return attrs
}

/**
 * 后端结构体的**线格式字段名**。
 *
 * 三个 serde 属性会改变"字段名是否出现在 JSON 里"，必须处理：
 * - `rename = "x"`            → 线格式名是 `x`（如 `msg_type` → `type`）；
 * - `skip` / `skip_serializing` → **不下发**，字段名不存在。
 *   注意 `skip_serializing_if` 是**条件**跳过（有值时照发），不算；
 * - `flatten`                 → 内层 map 的键展开到外层，**字段名本身不存在**
 *   （如 `VdfsNode::attributes`，前端用索引签名表达同一件事）。
 *
 * 结构体级的 `rename_all` 会整体改写字段名，本检查器不处理——**报错**而不是
 * 默默算错（与 C 组把 `rename_all` 声明本身列为检查项同一立场）。
 *
 * `moduleName`（可选）：在 `pub mod <moduleName> { … }` 的**体内**找结构体。
 * 为什么需要：一份契约文件按路由分模块时，各模块里的类型常常同名——
 * `crates/symbio-plugin-home/src/schemas.rs` 的四个模块各有一个 `Response`（reload / 取工作区 /
 * 切工作区 / 取系统目录），四份**不同**的契约。不限定模块就只能取文件里第一个
 * 匹配，于是四条登记会拿同一个类型比四个接口：该红的红不了（错配的对恰好字段名
 * 重合），不该红的反而红（另一模块的字段在这里"不存在"）。
 * 模块解析不出来 ⇒ **报错**而不是退回全文件搜索——静默退回等于把限定条件丢掉。
 */
function rustStructFields(src, name, moduleName) {
  let scope = src
  if (moduleName) {
    const mod = src.match(new RegExp(`(?:pub\\s+)?mod\\s+${moduleName}\\b`))
    if (!mod) return { fields: null, problem: `后端未找到模块 ${moduleName}（结构体 ${name} 无处可寻）` }
    const body = braceBlock(src, mod.index)
    if (body === null) return { fields: null, problem: `${moduleName} 的模块体解析失败` }
    scope = body
  }
  const m = scope.match(new RegExp(`(?:pub|pub\\(crate\\))\\s+struct\\s+${name}\\b`))
  if (!m) {
    return {
      fields: null,
      problem: moduleName
        ? `后端模块 ${moduleName} 里未找到结构体 ${name}`
        : `后端未找到结构体 ${name}`,
    }
  }
  if (declAttrs(scope, m.index).some((a) => /rename_all\s*=/.test(a))) {
    return { fields: null, problem: `${name} 用了结构体级 rename_all，本检查器不处理` }
  }
  const body = braceBlock(scope, m.index)
  if (body === null) return { fields: null, problem: `${name} 的结构体体解析失败` }

  const out = []
  let drop = false
  let rename = null
  for (const raw of body.split(/\r?\n/)) {
    const t = raw.trim()
    if (!t || t.startsWith('//')) continue
    if (t.startsWith('#[')) {
      // `\bskip_serializing\b(?!_)` 才不会把 `skip_serializing_if` 误判成跳过
      if (/\bskip\b|\bskip_serializing\b(?!_)|flatten\b/.test(t)) drop = true
      const r = t.match(/\brename\s*=\s*"([^"]+)"/)
      if (r) rename = r[1]
      continue
    }
    const fm = t.match(/^(?:pub\s+)?(\w+)\s*:/)
    if (!fm) continue
    if (!drop) out.push(rename ?? fm[1])
    drop = false
    rename = null
  }
  return { fields: out, problem: null }
}

/**
 * 前端接口的字段名。
 *
 * 索引签名（`[k: string]: unknown`）与方法签名（`f(): void`）都不匹配字段正则，
 * 自动跳过——前者正是"其余键 flatten 到顶层"的写法，与后端 `#[serde(flatten)]`
 * 对位，本就不该当成一个字段。
 *
 * `nsName`（可选）：在 `export namespace <nsName> { … }` 的**体内**找接口。后端结构体
 * 按路由模块各叫一个 `Response` 时，前端镜像沿用**同一个模块名**（而不是各起一个
 * `ReloadResponse` / `WorkspaceResponse` 之类的别名）——名字两边一致，读代码的人不必
 * 在两张表之间换算。与后端的 `moduleName` 是同一条限定的两侧，解析不出来同样**报错**。
 */
function tsInterfaceFields(src, name, nsName) {
  let scope = src
  if (nsName) {
    const ns = src.match(new RegExp(`(?:export\\s+)?namespace\\s+${nsName}\\b`))
    if (!ns) return { fields: null, problem: `前端未找到命名空间 ${nsName}（接口 ${name} 无处可寻）` }
    const nsBody = braceBlock(src, ns.index)
    if (nsBody === null) return { fields: null, problem: `${nsName} 的命名空间体解析失败` }
    scope = nsBody
  }
  const m = scope.match(new RegExp(`(?:export\\s+)?interface\\s+${name}\\b`))
  if (!m) {
    return {
      fields: null,
      problem: nsName ? `前端命名空间 ${nsName} 里未找到接口 ${name}` : `前端未找到接口 ${name}`,
    }
  }
  const body = braceBlock(scope, m.index)
  if (body === null) return { fields: null, problem: `${name} 的接口体解析失败` }
  const out = []
  for (const raw of body.split(/\r?\n/)) {
    const t = raw.trim()
    if (!t || t.startsWith('//') || t.startsWith('*') || t.startsWith('/*')) continue
    const fm = t.match(/^([A-Za-z_$][\w$]*)\??\s*:/)
    if (fm) out.push(fm[1])
  }
  return { fields: out, problem: null }
}

/**
 * 递归列出目录下的 .ts / .vue 文件。
 *
 * **排除 `__tests__`**：与 mechanism-audit 的既有口径一致——测试持有的是
 * **协议夹具**（把地址钉成字面量正是它的职责），生产代码才不许持有。
 */
/** 后端侧：全部 `*.rs`（E 组扫跨栈导航头用） */
// ==================== 主流程 ====================

let errors = 0
let headerCount = 0
let headerBad = 0

const readIfExists = (relPath) => {
  const abs = path.join(REPO, relPath)
  return fs.existsSync(abs) ? fs.readFileSync(abs, 'utf8') : null
}
const relOf = (abs) => path.relative(REPO, abs).replace(/\\/g, '/')

console.log('=== protocol-mirror-audit：跨栈协议常量 ===')
console.log(dim(`    仓库根：${REPO}`))
console.log()

// ---------- A ----------
console.log('--- A. 常量镜像（自动发现同名 `VDFS_*` / `ADR_ACTION_*`，逐字比对）---')

const rustAll = new Map()
for (const f of RUST_CONST_FILES) {
  const src = readIfExists(f)
  if (src === null) {
    errors++
    console.log(`  ${red(BAD)} 后端常量源不存在：${f}`)
    continue
  }
  for (const [k, v] of rustConsts(src)) rustAll.set(k, { value: v, file: f })
}

const tsAll = new Map()
for (const f of TS_CONST_FILES) {
  const src = readIfExists(f)
  if (src === null) {
    errors++
    console.log(`  ${red(BAD)} 前端常量源不存在：${f}`)
    continue
  }
  for (const [k, v] of tsConsts(src)) tsAll.set(k, { value: v, file: f })
}

let mirrorCount = 0
for (const [name, ts] of tsAll) {
  const alias = ALIASES.find((a) => a.ts === name)
  // 命名空间前缀是**默认**的镜像范围，ALIASES 是显式登记。一个刻意不叫
  // `VDFS_*` / `ADR_ACTION_*` 的协议词（`MESSAGE_POST`）必须靠登记进入守卫：
  // 只按前缀过滤的话，给它改个名字就静默脱离了看守——那正好是改名最危险的时刻。
  if (!alias && !name.startsWith('VDFS_') && !name.startsWith('ADR_ACTION_')) continue
  if (LOCAL_ONLY.some((l) => l.name === name)) continue

  let rustVal = null
  let rustWhere = ''

  if (rustAll.has(name)) {
    rustVal = rustAll.get(name).value
    rustWhere = `${rustAll.get(name).file}::${name}`
  } else if (alias) {
    const src = readIfExists(alias.rust.file)
    const hit = src === null ? null : (rustConsts(src).get(alias.rust.name) ?? null)
    rustWhere = `${alias.rust.file}::${alias.rust.name}`
    if (hit === null) {
      errors++
      console.log(`  ${red(BAD)} [镜像] ${name} —— 别名指向的后端常量未找到`)
      console.log(dim(`      ${rustWhere}`))
      continue
    }
    rustVal = hit
  } else {
    errors++
    console.log(`  ${red(BAD)} [镜像] ${name} —— 前端持有，后端无同名常量，也未登记`)
    console.log(dim('      它确是协议词镜像（只是名字不同）→ 登记到 ALIASES；'))
    console.log(dim('      它是前端自持概念 → 登记到 LOCAL_ONLY 并写明理由。'))
    continue
  }

  mirrorCount++
  if (rustVal === ts.value) {
    const via = alias ? dim(`（后端 ${alias.rust.name}）`) : ''
    console.log(`  ${green(OK)} ${name} = ${JSON.stringify(rustVal)}${via}`)
    continue
  }
  errors++
  console.log(
    `  ${red(BAD)} ${name} —— 取值不一致：后端 ${JSON.stringify(rustVal)} ≠ 前端 '${ts.value}'`,
  )
  console.log(dim(`      ${rustWhere} ↔ ${ts.file}::${name}`))
}

// ---------- B ----------
console.log()
console.log('--- B. 缺席检查（前端不得持有资源裸 id 或拼接内部地址）---')
const frontendFiles = walk(path.join(REPO, 'packages', 'ui', 'src'))
for (const a of ABSENT) {
  const hits = []
  for (const f of frontendFiles) {
    const lines = fs.readFileSync(f, 'utf8').split(/\r?\n/)
    lines.forEach((line, i) => {
      if (a.pattern.test(line)) hits.push(`${relOf(f)}:${i + 1}`)
    })
  }
  if (hits.length === 0) {
    console.log(`  ${green(OK)} ${a.name} —— ${a.what}`)
    continue
  }
  errors += hits.length
  console.log(`  ${red(BAD)} ${a.name} —— 出现 ${hits.length} 处（${a.what}）`)
  for (const h of hits.slice(0, 10)) console.log(`      ${red(h)}`)
  console.log(dim('      资源身份与内部地址解释属于 owner；前端只保存、透传和原样路由完整地址'))
}

// ---------- C ----------
console.log()
console.log('--- C. 闭集词表（后端枚举取值 ↔ 前端词表，集合相等）---')
for (const e of ENUM_SETS) {
  const rustSrc = readIfExists(e.rust.file)
  const tsSrc = readIfExists(e.ts.file)
  const problems = []
  let rustWords = null
  let tsWords = null

  // 后端侧的两种写法：枚举（需按 rename_all 转换）/ 常量组（字面即取值）
  const rustLabel = e.rust.enum ?? `${e.rust.constPrefix}*`

  if (rustSrc === null) {
    problems.push(`后端文件不存在：${e.rust.file}`)
  } else if (e.rust.enum) {
    const variants = rustEnumVariants(rustSrc, e.rust.enum)
    if (variants === null) {
      problems.push(`后端未找到枚举 ${e.rust.enum}`)
    } else {
      const style = renameAllOf(rustSrc, e.rust.enum)
      const convert = style === null ? null : CASE_CONVERTERS[style]
      if (style === null) {
        problems.push(`${e.rust.enum} 缺 #[serde(rename_all = "…")] 声明`)
      } else if (!convert) {
        problems.push(
          `${e.rust.enum} 的 rename_all = "${style}" 本检查器不支持` +
            `（只支持 ${Object.keys(CASE_CONVERTERS).join(' / ')}）`,
        )
      } else {
        rustWords = variants.map(convert)
      }
    }
  } else if (e.rust.constPrefix) {
    const values = rustConstGroup(rustSrc, e.rust.constPrefix)
    if (values === null) problems.push(`后端未找到常量组 ${e.rust.constPrefix}*`)
    else rustWords = values
  } else {
    problems.push('登记项既没写 enum 也没写 constPrefix —— 无法判断后端取值')
  }

  if (tsSrc === null) {
    problems.push(`前端文件不存在：${e.ts.file}`)
  } else {
    const got = tsArrayValues(tsSrc, e.ts.array)
    if (got.problem) problems.push(got.problem)
    else tsWords = got.values
  }

  if (rustWords !== null && tsWords !== null) {
    const rset = new Set(rustWords)
    const tset = new Set(tsWords)
    const missingInTs = rustWords.filter((w) => !tset.has(w))
    const extraInTs = tsWords.filter((w) => !rset.has(w))
    if (missingInTs.length) problems.push(`前端词表缺少：${missingInTs.join(', ')}`)
    if (extraInTs.length) problems.push(`前端词表多出：${extraInTs.join(', ')}`)
  }

  if (problems.length === 0) {
    console.log(
      `  ${green(OK)} ${rustLabel} ↔ ${e.ts.array} —— ${e.what}（${rustWords.length} 个取值）`,
    )
    continue
  }

  errors += problems.length
  console.log(`  ${red(BAD)} ${rustLabel} ↔ ${e.ts.array} —— ${e.what}`)
  for (const msg of problems) console.log(`      ${red(msg)}`)
  console.log(dim(`      ${e.rust.file} ↔ ${e.ts.file}`))
}

// ---------- D ----------
console.log()
console.log('--- D. 结构体字段（前端字段必须能在后端找到）---')

/** 带模块限定的显示名：`home_reload::Response` 而不是 `Response`（同文件里有四个同名类型） */
const rustLabel = (s) => (s.rust.module ? `${s.rust.module}::${s.rust.struct}` : s.rust.struct)
const tsLabel = (s) => (s.ts.namespace ? `${s.ts.namespace}.${s.ts.interface}` : s.ts.interface)
for (const s of STRUCT_SETS) {
  const rustSrc = readIfExists(s.rust.file)
  const tsSrc = readIfExists(s.ts.file)
  const problems = []
  let rustFields = null
  let tsFields = null

  if (rustSrc === null) {
    problems.push(`后端文件不存在：${s.rust.file}`)
  } else {
    const got = rustStructFields(rustSrc, s.rust.struct, s.rust.module)
    if (got.problem) problems.push(got.problem)
    else rustFields = got.fields
  }

  if (tsSrc === null) {
    problems.push(`前端文件不存在：${s.ts.file}`)
  } else {
    const got = tsInterfaceFields(tsSrc, s.ts.interface, s.ts.namespace)
    if (got.problem) problems.push(got.problem)
    else tsFields = got.fields
  }

  if (rustFields !== null && tsFields !== null) {
    const rset = new Set(rustFields)
    const local = s.tsLocal ?? {}
    const extra = tsFields.filter((f) => !rset.has(f) && !local[f])
    if (extra.length) problems.push(`前端持有后端不存在的字段：${extra.join(', ')}`)
  }

  if (problems.length === 0) {
    const localCount = Object.keys(s.tsLocal ?? {}).length
    const via = localCount ? dim(`（另含 ${localCount} 个前端自持）`) : ''
    console.log(
      `  ${green(OK)} ${rustLabel(s)} ↔ ${tsLabel(s)} —— ${s.what}` +
        `（后端 ${rustFields.length} / 前端 ${tsFields.length} 字段）${via}`,
    )
    continue
  }

  errors += problems.length
  console.log(`  ${red(BAD)} ${rustLabel(s)} ↔ ${tsLabel(s)} —— ${s.what}`)
  for (const msg of problems) console.log(`      ${red(msg)}`)
  console.log(dim(`      ${s.rust.file} ↔ ${s.ts.file}`))
  console.log(dim('      三条出路：后端换了名字 → 改前端；前端自持 → 登记本对的 tsLocal；'))
  console.log(dim('      前端压根没用它 → 删掉该字段（类型里的死字段无人看守）。'))
}

// ==================== E. 跨栈导航头 ====================

/**
 * 跨栈导航头两个方向都判：
 * - 后端 `// Corresponding Frontend: <相对仓库根的路径>`；
 * - 前端 `// Corresponding Backend: <相对仓库根的路径>`。
 *
 * 这类头是跨栈导航的入口（从一侧的协议文件跳到它在另一侧的镜像），而它腐烂的方式很安静：
 * 对面文件改名 / 删除后，头照旧指向旧路径，**没人会被告知**——实测 8 条里 **7 条**
 * doc-link-allow D-010: 下一行的目录正是 E 组判出的那批悬空，史实叙述不是入链
 * 悬空，其中 6 条指向 `packages/ui/src/protocols/`，而那个目录**从未在版本史里出现过**
 * （`git log --diff-filter=A -- 'packages/ui/src/protocols/*'` 为空）。
 *
 * 为什么反方向同样要判：只守后端→前端，前端那份指针就是**免检的**。它坏了没有任何
 * 信号，而读前端代码的人恰恰是靠它找后端的。
 *
 * 约定因此收紧为：**写了就必须指向真实文件；对面没有镜像就别写**。写一条假指针
 * 比不写更糟——不写只是缺个跳转，写假的会让人以为那边有人在看。
 */
const HEADER_RE = /^\s*(?:\/\/!|\/\/)\s*Corresponding Frontend:\s*(\S+)\s*$/
const BACK_HEADER_RE = /^\s*(?:\/\/!|\/\/)\s*Corresponding Backend:\s*(\S+)\s*$/

/** 在一堆文件里收集 `headerRe` 命中的导航头 */
function collectHeaders(files, headerRe) {
  const out = []
  for (const file of files) {
    const rel = path.relative(REPO, file).split(path.sep).join('/')
    const lines = fs.readFileSync(file, 'utf8').split('\n')
    lines.forEach((line, i) => {
      const m = line.match(headerRe)
      if (m) out.push({ rel, target: m[1], line: i + 1 })
    })
  }
  return out
}

// ---------- E 组 ----------
console.log()
console.log('E. 跨栈导航头（Corresponding Frontend / Backend）')
{
  const headers = [
    ...collectHeaders(walkRs(path.join(REPO, 'crates')), HEADER_RE).map((h) => ({ ...h, side: '后端' })),
    ...collectHeaders(walk(path.join(REPO, 'packages', 'ui', 'src')), BACK_HEADER_RE).map((h) => ({ ...h, side: '前端' })),
  ]

  let bad = 0
  for (const h of headers) {
    if (fs.existsSync(path.join(REPO, h.target))) {
      console.log(`  ${green(OK)} ${h.side} ${h.rel}:${h.line} → ${h.target}`)
    } else {
      bad += 1
      errors += 1
      console.log(`  ${red(BAD)} ${h.side} ${h.rel}:${h.line} → ${h.target}（目标不存在）`)
      console.log(dim('      对面改名/删除后这条头就悬空了；没有对应镜像就把这行删掉（假指针比没有更糟）。'))
    }
  }
  if (headers.length === 0) console.log(dim('  （没有任何文件声明跨栈对应）'))
  headerCount = headers.length
  headerBad = bad
}

// ==================== G. ChatNode 顶层字段消费守卫 ====================

/**
 * ChatNode 的每一个**顶层字段**都必须有「不通过 `meta` 间接读」的直接消费者。
 *
 * 决策依据：[ §决策 2]（把「前端机制化 vs 业务化」的分界变成可判红的判据）。
 * 一次「顺手往顶层加个 `tool_call_id`」的 PR 就能把纪律抹掉——没有这条守卫，纪律只是口号。
 *
 * 判据（只钉「被 meta 代理」这一种违规，不误伤别处）：
 * - 对字段 `F`，扫 `packages/ui/src`（`.ts`/`.vue`，排除 `__tests__`）与 `apps/cli/src`（`.rs`）里
 *   的 `\.F\b` 命中点（含 `?.F` 可选链）；
 * - 命中点若其紧邻前文是 `meta`（`node.meta.F` / `node.meta?.F`）→ 记**间接**，否则记**直接**；
 * - **`直接命中 === 0` 且 `间接命中 >= 1`** ⇒ 该字段只被 `meta` 代理消费 ⇒ 违规（该字段
 *   本就该住在 `meta` 里，不该占协议顶层）。
 *
 * 为什么「零命中」不算违规：G 组管的是「住在顶层却被当 meta 用」这种错位，不是「死字段」——
 * 后者是另一回事（D 组 / dead-code 的辖区）。零命中既不直接也不间接 ⇒ 不判。这条也让
 * 测试基线仓库（ChatNode 只声明 id/parent_id 而无任何消费）保持绿灯。
 *
 * 与 D 组的分工：D 组比「前端字段 ⊆ 后端字段」（改名会静默读 undefined）；G 组比
 * 「顶层字段有没有被当顶层用」。二者正交。
 */
{
  console.log()
  console.log('--- G. ChatNode 顶层字段消费守卫（顶层字段不得只被 meta 代理消费）---')
  const tsSrc = readIfExists(CHAT_NODE_TS)
  if (tsSrc === null) {
    // G 组的对象文件缺失本身是问题（与 D 组口径一致：不是静默跳过）
    errors++
    console.log(`  ${red(BAD)} ChatNode 前端契约源不存在：${CHAT_NODE_TS}`)
  } else {
    const got = tsInterfaceFields(tsSrc, 'ChatNode')
    if (got.problem) {
      errors++
      console.log(`  ${red(BAD)} ${got.problem}`)
    } else {
      // 消费语料：前端生产码 + CLI。逐文件剥注释后拼成一行行文本，按字段扫命中点。
      const corpus = []
      for (const f of frontendFiles) {
        const src = fs.readFileSync(f, 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
        for (const line of src.split(/\r?\n/)) {
          const code = line.replace(/\/\/.*$/, '')
          if (code.trim()) corpus.push({ f, code })
        }
      }
      // CLI 语料：**真仓里这一面必须非空**才算判过。 把 CLI 拆成独立 crate
      // （`apps/cli/`）之后这里曾指向旧目录，`walkRs` 扫到 0 文件而判据照绿
      // ——「全绿」对第二前端不携带信息量（DE-017「读空即全绿」）。
      // `--repo` 指向的是夹具树：它只搭判据要用到的那几棵，可以没有 CLI；
      // 真仓（门禁的调用形态，不传 `--repo`）少一棵就是「扫描面坏了」。
      const cliFiles = walkRs(path.join(REPO, 'apps', 'cli', 'src'))
      if (cliFiles.length === 0 && !argValue('repo')) {
        errors++
        console.log(`  ${red(BAD)} G 组 CLI 语料为空：apps/cli/src 下一份 .rs 都没扫到`)
      }
      for (const f of cliFiles) {
        const src = fs.readFileSync(f, 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
        for (const line of src.split(/\r?\n/)) {
          const code = line.replace(/\/\/.*$/, '')
          if (code.trim()) corpus.push({ f, code })
        }
      }

      const flagged = []
      const stats = []
      for (const field of got.fields) {
        if (field === 'meta') continue // meta 自身是间接读的宿主，不参与本判据
        let direct = 0
        let viaMeta = 0
        const re = new RegExp('\\.\\??\\.' + field + '\\b|\\.' + field + '\\b', 'g')
        for (const { f, code } of corpus) {
          let m
          re.lastIndex = 0
          while ((m = re.exec(code))) {
            const before = code.slice(0, m.index)
            // `before` 不含本次匹配的起始点：`node.meta.fake_field` → before 以 `meta` 结尾，
            // `node.meta?.x` → 以 `meta?` 结尾。故判据认 `meta` / `meta?` 收尾（不带点）。
            if (/\bmeta\??$/.test(before)) viaMeta++
            else direct++
          }
        }
        stats.push({ field, direct, viaMeta })
        if (direct === 0 && viaMeta >= 1) flagged.push({ field, viaMeta })
      }

      if (flagged.length === 0) {
        console.log(
          `  ${green(OK)} ChatNode 顶层 ${got.fields.length - 1} 个字段（除 meta）都有直接消费者` +
            `（扫 ${corpus.length} 行生产代码）`,
        )
      } else {
        errors += flagged.length
        for (const { field, viaMeta } of flagged) {
          console.log(`  ${red(BAD)} 顶层字段只被 meta 代理消费：${field}（间接 ${viaMeta} 处、直接 0 处）`)
          console.log(dim('      它实际住在 meta 里——要么把值沉入 meta，要么把它移出协议顶层。'))
        }
      }
    }
  }
}

// ==================== H. meta 键白名单 ====================

let metaKeyCount = 0
{
  console.log()
  console.log('--- H. meta 键白名单（前端读点 ⊆ 白名单；后端键仍能在 owner 文件里找到）---')

  // 只扫「提到了 ChatNode」的生产文件：`meta` 同名重灾区，按类型用法过滤比按变量名可靠。
  const scope = frontendFiles.filter((f) => /\bChatNode\b/.test(fs.readFileSync(f, 'utf8')))
  const byKey = new Map()
  let dynamicCount = 0

  for (const f of scope) {
    const src = fs.readFileSync(f, 'utf8')
    const { masked, reads } = metaReads(src)
    for (const r of reads) {
      const line = masked.slice(0, r.index).split('\n').length
      if (r.key === null) {
        dynamicCount++
        errors++
        console.log(`  ${red(BAD)} ${relOf(f)}:${line} —— 动态 meta 键访问无法静态核对`)
        console.log(dim('      改成 `meta.<key>` 直接读，让键名进入白名单；动态键会让守卫读空。'))
        continue
      }
      if (!byKey.has(r.key)) byKey.set(r.key, [])
      byKey.get(r.key).push(`${relOf(f)}:${line}`)
    }
  }

  if (scope.length === 0) {
    errors++
    console.log(`  ${red(BAD)} 没有任何前端文件提到 ChatNode —— 扫描范围失效`)
  } else if (byKey.size === 0 && dynamicCount === 0) {
    // 「读空即全绿」是本仓反复点名过的失效形态：一个读点都没有，说明扫法坏了。
    errors++
    console.log(`  ${red(BAD)} 在 ${scope.length} 个 ChatNode 文件里扫到 0 个 meta 读点 —— 扫描失效`)
  }
  metaKeyCount = byKey.size

  for (const [key, wheres] of [...byKey].sort((a, b) => a[0].localeCompare(b[0]))) {
    const entry = META_KEYS.find((e) => e.key === key)
    if (!entry) {
      errors += wheres.length
      console.log(`  ${red(BAD)} 未登记的 meta 键：${key}（${wheres.length} 处）`)
      for (const w of wheres) console.log(`      ${red(w)}`)
      console.log(dim('      它不是协议键 → 从 meta 里删掉；是 → 登记到 META_KEYS 并写明后端 owner。'))
      continue
    }

    if (entry.owner === null) {
      console.log(
        `  ${green(OK)} meta.${key} —— 前端自持（${wheres.length} 处）${dim(`：${entry.what}`)}`,
      )
      continue
    }

    const ownerSrc = readIfExists(entry.owner)
    if (ownerSrc === null) {
      errors++
      console.log(`  ${red(BAD)} meta.${key} 的 owner 文件不存在：${entry.owner}`)
      continue
    }
    if (!new RegExp(`\\b${key.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\\b`).test(ownerSrc)) {
      errors++
      console.log(`  ${red(BAD)} meta.${key} —— owner 文件里已找不到这个字面：${entry.owner}`)
      console.log(dim(`      前端 ${wheres.length} 处读点会静默读到 undefined；后端改名了，或该键已删除。`))
      continue
    }
    console.log(
      `  ${green(OK)} meta.${key} —— ${wheres.length} 处读点，owner ${entry.owner}${dim(`：${entry.what}`)}`,
    )
  }
}

// ---------- 收尾 ----------
console.log()
console.log(`Errors: ${errors}`)

if (errors > 0) {
  console.log()
  console.log(
    yellow(
      '  A 组：前端持有的 VDFS_* 常量必须与后端同名常量逐字相等（改后端就要改前端镜像）。\n' +
        '  B 组：会话地址段不该出现在前端——它们是运行期发现的数据，不是常量。\n' +
        '  C 组：后端闭集（枚举或常量组）的取值集合必须与前端词表相等。\n' +
        '  D 组：前端接口的字段必须能在后端结构体里找到（改名会让前端静默读到 undefined）。\n' +
        '  E 组：Corresponding Frontend 头必须指向真实存在的文件（悬空就删掉那行）。\n' +
        '  G 组：ChatNode 顶层字段若有消费者，必须有不经由 meta 的直接读法（只被 meta 代理 ⇒ 沉入 meta 或移出顶层）。\n' +
        '  H 组：前端读的每个 ChatNode.meta 键都必须登记；后端拥有的键必须仍能在 owner 文件里找到。',
    ),
  )
  process.exit(1)
}

console.log(
  green(
    `  A 组 ${mirrorCount} 条常量镜像 + B 组 ${ABSENT.length} 项缺席检查 + ` +
      `C 组 ${ENUM_SETS.length} 张闭集词表 + D 组 ${STRUCT_SETS.length} 对结构体字段 + ` +
      `E 组 ${headerCount} 条跨栈导航头 + G 组 ChatNode 顶层字段消费守卫 + ` +
      `H 组 ${metaKeyCount} 个 meta 键读点（白名单 ${META_KEYS.length} 条），全部一致` +
      `（扫描 ${frontendFiles.length} 个前端文件）`,
  ),
)
process.exit(0)
