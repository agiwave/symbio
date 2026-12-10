#!/usr/bin/env node
/**
 * plugin-surface-audit — **扩展层插件的源码只认宿主面**（HS-001 / HS-002，）
 *
 * ## 它治的病
 *
 * `symbio_kernel` / 宿主机制层 / `symbio_plugin_api` 三个 crate 拆完之后，每个插件
 * 仍在 manifest 里列三到四行内部依赖、源码里混写三种前缀。「插件依赖几个架构模块」
 * 于是由**某段代码当初顺手写了哪个前缀**决定，而不是由边界决定——cargo 依赖图表达不了
 * 任何意图，评审也看不出某次改动是不是在扩大插件的可见面。
 *
 * 裁决见 DE-023 ：扩展层插件的唯一宿主依赖是 `symbio-plugin-api`，门面里是一份
 * **白名单**（每条都能报出消费方）。**manifest 依赖边只由 `plugin-entry-audit` 的
 * E-009 裁定**（白名单 = `plugin-api` / `kernel` / `providers` + 第三方）；本脚本只剩
 * 源码那一半，避免同一条依赖行有两个 owner。
 *
 * | 编号 | 判什么 | 红了怎么办 |
 * |---|---|---|
 * | HS-001 | 非控制面插件的源码（注释外）出现 `symbio_platform::` | 从门面取那个符号；门面里没有 ⇒ 说明它还不该给插件看，先论证再加白名单 |
 * | HS-002 | 门面白名单条数超过基线（只许降） | 加一条要配一条决策理由，并同步上调基线 |
 * | HS-003 | 门面白名单里有符号在**扩展层插件代码里零引用** | 删掉它——白名单的每一条都要报得出消费方（与 C-003 同一把尺子）；报不出的就是空转条目 |
 * | HS-004 | 插件胶水层 `symbio-providers` 把**嵌入运行时**设成默认开启（`default = ["embedding"]` 或依赖不是 `optional`） | 那一条 `default = []` 是有意的：`ort` / `tokenizers` 带来 55 个传递依赖（168 → 113），而插件侧只有 `local` 一个消费者。要开就在宿主与需要它的插件那里显式开（） |
 * | HS-005 | 门面 manifest **或任一活跃 crate 的源码 / manifest** 里出现旧 core 名（两种拼写） | 旧 core 已整棵并入平台（）；门面对宿主侧只依赖 `symbio-platform` 一条（ 五层规划），活跃区不再把已删名写成引用。要一条控制面符号，先论证它属于扩展面还是该换成宿主调用口（） |
 * | HS-006 | 语法导出条数 > 基线，或模块级转发条数 > 基线 | 两格都「只许不涨」：语法导出不计债但计件；模块转发一行换 N 条，要显式（） |
 *
 * `symbio_platform::kernel::` 前缀对扩展层插件同样不放行（）：DE-002 说扩展层插件的**唯一**
 * 宿主依赖是 `symbio-plugin-api`，而语法导出本来就把扩展层要用的共享类型转出去了。放行
 * 源码前缀等于绕开门面的计件与消费方核对——插件随手写一条 `symbio_platform::kernel::…` 即可，
 * 既不进门面棘轮、也不需要论证。控制面（`loop` / `agent`）仍豁免这一档。
 *
 * ## 为什么按插件身份分档，而不是一刀切
 *
 * `loop` / `agent` 是**控制面**（DE-026 的影响类）：它们按轮的顺序运行、认识幕与
 * 容器概念。**源码前缀**这一档对它们豁免（ 候选 b 已否：压进门面只会逼出假豁免）；
 * 但 **manifest 依赖边不豁免**——控制面插件同样是插件，`symbio-sdk` / `symbio-deploy`
 * 一样由 E-009 判红。
 *
 * ## 失效形态
 *
 * ① **剥注释写漏** ⇒ 文档里那句「见 `symbio_platform::sdk::vdfs::address`」被判红，天天误报的
 * 守卫最后只会被豁免喂死（复用 `extension-vocab-audit` 的 `stripRustCode`，只认代码）；
 * ② **控制面名单写成通配**（`symbio-plugin-*`）⇒ 判据变成空转，谁都能进来；
 * ③ **白名单基线写成大数** ⇒ 只进不出，机制退化成装饰。三者各由回归测试钉住。
 *
 * 用法：node scripts/audits/plugin-surface-audit.mjs [--root=<目录>]
 * 退出码：0 = 通过；1 = 有违规；2 = 扫描范围读不出。
 */

// 判据码命名空间（登记表 docs/004-ref/GATE_CODES.md 由这些行生成，判据见 gate-codes-audit.mjs）
// @ns HS 扩展层插件宿主面
// @codes HS-001 HS-002 HS-003 HS-004 HS-005 HS-006
// @gate guard

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { red, green, yellow } from '../color.mjs'
import { stripRustCode } from './extension-vocab-audit.mjs'
import { walkFiles } from '../fs-walk.mjs'

/**
 * 控制面：按 DE-026 的影响类运行，认识宿主的容器概念。**逐个名字写死**，不写通配——
 * 一份通配的白名单就是零张门。
 *
 * 注意：这里的豁免只作用于**源码前缀**（HS-001）。插件的 **manifest 依赖边**归
 * `plugin-entry-audit` 的 E-009 统一裁定，控制面插件不豁免。
 */
export const CONTROL_PLANE = ['symbio-plugin-api', 'symbio-plugin-agent']

/**
 * 源码里不得出现的平台前缀：`symbio_platform::`。
 *
 * 平台是一个 crate（`symbio-platform`），语法 / 机制 / ABI 形状 / 部署常量是它的四个
 * 子模块（`kernel` / `sdk` / `contract` / `deploy`）。扩展层插件的唯一宿主依赖是
 * `symbio-plugin-api`，四模块已经把扩展层要用的东西逐条转了出去。直接写
 * `symbio_platform::…` 会绕开门面的计件与消费方核对——那正是本判据要守的通道
 * （ /  / ）。控制面（`loop` / `agent`）按身份豁免。
 *
 * manifest 依赖边不在这里判——它只有 E-009 一个 owner。
 */
export const FORBIDDEN_PREFIXES = ['symbio_platform::']

/**
 * 四模块在门面源码里的路径前缀。四模块按**子模块**分（不是按 crate），这里把它们折回四个
 * 分支名——下面各读法因此不必区分「来源是 crate 还是子模块」，分支名也仍是判据码里的叫法。
 */
export const ARM_PREFIXES = {
  'symbio_platform::kernel': 'symbio_kernel',
  'symbio_platform::contract': 'symbio_contract',
  'symbio_platform::sdk': 'symbio_sdk',
  'symbio_platform::deploy': 'symbio_deploy',
}

/**
 * 读门面源码，并把平台四模块的路径前缀折成分支名（`symbio_platform::sdk::x` → 合并前的分支内路径写法）。
 * 门面文件不存在 ⇒ `null`（判据的输入不在，不许亮绿灯）。
 */
export function readFacade(root) {
  const p = path.join(root, FACADE)
  if (!fs.existsSync(p)) return null
  let src = fs.readFileSync(p, 'utf8')
  for (const [prefix, arm] of Object.entries(ARM_PREFIXES)) {
    src = src.replaceAll(`${prefix}::`, `${arm}::`)
  }
  return src
}

/**
 * 机制条目条数基线：**只降不升**（HS-002）。实测低于它时打提示要求同步下调。
 *
 * 只数机制条目。门面按来源分四模块（ /  / ）：语法导出来自平台的 `kernel` 子模块
 * （直接依赖 6 个，插件取共享类型不增加任何机制面）、契约层来自 `symbio-contract`
 * （纯形状 ABI，零状态零 IO，同样不计债）、SDK 面来自 `sdk` 子模块（机制实现，但不认
 * 容器概念，同样不计债）、机制条目曾来自旧 core（每条都要控制面支撑）。
 * 把前两模块计进基线，会让「欠账还剩多少」被两个与债无关的数字稀释——248 听起来离 0
 * 很远，133 才是真实的待还量。
 *
 * 115 → 72（ 第一批：`text` / `clock` / `logger` / `event_bus` / `creator` /
 * `vdfs` / `keys` 七个域搬进 `symbio-sdk`）→ 25（第二批：`chat` / `capability` /
 * `adapters` / `llm` / `plugin` 五个域；另把 `chat` 的三个子命名空间与内核语法
 * `ring` 各归其分支）→ 19（第三批：`agent` 与 `embedding` 两个域）→ 6（第四批：`turn` /
 * `projection` / `invariants` 三个域，）。这些条**不是还清了存量**，是搬了家：
 * 它们一条不少地留在门面上，只是改从 `symbio_sdk` / `symbio_kernel` 取（HS-003 照旧
 * 逐条核消费方）。
 *
 * 剩的 6 条曾在 `authz`（4）与 `actors`（2），理由是「它们认识此刻这个主体能做什么」。
 * ** 复核后改判 0**：`principal_of` / `production_matrix` 只查一张部署表，`CAP_*` 是
 * 那张表的闭集，`actor_can_assign_work` / `commitment_events` 只读 `ActorSpec` 与事件流——
 * 没有一条认识轮次、幕或判决。它们随 `governance` / `authz` / `view` / `actors` 的
 * spec+commitment 一起进 `symbio-sdk`，门面从此不依赖旧 core（HS-005）。
 */
export const WHITELIST_BASELINE = 0

/**
 * SDK 面（机制面）的基线：**这一分支同样进棘轮**（ 第 3 条）。
 *
 * 此前这一分支「不计债」——只由 HS-003 要求「每条有扩展层消费方」。代价是它成了
 * 门面增长的**零代价通道**：`` 加两条（校准视图 / 字符截断）、`` 改判前
 * 还要再加一条（保真度内核），没有任何门禁会红。机制面是「能力能调用宿主什么」的
 * 完整清单，与 `core` 分支是同一件事的两种住址，因此必须同一把尺子。
 *
 * 准入（ §5.1 的两条判据）：与容器概念无关 ∧ ≥2 条能力要用。一条能力撑不起
 * 一次架构改动——要加一条就把理由写成决策，并同步上调本基线。
 *
 * 105：实测 105，低于此前基线 107（两格漏跟降）；按「账本只许降、基线跟着实测降」
 * 收平。这是下调，不是放宽。
 *
 * 106（）：升格闸搬进 conation 后，`PRINCIPAL_AUTONOMOUS` 成为扩展层第二处消费的
 * 授权常量（债源与执行体同一把尺）。它满足 §5.1 两条：不提能力名（是一条主体身份），
 * 且 ≥2 条能力要用（conation 的债与执行体）。上调一格，记在  的「判据」节。
 */
// 106 → 120（）：门面收掉九份纯转发壳文件之后，原先藏在壳里的出口在根上如实
// 计件——7 个已搬走的模块名（`behaviors` / `context` / `effects` / `fact_source` /
// `retrieval` / `rows` / `settle`）、改名转出的 `text`、5 个提交宏与
// `publish_deployment_root`。**没有一个名字是新增的**：它们此前分别经壳里的
// `pub use …::*;` 与壳内宏转发给出，旧读数只是看不见（`readFacadeArms` 只读 lib.rs）。
// 同一批里扩展面对 `drive_entry` 的出口从 9 个符号 + 整模块收窄到 1 个符号。
// 这是「把读数改成真的」，不是放宽：物理门面行数同期从 2703 降到 2635（FA-002）。
// 122 → 124（）：跨插件报表的登记面与读口整块搬进 sdk 之后，门面在根上转出
// 模块名 `reports` 与提交宏 `submit_reports`。两者此前分别经门面 `reports.rs` 与
// `#[macro_export]` 给出，**同两个名字换住所**。视图缺席原因 `ViewUnavailable` 只有
// 控制面 `agent` 用，按 HS-003 不上门面（`agent` 走 E-009）。
// 124 → 126（）：`chat` 组合模块分拣——`chat_node` / `principal` 两个模块级条目
// 回到语法导出（它们本来就是内核共享语法），SDK 面腾出的两格换成 sdk 自己的实现出口：
// `AssistReply` / `AssistRequest` / `SEG_MESSAGES` / `message_of_node`。净 +2 是把原先
// 藏在「一行放出整个命名空间」里的实现摊到账上（HS-006 的另一格，），四条的实现
// 与消费方都没变——不是新增机制面。
// 126 → 127（）：能力自持配置之后，插件侧需要一条通用的「本轮快照贡献」声明口。
// 它满足 §5.1 两条准入：不提任何能力名，且每一条带开关的能力都要用（≥2 条）。
// 宿主侧读口只有控制面 agent 消费，按 HS-003 不上门面（与 `ViewUnavailable` 同例）。
// 127 → 128（）：子作用域改名工具要向会话装配交出「(前缀名, 本名)」这一对，
// 声明面沿用能力表的开放族构造口，门面上只多转出族常量 `SCOPE_TWIN` 一个名字；
// 读口 `capability_scope_twins` 只有控制面用，按 HS-003 不上门面。两条准入同样成立：
// 常量不含任何能力名，声明方（agent 子作用域）与读方（agent 装配）是两个消费方，
// 且前缀形状归声明方——控制面不再按名字猜副本。
// 119 → 143（``）：`llm` 与 `dialog` 两块词汇从内核迁进 `symbio-sdk`（内核里零读者，
// 凭据只有一条已不存在的 trait）。门面上**同一个名字换了个住所**——24 条出口从语法导出
// 搬到 SDK 面，一条不是新增：`RoundOutput` / `RoundToolCallInfo` / `PromptMessage` /
// `PromptToolCall` / `ModelFinishReason` / `ModelUsage` / `ModelSpend` 与 `dialog` 的
// 判决 / 措辞契约，消费方一条没变（HS-003 照旧逐条核）。语法导出同批 −24，见
// `GRAMMAR_BASELINE` 的注。这是「把读数改成真的」，不是放宽。
// 143 → 138（``）：一次往返的**产物**五个名字（`RoundOutput` / `RoundToolCallInfo` /
// `ModelFinishReason` / `ModelUsage` / `ModelSpend`）退回 model 插件——`port.model` 之后
// 会话侧读的是事实键（`usage` / `spend` / `reason`），全仓没有第二个读者，它们不再是
// 跨插件词汇。留下的请求侧（`PromptMessage` / `PromptToolCall`）与 `dialog` 的三个消费方
// 没变，所以这是一个**净减**，不是搬分支。
// 138 → 131（``）：按「谁在用」压缩——`fact_source` 登记面五条的唯一插件消费方
// 是控制面 agent（owner），按  /  分档走 agent 的 sdk 豁免（冻结账，）直取本体，
// 不占扩展层门面计件；测试面消费不再续命（通道归 `plugin-api::testkit` feature）。
// 133 → 132（2026-11-12 同步）：`` 把协议命名的规则收进模型插件时，sdk 的副本与
// 门面的转出行同批删除，实测分支已降到 132 而基线没跟（守卫的 △ 提示）；基线跟着降，
// 账本只许降（`` 同一把尺子）。
// 132 → 113（``）：契约层成立，dialog 17 条 + llm 请求词汇 2 条改从
// `symbio-contract` 转出（五层规划的第一批，逐域套规则 B 的结果见该条映射表），
// SDK 面余下的是服务面（规则 C），基线随实测下调，余量不留。
// 113 → 110（`` 批 2）：chat 域的一次性问答载荷三条（`AssistRequest` /
// `AssistReply` / `SEG_MESSAGES`）改从契约层转出——纯 serde 形状 + 字面量，三个
// 互不相认的插件共享，零 sdk 内部读者。同批复核把普查表里带状态 / 机制键的域
// （authz / actors / agent / embedding / turn / vdfs 地址 / projection vocab）按
// 重开条件判回服务层，`message_of_node` 因依赖 keys 域的 `PRINCIPAL_*` 随 keys
// 留服务层。迁移记 `Migration:`，插件协议零改动。
// 110 → 107（``）：text 域三条（`truncate_chars` / `text_truncate_bytes` /
// `text_floor_char_boundary`）改从契约层转出——纯 std 算法、memory / skill / local /
// mcp / web 多 owner 共享，verify 以 `#[path]` standalone 包含同一份源码。
// `tokenizer` 是有预算语义的宿主机制（``），按规则 C 留守。
// 107 → 108（``）：`TOOL_NODE_ID`（工具卡在转写里的节点地址键）入 SDK 面——
// §5.1 两条准入逐条过（不提能力名 ∧ tool 写 / agent 读两个插件用），裁决见
// `003-design/023` 的 。
// 108 → 109（``）：`AGENT_DIR`（会话级插件数据目录键）入 SDK 面——不提能力名，
// 会话插件写 / memory 插件读两个消费方，裁决见 `003-design/018` 的 。
// 109 → 112（``）：三条作用域存储键 `AGENT_VDFS` / `WORKSPACE_VDFS` /
// `AGENT_VDFS` 入 SDK 面——值是进程内 `DynVdfsProvider`，不提能力名；宿主三处
// 注入写，memory / tool / local / skill 四个插件读（远超两条准入）。裁决见
// `003-design/057` 的 。
// 112 → 106（``）：event_bus 线上契约六条（信封 / 解包 / 频道常量）按规则 B
// 迁入契约层，门面 SDK 面 −6、契约层 +6，两模块合计不变。留 SDK 的三条是投递机制面
// （有状态 / creator 装配，规则 C）。裁决见 `003-design/054` 的 。
// 106 → 112（``）：沙箱横切句柄六条（接口 / 意图事实 / ctx 键 / 建槽 / 发布 / 读取）
// 入 SDK 面——§5.1 两条准入逐条过：不提能力名（SandboxFace / SandboxFact / SANDBOX /
// sandbox_* 全是中性机制词汇），≥2 条能力要用（发布方 sandbox 插件 + 拦截消费方 tool +
// 查询消费方 shell 工具，远超两条）。裁决见 `003-design/058` 的 。
// 112 → 113（`` 裁决 B 前端闭环）：`SANDBOX_ID`（会话选中的沙箱档案 id，值类型
// String）入 SDK 面——§5.1 两条准入逐条过：不提能力名（中性机制词汇），消费方跨
// agent（写入 metadata / DriveTarget）与 sandbox（traverse 里按 id 选档）两个插件。
// 智能体选项栏由 sandbox 插件贡献字段，前端零业务改动。裁决见 `003-design/058` 。
// 智能体身份三键（实例 id / 物理目录 / 会话视图）与工作区视图键收敛为一个 `AGENT_KEY`
// （值 `AgentHome` = 智能体地址 + 双视图），净 **−3**：新增 `AgentHome` / `AGENT_KEY` /
// `agent_home_of` / `agent_id_in` 四条，退掉旧的 id / 目录 / 两个视图四条门面转出。
// 地址即身份——插件不再分别取「id」「目录」「provider」；消费方跨 agent / memory /
// skill / tool / local / heartbeat / telegram 七个插件，远超 §5.1 两条准入。
// 113 → 117（``）：`SandboxDecision` 让 sandbox 发布方与 tool 执行闸门交换同一次
// 快照裁决；`ApprovalGrant` 让 tool 审批恢复与 collectors 执行闸门交换一次性凭据；
// `VdfsCaller` / `VDFS_CALLER` 让宿主管理入口与模型执行链交换进程内可信主体。
// 四条均不含工具清单 / 策略 / 业务字段，消费方跨至少两个插件。
// 117 → 118（``）：默认收集器整组从服务实现层迁入 sdk，门面只新增 `collectors`
// 一个模块级转发；交换条件是五个插件删除 providers 依赖、providers 删除门面依赖，
// 内部生产边净减 6。实现符号仍住在平台，不在根出口逐条铺开。
// 118 → 117（``）：`TaskVocab` 的唯一生产消费方是 task，类型与常量归位插件，
// 删除 SDK 文件与门面转出；模块级转发保持 13，门面生产行数 1272 → 1271。
// 117 → 115：subagent 插件退场，`AgentPermissions` / `SCOPE_TWIN` 随最后一个生产消费方删除。
// 2026-12-04：+2 = `strip_vap_scheme` 与 `VAP_SCHEME`（VAP 方案前缀的唯一实现与
// 字面量 owner）。消费方是 composite 的地址转发与 vdfs 的挂载根声明，两处共用一条规则。
// 2026-12-04（续）114 → 115：主体就是地址——`PRINCIPAL_MAIN` / `PRINCIPAL_ARBITER`
// 两个常量为跨插件判定词汇（判定、建行、写 `actor` 三处同一串），同批退掉 `principal_of`
// 一条派生入口（净 +1）。两条都不提能力名（§5.1 前半）；消费方：MAIN 在 agent / model /
// runtime 三处写缺省主体，ARBITER 在 reputation 的声明表与写侧闸两处签名。
// 2026-12-05（资源地址化收口）：实测 112；本批撤掉零生产消费方的转出——
// `VDFS_KIND_DIR`、`vap_addr`（仅测试构造器使用，测试通道归 testkit），同批
// `agent_uri` 词汇退役撤掉 `AGENT_URI` / `AGENT_URI_FIELD`。基线随实测收平：
// 不是放宽，账本只许降，基线跟着实测走。
// 112 → 110：VAP 方案词根的门面转出收口到 kernel 直转，`strip_vap_scheme` /
// `VAP_SCHEME` 不再经 sdk 别名进 plugin-api。名字与消费方未变，换的是转出 owner。
// 110 → 112（地址树归容器）：两条 sdk 转出，均过 §5.1 准入——
// · `declared_addr_root`：「体系根地址」的静态声明读取口。地址即路由后，任何
//   想在树内寻址的消费方都要问根，而根名是装配前登记的协议常量（`AddrRootDecl`），
//   不该认识任何插件。消费方：agent / profile / telegram / runtime / http /
//   composite / cli——同一事实七处取，不提能力名。
// · `vdfs_list_items`：`vdfs.list` 回包的**双形状容错解析**（入口信封 / 裸清单）。
//   容器在出口统一回信封、属主直答裸清单，消费方要的是「有哪些条目」，不该为
//   这件事各写一份形状判别。消费方：agent / chat / local(×2) / skill / tool /
//   heartbeat / vdfs(×2)，不提能力名。
// 112 → 109（帧日志 + 游标订阅收口）：撤掉零生产消费方的门面转出 `EventBus`
// （生产方走平台发布端口），同批退掉旧 watch 门面 `vdfs_watch_changes` /
// `vdfs_unwatch_changes`（旧路径订阅表整体删除）。账本只许降，基线随实测收平。
export const SDK_BASELINE = 109

/**
 * 契约层基线：**只许降**（``）。`symbio-contract` 是插件 ABI 的纯形状层，
 * 依赖只有 kernel + serde——这一分支涨 = 插件 ABI 变重，要与「插件真的要用」同批论证。
 *
 * 19 → 22（`` 批 2）：chat 域三条随批 1 的同一判据迁入（同一类型闭包的
 * 地址搬迁，不是新增承诺——sdk 侧同批 −3，两模块合计读数不变）。
 * 22 → 25（``）：text 域三条同判据迁入（sdk 侧同批 −3）。
 * 25 → 31（``）：event_bus 域六条线上契约同判据迁入（sdk 侧同批 −6，两模块合计不变）。
 * 31 → 32：`SEG_ATTACHMENTS` 一条——消息附件目录段，群聊房间与智能体对话两个插件
 * 各写一份就会漂移（`shared-name-audit` 的 SV-001 首次抓到），与 `SEG_MESSAGES`
 * 同一判据（纯路径段字面量，≥2 个扩展消费方）；门面转出块以 `rustfmt::skip`
 * 单行承载，facade-loc 基线净零。
 * 32 → 67（`vdfs-router` 批）：VDFS 从「协议路径信封」改为「地址 + 动作」后，
 * 一动作一契约落 `symbio-platform/src/contract/vdfs_*.rs` 并经契约层转出——
 * 7 个带参动作的请求契约、5 个动作响应形状、6 个无参动作的 key-only 常量，
 * 加 `RoomNotice`（chat 房间通知）与 `ProjectToolsRequest`（模型工具投影），
 * 全部有 ≥2 个跨插件消费方（前端 / LLM 工具 / 网关 / agent / heartbeat / cli）。
 * 这是把原先散在 `kernel/vdfs/request.rs` 与各插件 `VDFS_OPS` 处的形状收拢到
 * 唯一 owner 的**搬迁**，不是新增机制面；同批从内核与插件删掉的同名面见 diff。
 * 67 → 68：只剩插件侧**真在引用**的动作标识——`ACTION_VDFS_WRITE`（心跳 / 子代理的
 * 收件箱写入口）、`ACTION_VDFS_ACTION`（子代理动作桥）与无参动作的六个 key-only 常量；
 * 另外五个 `ACTION_VDFS_{DELETE,EDIT,LIST,SEARCH,TREE}` 没有插件消费方（插件走请求
 * 类型的 `ACTION_KEY`），已从转出块删除，HS-003 零空转。
 */
// 68 → 48（动作契约模块化）：`vdfs.*` 一动作一契约不再平铺成类型名，门面改为按模块转出
// （`pub use symbio_platform::contract::{vdfs_list, …}`）。原先 55 条平铺出口（7 个请求 +
// 5 个回包 + 6 个 key-only 常量 + 动作词表）收成 13 个模块名，同批里没有新增任何一条
// 能力面：模块内仍是同一批 `Request` / `Response` / `ACTION_KEY`。契约层随实测下调；
// 模块粒度转出由 `MODULE_REEXPORT_BASELINE` 显式计件（HS-006），不是隐式出口。
// 48 → 56（一动作一模块收口续）：本轮把通用 `vdfs.action` 信封与插件私有实现里的动作
// 也收成独立契约模块，契约层 +9 个模块名（chat_notify / chat_progress / chat_room_deleted /
// chat_send / participants_list / plugin_registry / action / vdfs_export / vdfs_import /
// vdfs_test，其中 vdfs_action 退役由 action 顶替）、−1（RoomNotice 被 chat_room_deleted
// 取代）。与上一轮同构：仍是「动作从通用信封/插件私有处搬到契约层」的搬迁，每个模块都有
// ≥2 个跨插件消费方，未新增任何能力面。计件已在 `MODULE_REEXPORT_BASELINE` 同步（26→35）。
// 56 → 57（房间读取动作收口）：chat owner 在群聊根与房间地址上提供的五个读取与水印
// 动作（rooms / snapshot / work_ref / watermark.read / watermark.write）共用一个契约模块
// `chat_room`，消费方是 chat 与 agent 两插件。
// 57 → 58（一动作一模块收口续）：`chat_room` / `dialog` / `hook` / `model_tools` 里的
// 跨插件动作拆成独立模块（chat_rooms / chat_snapshot / chat_work_ref /
// chat_watermark_read / chat_watermark_write / classify_decide / classify_parse /
// hook_fire / model_project_tools），`chat_room` 与 `model_tools` 退役；
// 类型集合与消费方未变，只是把已有动作各自归位。
// 58 → 59（chat.join 跨插件邀请）：agent 的 chat_members 与 chat owner 共用加入动作，
// 请求只含 principal_adr；按 DE-061 §2 一动作一契约，不把该形状留在调用方私有模块。
// 59 → 58（成员关系回归标准动作）：加入 = 向 `<房间>/members` 写主体地址，退出 = 删除
// 成员地址，`chat_join` 契约模块随专用动作一并退役；调用方改发 `vdfs_write` / `vdfs_delete`。
// 58 → 56（读游标回归标准资源）：`chat.watermark.read` / `chat.watermark.write` 退役，
// 水位就是成员状态资源（`participant_data/<键>/agent-state.json`）的一次标准读写。
// 56 → 55（树形展开归调用层）：`vdfs.tree` 不是原子动作——它等于逐层 `vdfs.list`，
// 由调用方组合；`vdfs_tree` 契约模块随之退役，门面不再有该出口。
// 契约面不动、转出名字 −1（附件段下沉）：`SEG_ATTACHMENTS` 只有一个生产消费方
// （`chat` 的 `store`；智能体对话的图片内联在消息载荷里，不落目录），按
// 「唯一生产消费方的实现跟随消费方」归 chat 自己，门面只留 `chat` 模块的其余三条。
// 55 → 53（判决路由载荷下沉）：`classify/decide` 与 `classify/parse` 的两份载荷只有
// `classify` 一个消费方（请求由它自己的债表备出、由它自己的路由解析），按 DE-023
// 规则 B 归该插件的 `wire` 模块；跨插件共享的 `Verdict` 仍留在 `dialog`。
// 53 → 52（vdfs.search 退役）：搜索是递归 list + Glob 过滤的组合，归调用层；
// 访问层只留原子动作，契约面少一条名字。
// 52 → 51（vdfs.edit 退役）：精确替换是 read → write 的组合，归调用层；
// 访问层只留原子动作。
export const CONTRACT_BASELINE = 50

/**
 * 语法导出基线：**只许不涨**（）。
 *
 * 这一分支长期「不计债」——理由是内核本来就有的共享类型不增加机制面。理由成立，但它顺带
 * 让 136 条（门面里最大的一个模块面）成了唯一没有任何数字约束的通道：加一条语法符号不需要过
 * 任何棘轮。不计**债**与不计**数**是两件事，后者改起来一分钱不花。
 */
// 136 → 137（``）：`response` 载荷的写方移入执行体后，`answer_id` 必须与读侧
// 共用内核那一份派生（`event_output_text_node_id`）；两处各算一遍会静默漂移。
// 消费方是 `symbio-plugin-model`，不是控制面缺口。
// 137 → 138（``）：model 执行体组装 assistant 应答要声明 `tool_calls` 的配对键，
// 需要 `PromptToolCall` 这一值类型；插件不得直依赖 `symbio_kernel`（HS-001），只能经
// 门面转出。消费方是 `symbio-plugin-model` 的执行体。
// 138 → 137（``）：`OWNER_PRINCIPAL` 在扩展层零消费（唯一引用方 agent 属控制面），
// 按 HS-003 从门面删除；控制面改从 `symbio_platform::kernel::event` 取，棘轮随实测下调。
// 137 → 139（``）：HS-001 对扩展层禁用 `symbio_platform::kernel::` 之后，model 执行体原先
// 直取的三条语法（`event::branch::{removed_ids, unselected_roots}`、`ClosureReason`）
// 必须经门面转出——它们本来就是内核共享类型，只是此前有一条旁路没被计件。此前实测
// 136（基线 137 留了一格余量），加三条后按实测收平到 139。
// 139 → 141（``）：`chat_node` / `principal` 两个模块级条目从 SDK 面换到语法导出。
// 它们本来就是 `symbio-kernel` 的共享语法，此前经 sdk 的整模块转出才被记在 SDK 面；
// 同两个名字换主人，门面之外没有任何新增的可写路径。
// 141 → 116（``）：其中 24 条是 `llm` / `dialog` 迁进 `symbio-sdk` 之后换分支（名字、
// 消费方都没动，见 `SDK_BASELINE` 的注），余下 1 条是 `` 撤掉的模型行读口。
// 语法导出「只许不涨」，下调是账本跟着实测走。
// 116 → 108（``）：`Builder` / `EVENT_RETRY` / `EventStore` / `Store` /
// `VDFS_KIND_DIR` / `Seq` 六条零生产消费方（全部消费方是插件测试面）——测试通道归
// `plugin-api::testkit`，门面不再为测试夹具背书；`EVENT_RETRY` 控制面 loop 改取内核本体。
// 108 → 109（``）：实测已为 109，基线同批收平；不是放宽，账本只许降，
// 基线跟着实测走。新增的一条要有决策号，本批记在 。
// 109 → 110（``）：`DetailColumn` 经 sdk 的 `present` 整模块转出到 plugin-api 门面——插件要声明 `DetailField.columns` 就必须能在自己 crate 里构造列定义，而门面是插件唯一可依赖的机制层（E-009 插件互不可见）。同名的 kernel 共享语法换的是门面可见性，不是新增可写路径；通用表格列契约见 DE-059 / 。
// 110 → 111（``）：`vdfs_normalize_path` 是地址契约的共享纯语法，VDFS / local / sandbox 三个插件必须用同一份归一化事实，不能各自解释分隔符与绝对锚点。
// 111 → 112（``）：`vdfs_resolve_path` 同属地址契约的共享纯语法，按有效 WORKDIR 解析相对路径；三个插件必须共用，不能各自解释盘符相对路径与工作目录。
// 112 → 111（``）：`PluginPayloadWire` 是线路载荷，消费方转为共享传输
// `symbio-http`；插件门面不再为桌面 IPC / HTTP 双协议转发它。
// 111 → 113（本轮：挂载点自报呈现）：挂载点要带插件自报的图标与直达路由，而投影发生在
// **容器插件**（`symbio-plugin-composite`）里——它写的必须是内核自述的同一组键名
// `NODE_KEY_ICON` / `NODE_KEY_HOME_ROUTE`。插件不得直依赖 `symbio_kernel`（HS-001），
// 各写一份字面量又会静默漂移（键名一改，投影就悄悄不生效），故经门面转出这两个常量：
// 转的是**键名**，不是新增的可写路径。
// 113 → 111：`CapabilityFamily` 只剩测试面消费者，移入 `testkit`，语法导出随实删下调。
// 111 → 112（路径参数化改造）：`PLUGIN_PATH_KEY` 是信封 metadata 的线上字段名——
// gateway / agent 插件要写它、宿主读侧（ingress / supervisor）读它，各写一份字面量会静默
// 漂移；插件不得直依赖内核（HS-001），故经门面转出键名。转的是**键名**，不是新增的
// 可写路径（与 `NODE_KEY_ICON` 同类）。
export const GRAMMAR_BASELINE = 112

/**
 * 模块级转发的基线：**只许不涨**（）。
 *
 * 白名单里有一类条目指向的不是一条符号，而是一个**子模块**（`chat_node` / `ring` /
 * `principal` / `family`）：一行放出的是一整个命名空间，而 HS-003 只按名字核消费方
 * （`symbio_plugin_api::chat_node::…` 用到的那些名字根本不在白名单的任何一行里）。
 * 这不是要禁掉模块转发——同族符号整块给出是合理的——而是要它**显式**：一行换 N 条，
 * 得在账上有数，不能是排版事故。
 */
// 6 → 13（）：同一次「壳文件收掉」把 7 个模块名与改名转出的 `text` 抬到根上。
// 它们此前各自在壳里以 `pub use …::*;` 放出一整个命名空间——那正是本判据要显式化的
// 形状（），只是壳文件让读数漏掉了。一行换 N 条的账现在记在门面上，条目一个不少。
//  复查时补上**单段模块转出**（`pub use symbio_platform::sdk::events;`）这一形态：它同样
// 一行放出一整个命名空间，此前不在 `collect` 的匹配里。补完后实测仍是 13——`events`
// 按 CS-008 / CP-004 留在门面，没有换成 `pub use`。
// 13 → 14（）：`reports` 模块随登记面整块搬进 sdk，一行放出报表的全部类型与读口；
// 这是  要显式化的形状。`views` 没有上门面（零扩展消费方，HS-003）。
//  后 `chat_node` / `principal` 改由语法导出从内核转出：同两个名字换来源，条数不变。
// 14 → 13（``）：`fact_source` 模块级转发随登记面五条一并退场（agent 走豁免
// 直取 sdk 本体）。
//  的 `collectors` 由现有计件归入 SDK 面，模块级转发读数仍为 13。
// 13 → 26（动作契约模块化）：`vdfs.*` 动作契约按一动作一模块转出（13 个模块名）。
// 它们原先以 55 条平铺符号计在契约层，一行换 N 条的形状现在如实计数——契约层同期
// 68 → 48，门面总出口净减。放宽的是「模块粒度」这一格的计件口径，不是可写面。
// 26 → 35（一动作一模块收口续）：上一轮只模块化了 `vdfs.*`；本轮把原先藏在通用
// `vdfs.action` 信封与插件私有实现里的动作也各自收进契约层，新增 9 个模块名：
// `chat_notify` / `chat_progress` / `chat_room_deleted` / `chat_send`（群聊事件，
// agent 与 chat 两插件各一份）、`participants_list`（群成员发现，chat/profile/agent
// 三方）、`plugin_registry`（注册表列/启停，composite 与 plugin_manager 两方）、
// `action`（通用动作桥 Outcome）、`vdfs_export` / `vdfs_import` / `vdfs_test`
// （原信封动词升级为独立动作，mcp/model/skill 多插件消费）。每个都有 ≥2 个跨插件
// 消费方，模块内仍是同一批 `Request` / `ACTION_KEY`，是从信封与插件私有处搬来，
// 不是新增能力面；同批通用信封 `vdfs_action` 与 `RoomNotice` 退场。
// 35 → 36（房间读取动作收口）：新增 `chat_room` 一个模块名（5 条共享动作名），
// chat 与 agent 两插件消费。
// 36 → 45（一动作一模块收口续）：新增 10 个动作模块，退役 `chat_room`；`model_tools`
// 原先只平铺转出一个类型，不计模块级转发。模块内仍是同一批类型与动作键，消费方未变。
export const MODULE_REEXPORT_BASELINE = 46

/**
 * 契约层在折叠后的门面源码里的名字（`symbio_platform::contract` → 该分支名）。
 * 单独成常量：正则里用拼接，说明文字里不写出一条可打开而实际不存在的 crate 路径。
 */
const CONTRACT_ARM = 'symbio_contract'

/** 门面白名单所在的文件与块的起止标记。 */
export const FACADE = 'crates/symbio-plugin-api/src/lib.rs'
/**
 * `symbio-providers` 的**重依赖**：嵌入推理的原生运行时 `ort`（连同 `tokenizers`）。
 * 它默认必须关（）：判据只看 manifest——重依赖是 `optional = true`，
 * 且 `[features] default` 不含 `embedding`。
 */
export const HEAVY_ARM = {
  manifest: 'crates/symbio-providers/Cargo.toml',
  dep: 'ort',
  feature: 'embedding',
}

/** 返回 `symbio-providers` manifest 里重依赖的违规项（文件不存在 ⇒ 无此风险，返回空）。 */
export function heavyArmViolations(toml) {
  const errors = []
  const depLine = toml.split(/\r?\n/).find((l) => new RegExp(`^${HEAVY_ARM.dep}\\s*=`).test(l.trim()))
  if (!depLine || !/optional\s*=\s*true/.test(depLine)) {
    errors.push(
      `${HEAVY_ARM.manifest}  里 \`${HEAVY_ARM.dep}\` 不是 \`optional = true\`——` +
        `嵌入运行时必须可选（HS-004，）：插件不该为一个胶水符号链接整套 ONNX 运行时`,
    )
  }
  const idx = toml.indexOf('[features]')
  const rest = idx >= 0 ? toml.slice(idx + '[features]'.length) : ''
  const next = rest.search(/^\[/m)
  const fb = next >= 0 ? rest.slice(0, next) : rest
  const dm = /^\s*default\s*=\s*\[([^\]]*)\]/m.exec(fb)
  if (dm && dm[1].split(',').some((s) => s.trim().replace(/["']/g, '') === HEAVY_ARM.feature)) {
    errors.push(
      `${HEAVY_ARM.manifest}  的 \`[features] default\` 含 \`${HEAVY_ARM.feature}\`——` +
        'HS-004 / ：默认关，宿主与需要它的插件各自显式开；默认开等于把这条裁决作废',
    )
  }
  return errors
}

/**
 * 门面里按来源 crate 分区的三条 `pub use` 语句形态。
 *
 * **这里原来是一条块锚点**（`BLOCK_START` 锚的是旧的 core 门面块）。 删掉那个
 * crate 之后锚点再也打不中，`readWhitelist` 于是恒返回 `[]`——HS-002 读到「机制条目 0 条」、
 * 恒等于基线 0、恒绿。**判据与它守的对象一起消失，而它自己不红**（ 的第二次实例，
 * 而且是同一个人在同一件事上第二次踩）。
 *
 * 改法是换判据的形状：不问「那段块在不在」，问「门面把这些 `pub use` 都发给了谁」。
 * 分区是**穷尽**的——除 kernel / contract / sdk / deploy 之外的任何来源都算机制条目，所以
 * 旧 core 若回来不需要任何锚点也当场红；同时要求**至少读到一条** `pub use …::`，
 * 读不到就退 null（判不了不许亮绿灯）。
 */
const USE_STMT_RE = /pub use\s+([A-Za-z_][A-Za-z0-9_]*)(?:::[A-Za-z0-9_]+)*::(\{[^}]*\}|[A-Za-z0-9_]+|\*)\s*;/g

/** 门面允许的四个来源：语法（kernel）/ ABI 形状（contract）/ 机制（sdk）/ 装配常量（deploy）。 */
export const FACADE_ARMS = ['symbio_kernel', 'symbio_contract', 'symbio_sdk', 'symbio_deploy']

/**
 * 已退役的旧 core crate 名——HS-005 要禁的就是它（Cargo `[dependencies]` 侧的连字符拼写）。
 *
 * 拆开拼写：它已不在活跃区作引用，但这条判据必须能报出被禁的名字。
 */
export const RETIRED_CORE_CRATE = `symbio${'-'}core`
/** 同一旧名在 Rust 源码里的下划线拼写（`pub use` 语句按它判「四模块之外」）。 */
export const RETIRED_CORE_MODULE = `symbio${'_'}core`
/** 语法导出：可能有多块（按 kernel 子模块分组），因此按正则全量取。 */
const GRAMMAR_RE = /pub use symbio_kernel(?:::[A-Za-z0-9_:]+)?::\{([^}]*)\}/g
/**
 * 单名一行的写法（`pub use symbio_platform::kernel::view::Budget;` / `pub use symbio_platform::sdk::clock::clock_now_ms;`）。
 *
 * 花括号组与单名一行是同一张名单的两种排版，**判据必须两种都读到**：
 * 只认花括号组时，一条单名重导出让 HS-003 的「每条都要报得出消费方」整条绕过去——
 * 那正是最容易藏匿空转条目的形状（一行、无逗号、无人注意）。
 */
const GRAMMAR_SINGLE_RE = /pub use symbio_kernel(?:::[A-Za-z0-9_]+)*::([A-Za-z0-9_]+);/g
/**
 * SDK 面：同样按模块分组、可能有多块（）。它**不计债**——这些机制只依赖内核，
 * 插件取它们不增加「要认识整个宿主」的代价——但它是门面对插件的承诺，所以和语法导出
 * 一样受 HS-003 管（每一条都要报得出消费方）。
 */
const SDK_RE = /pub use symbio_sdk(?:::[A-Za-z0-9_:]+)?::\{([^}]*)\}/g
const SDK_SINGLE_RE = /pub use symbio_sdk(?:::[A-Za-z0-9_]+)*::([A-Za-z0-9_]+);/g
const CONTRACT_RE = /pub use symbio_contract(?:::[A-Za-z0-9_:]+)?::\{([^}]*)\}/g
const CONTRACT_SINGLE_RE = /pub use symbio_contract(?:::[A-Za-z0-9_]+)*::([A-Za-z0-9_]+);/g
/**
 * 带改名的转发（`pub use symbio_platform::sdk::text::tokenizer as text;`）。
 *
 * 四模块的另外两条正则都要求 `;` 紧跟在名字后，改名写法读不到——而插件看到的正是
 * **别名**。读不到它，这一行既不进棘轮、也逃过 HS-003（一条完全不可审的出口）。
 * 条目名取别名：消费方写的就是别名。
 */
const AS_ALIAS_RE =
  /pub use\s+(symbio_kernel|symbio_contract|symbio_sdk|symbio_deploy)((?:::[A-Za-z0-9_]+)*)::([A-Za-z0-9_]+)\s+as\s+([A-Za-z0-9_]+)\s*;/g

/** 各分支的源码根（相对 `crates/`；四模块同住平台 crate 的四个子目录）。 */
const CRATE_SRC = {
  symbio_kernel: path.join('symbio-platform', 'src', 'kernel'),
  symbio_contract: path.join('symbio-platform', 'src', 'contract'),
  symbio_sdk: path.join('symbio-platform', 'src', 'sdk'),
}

/** `pub use <模块>::<segs>::<name>` 指向的是不是一个真实模块（按文件判，不按名字猜）。 */
function isModuleItem(root, crate, segs, name) {
  const dir = CRATE_SRC[crate]
  if (!dir) return false
  const base = path.join(root, 'crates', dir, ...segs)
  return fs.existsSync(path.join(base, name + '.rs')) || fs.existsSync(path.join(base, name, 'mod.rs'))
}

/**
 * 门面在根上转出的**模块名**（含改名后的别名）。
 *
 * 这些名字是「本 crate 内的转手」：`pub use rows::{RowHandler, …};` 的 `rows` 已由
 * 根上一行 `pub use symbio_platform::sdk::plugin::rows;` 从机制条目转来，第二条只是把同一个
 * 来源的符号再摊到根上——它不是「四模块之外的来源」，不该按白名单条目计。判据按
 * **来源**分区，所以别名必须跟随它的来处（``）。
 */
export function facadeModuleAliases(root, src) {
  const out = new Set()
  for (const m of src.matchAll(/pub use\s+(symbio_kernel|symbio_contract|symbio_sdk)::([A-Za-z0-9_:]+)::\{([^}]*)\};/g)) {
    const segs = m[2].split('::')
    for (const raw of m[3].replace(/\n/g, ' ').split(',')) {
      const parts = raw.trim().split(/\s+as\s+/)
      const name = (parts[0] ?? '').trim()
      if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) continue
      if (isModuleItem(root, m[1], segs, name)) out.add((parts[1] ?? name).trim())
    }
  }
  for (const m of src.matchAll(
    /pub use\s+(symbio_kernel|symbio_contract|symbio_sdk)::([A-Za-z0-9_:]+)::([A-Za-z0-9_]+)(?:\s+as\s+([A-Za-z0-9_]+))?;/g,
  )) {
    if (isModuleItem(root, m[1], m[2].split('::'), m[3])) out.add(m[4] ?? m[3])
  }
  return out
}

/** 把 `a, b as c` 这类清单切成符号名（取 `as` 之后的别名）。 */
function splitSymbols(body) {
  return body
    .replace(/\n/g, ' ')
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean)
    .map((s) => s.split(/\s+as\s+/).pop().trim())
}

/**
 * 门面按来源分支分区读数。
 *
 * 返回 `{ counts, other }`：`counts` 是每个来源 crate 的语句数（日志里显示，让「0 条机制条目」
 * 是一次**读数**而不是一次沉默），`other` 是除四模块之外那些语句放出的符号名。
 * 读不到任何 `pub use …::` ⇒ `null`（判据的输入不在，不许亮绿灯，）。
 */
export function readFacadeArms(root) {
  const src = readFacade(root)
  if (src === null) return null
  // 门面自己的模块（`pub use context::{…}` 这类）不是「来源」，是同一 crate 内的转手。
  // 按**文件是否存在**判，而不是按名字清单：新加一个本模块的转发不必回改这里。
  const ownDir = path.join(root, 'crates', 'symbio-plugin-api', 'src')
  const own = new Set(
    fs.existsSync(ownDir)
      ? fs.readdirSync(ownDir).map((f) => f.replace(/\.rs$/, '')).concat(['crate', 'self', 'super'])
      : [],
  )
  // 根上从四模块转出的模块名也是「本 crate 内的转手」：`pub use rows::{…}` 的来源
  // 不是另一个 crate，而是同一份机制条目的再摊开（``）。
  for (const name of facadeModuleAliases(root, src)) own.add(name)
  const counts = {}
  const other = []
  let read = 0
  for (const m of src.matchAll(AS_ALIAS_RE)) {
    read += 1
    counts[m[1]] = (counts[m[1]] ?? 0) + 1
  }
  for (const m of src.matchAll(USE_STMT_RE)) {
    read += 1
    const crate = m[1]
    counts[crate] = (counts[crate] ?? 0) + 1
    if (FACADE_ARMS.includes(crate) || own.has(crate)) continue
    const body = m[2]
    if (body === '*') {
      other.push('*')
      continue
    }
    other.push(...splitSymbols(body.replace(/^\{|\}$/g, '')))
  }
  if (read === 0) return null
  return { counts, other, read }
}

/**
 * 读出门面白名单的符号清单：**除四模块之外的一切来源**。
 *
 * 空清单是一次**测量结果**（门面今天只从 kernel / contract / sdk / deploy 取东西），它的证据是
 * `readFacadeArms` 确实读到了 `read > 0` 条语句——这正是它和「锚点打不中所以返回 []」
 * 的区别，也是  要求的那一步。
 */
export function readWhitelist(root) {
  const arms = readFacadeArms(root)
  return arms === null ? null : arms.other
}

/** 读出门面语法导出的符号清单（`symbio_kernel` 各分块的并集）。 */
export function readGrammar(root) {
  const src = readFacade(root)
  if (src === null) return null
  const out = []
  for (const m of src.matchAll(GRAMMAR_RE)) out.push(...splitSymbols(m[1]))
  for (const m of src.matchAll(GRAMMAR_SINGLE_RE)) out.push(m[1])
  for (const m of src.matchAll(AS_ALIAS_RE)) if (m[1] === 'symbio_kernel') out.push(m[4])
  return out.length ? out : null
}

/** 读出门面契约层的符号清单（`symbio_contract` 各分块的并集，）。 */
export function readContractArm(root) {
  const src = readFacade(root)
  if (src === null) return null
  const out = []
  for (const m of src.matchAll(CONTRACT_RE)) out.push(...splitSymbols(m[1]))
  for (const m of src.matchAll(CONTRACT_SINGLE_RE)) out.push(m[1])
  return out.length ? out : null
}

/** 读出门面 SDK 面的符号清单（`symbio_sdk` 各分块的并集）。 */
export function readSdkArm(root) {
  const src = readFacade(root)
  if (src === null) return null
  const out = []
  for (const m of src.matchAll(SDK_RE)) out.push(...splitSymbols(m[1]))
  for (const m of src.matchAll(SDK_SINGLE_RE)) out.push(m[1])
  for (const m of src.matchAll(AS_ALIAS_RE)) if (m[1] === 'symbio_sdk') out.push(m[4])
  return out.length ? out : null
}

/** manifest 的 `[dependencies]` 段里是否有某个键（HS-005 只问门面自己，不判插件）。 */
function dependenciesHas(toml, name) {
  let inDeps = false
  for (const line of toml.split(/\r?\n/)) {
    const t = line.trim()
    if (/^\[.*\]$/.test(t)) {
      inDeps = t === '[dependencies]'
      continue
    }
    if (!inDeps) continue
    if (new RegExp(`^${name.replace(/[-/\\^$*+?.()|[\]{}]/g, '\\$&')}\\s*=`).test(t)) return true
  }
  return false
}

/**
 * 扩展层插件真正引用到的门面符号（剥注释后）：`symbio_plugin_api::X` 与
 * `symbio_plugin_api::{A, B}` 两种形态。
 *
 * **测试文件不算消费方**（）：门面条目的存续消费方是扩展层**生产**代码——
 * 这与全仓公共面的统一口径一致（`core-export-audit` C-003 / `arch-shape-audit`：
 * 测试文件与 `#[cfg(test)]` 模块都不算）。测试是插件的内部验证，不是它对外承诺的
 * 依赖面；测试要用的宿主词汇走 `[dev-dependencies]` 直取来源 crate（先例：
 * `composite` / `model` 的测试直取 sdk， 的门面口径节）。此前本函数把
 * `.test.rs` 也计入消费方，注释把「只有测试在用」的复判悬空委托给 C-003——
 * 而门面从来不在 C-003 的扫描范围里，委托落空，测试面消费在给条目续命
 * （实测 SDK 面 138 条里有 7 条的生产消费为零）。
 */
export function collectConsumers(root, pluginNames) {
  const used = new Set()
  for (const name of pluginNames) {
    const srcDir = path.join(root, 'crates', name, 'src')
    if (!fs.existsSync(srcDir)) continue
    for (const f of walkFiles(srcDir, { exts: ['.rs'] })) {
      if (f.endsWith('.test.rs')) continue
      const code = stripRustCode(fs.readFileSync(f, 'utf8'))
      // 统一两形态（ 收集器保真度）：
      // ① `use symbio_plugin_api::<路径表达式>;`——花括号当分隔符拆 token，每段取
      //    **叶子名**（嵌套花括号 `a::{b::{C}, D}` 因此不截断——旧写法 `[^}]*` 在内层
      //    第一个 `}` 处停，同一条 use 里排在嵌套组之后的符号全部漏计，生产消费方
      //    被误判成空转（假红））。
      // ② 内联限定路径 `symbio_plugin_api::a::b::C`（表达式里直接写全路径）——每段
      //    都算（模块转发放出整个命名空间，叶子名是它放出的名字之一；只计首段会把
      //    经子模块路径消费的条目误判成空转）。
      for (const m of code.matchAll(/use\s+symbio_plugin_api::([^;]+);/g)) {
        for (const raw of m[1].split(/[{},]/)) {
          const parts = raw.trim().split(/\s+as\s+/)
          // 别名只是本地名，**被消费的是 `as` 前面那个门面符号**。`X as _` 尤其如此：
          // 它把 trait / 常量带进作用域只为调方法（`LlmAdapter as _`），旧实现取别名
          // 得到 `_`、把真正的消费方数丢，白名单条目被误判成空转（HS-003 假红）。
          for (const cand of [parts[0], parts.length > 1 ? parts[1] : '']) {
            const leaf = cand.trim().split('::').filter(Boolean).pop()
            if (leaf && leaf !== '_' && /^[A-Za-z_][A-Za-z0-9_]*$/.test(leaf)) used.add(leaf)
          }
        }
      }
      for (const m of code.matchAll(/symbio_plugin_api::([A-Za-z0-9_:]+)/g)) {
        for (const seg of m[1].split('::').filter(Boolean)) {
          if (/^[A-Za-z_][A-Za-z0-9_]*$/.test(seg)) used.add(seg)
        }
      }
    }
  }
  return used
}

/**
 * 门面里**指向子模块**的条目（）。
 *
 * 判法是「看文件」而不是「看名字」：对 `pub use <crate>::<父路径>::<名字>;`，去
 * `<crate>/src/<父路径>/<名字>.rs` 或 `<父路径>/<名字>/mod.rs` 找那个模块。名字撞车是常态
 * （`projection::transcript` 是模块，`transcript::transcript` 是函数），按名字猜会把函数
 * 误判成模块，判据就变成噪音。
 */
export function collectModuleReexports(root) {
  const out = new Set()
  const crates = {
    symbio_kernel: path.join(root, 'crates', 'symbio-platform', 'src', 'kernel'),
    symbio_sdk: path.join(root, 'crates', 'symbio-platform', 'src', 'sdk'),
    symbio_contract: path.join(root, 'crates', 'symbio-platform', 'src', 'contract'),
  }
  const src = readFacade(root)
  const isMod = (base, segs, name) => {
    const dir = path.join(base, ...segs)
    return fs.existsSync(path.join(dir, name + '.rs')) || fs.existsSync(path.join(dir, name, 'mod.rs'))
  }
  for (const m of src.matchAll(/pub use (symbio_kernel|symbio_sdk)::([A-Za-z0-9_:]+)::\{([^}]*)\};/g)) {
    const base = crates[m[1]]
    const segs = m[2].split('::')
    for (const raw of splitSymbols(m[3])) if (isMod(base, segs, raw)) out.add(raw)
  }
  for (const m of src.matchAll(/pub use (symbio_kernel|symbio_sdk)::([A-Za-z0-9_:]+)::([A-Za-z0-9_]+);/g)) {
    const base = crates[m[1]]
    const segs = m[2].split('::')
    if (isMod(base, segs, m[3])) out.add(m[3])
  }
  // 单段转出（`pub use symbio_platform::sdk::events;`）同样一行放出一整个命名空间：不给它留
  // 不计数的一格，否则「换个写法」就能绕过本判据（）。
  for (const m of src.matchAll(/pub use (symbio_kernel|symbio_sdk)::([A-Za-z0-9_]+);/g)) {
    if (isMod(crates[m[1]], [], m[2])) out.add(m[2])
  }
  // 契约层模块转出允许**零段父路径**（`pub use <契约层>::{vdfs_list, …};`）：
  // 动作契约直接挂在 `contract` 子模块下。只认 `::<父路径>::{…}` 会把这一形态读成
  // 「一条符号也没有」，模块粒度转出于是绕过了本判据。单独一条循环，避免动到
  // 内核 / SDK 两模块既有的读数（那里同名函数与模块共存，零段匹配会误判）。
  // 分支名从常量拼正则：判据的说明文字里出现的分支名不带 `::`，不构成一条可打开的 crate 路径。
  const contractArm = crates.symbio_contract
  for (const m of src.matchAll(new RegExp(`pub use ${CONTRACT_ARM}::(?:([A-Za-z0-9_:]+)::)?\\{([^}]*)\\};`, 'g'))) {
    const segs = (m[1] ?? '').split('::').filter(Boolean)
    for (const raw of splitSymbols(m[2])) if (isMod(contractArm, segs, raw)) out.add(raw)
  }
  for (const m of src.matchAll(new RegExp(`pub use ${CONTRACT_ARM}::([A-Za-z0-9_]+);`, 'g'))) {
    if (isMod(contractArm, [], m[1])) out.add(m[1])
  }
  // 改名转出：放出的名字是别名，但对插件来说就是那一整个模块（`text` → `tokenizer`）。
  for (const m of src.matchAll(AS_ALIAS_RE)) {
    if (!(m[1] in crates)) continue
    const segs = m[2].split('::').filter(Boolean)
    if (isMod(crates[m[1]], segs, m[3])) out.add(m[4])
  }
  return out
}

/** 递归收集 `Cargo.toml` —— HS-005 的另一半扫描面（源码只盖住 `use`，依赖键在 manifest）。 */
function walkManifests(dir, out = []) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name)
    if (e.isDirectory()) walkManifests(p, out)
    else if (e.name === 'Cargo.toml') out.push(p)
  }
  return out
}

export function run(root) {
  const cratesDir = path.join(root, 'crates')
  if (!fs.existsSync(cratesDir)) {
    console.log(`${red('[ERROR]')} plugin-surface-audit：范围读不出——缺少 crates/`)
    return 2
  }

  const plugins = fs
    .readdirSync(cratesDir, { withFileTypes: true })
    .filter((e) => e.isDirectory() && e.name.startsWith('symbio-plugin-'))
    .map((e) => e.name)
    .sort()
  if (plugins.length === 0) {
    console.log(`${red('[ERROR]')} plugin-surface-audit：crates/ 下一个 symbio-plugin-* 都没有`)
    return 2
  }

  const errors = []
  let scannedFiles = 0
  let scannedPlugins = 0

  for (const name of plugins) {
    if (CONTROL_PLANE.includes(name)) continue
    scannedPlugins++
    const dir = path.join(cratesDir, name)

    const srcDir = path.join(dir, 'src')
    if (!fs.existsSync(srcDir)) continue
    for (const f of walkFiles(srcDir, { exts: ['.rs'] })) {
      // 测试面不判：`*.test.rs` 是插件的**内部验证**，不是它对外承诺的依赖面。
      // 容器测试要扮演一次「轮次派发」才能验证路由转发，那批符号属于控制面的容器
      // 概念（`TurnSpec` / `TurnDispatch` / …），门面白名单里没有也不该有（）。
      // 这与 EX-008 对 `*.test.rs` 不判是同一条纪律：测试可以把宿主词汇摆上桌。
      if (f.endsWith('.test.rs')) continue
      scannedFiles++
      const code = stripRustCode(fs.readFileSync(f, 'utf8'))
      const lines = code.split('\n')
      for (const [idx, line] of lines.entries()) {
        for (const pfx of FORBIDDEN_PREFIXES) {
          if (!line.includes(pfx)) continue
          // 报出这一行命中的**具体**子模块（`symbio_platform::sdk::`），读日志的人不必自己去对。
          const specific = /symbio_platform::(?:kernel|sdk|contract|deploy)::/.exec(line)
          errors.push(
            `${path.relative(root, f).split(path.sep).join('/')}:${idx + 1}  \`${specific?.[0] ?? pfx}\`——` +
              '扩展层插件源码只经 `symbio_plugin_api::…` 取宿主面（HS-001 / ）：' +
              '`symbio_platform::` 是平台 crate（语法 / 机制 / ABI 形状 / 部署常量），扩展层插件依赖它等于绕开门面直接认宿主；' +
              '扩展层要的共享类型由门面的四模块转出，绕开它等于绕开门面的计件与消费方核对',
          )
        }
      }
    }
  }

  const arms = readFacadeArms(root)
  if (arms === null) {
    console.log(
      `${red('[ERROR]')} plugin-surface-audit：读不出门面白名单（${FACADE}）——` +
        '一条 `pub use …::` 都没读到。门面文件在、但读法失效时，HS-002 会读到 0 条并恒绿（）',
    )
    return 1
  }
  const wl = arms.other
  const gram = readGrammar(root) ?? []
  const sdk = readSdkArm(root) ?? []
  const contract = readContractArm(root) ?? []
  const n = wl.length
  if (n > WHITELIST_BASELINE) {
    errors.push(
      `门面机制条目 ${n} 条 > 基线 ${WHITELIST_BASELINE}——HS-002 只许降（ / ）；` +
        '新增一条要把「谁消费、为什么非给插件不可」写成决策理由，并同步上调 `WHITELIST_BASELINE`',
    )
  }
  const nc = contract.length
  if (nc > CONTRACT_BASELINE) {
    errors.push(
      `门面契约层 ${nc} 条 > 基线 ${CONTRACT_BASELINE}——HS-002 只许降（）：` +
        '契约层是插件 ABI 的纯形状面，新增一条要与「插件真的要用」同批论证并同步上调基线',
    )
  }
  const ns = sdk.length
  if (ns > SDK_BASELINE) {
    errors.push(
      `门面机制条目（SDK）${ns} 条 > 基线 ${SDK_BASELINE}——HS-002 只许降，两模块同一把尺子（）；` +
        '新增一条要过 §5.1 的两条准入（不提能力名 ∧ ≥2 条能力要用），写成决策并同步上调 `SDK_BASELINE`',
    )
  }

  // 语法导出与模块级转发：两条零代价通道，同一把尺子（）。
  if (gram.length > GRAMMAR_BASELINE) {
    errors.push(
      `门面语法导出 ${gram.length} 条 > 基线 ${GRAMMAR_BASELINE}——HS-006 只许不涨（）：` +
        '语法导出不计债，但计件；新增一条要写成决策并同步上调 `GRAMMAR_BASELINE`',
    )
  }
  const moduleEntries = [...collectModuleReexports(root)]
  if (moduleEntries.length > MODULE_REEXPORT_BASELINE) {
    errors.push(
      `门面模块级转发 ${moduleEntries.length} 条 > 基线 ${MODULE_REEXPORT_BASELINE}——HS-006 ()：` +
        `\`${moduleEntries.join('\` / \`')}\` 各自放出一整个子模块，一行换 N 条；` +
        '要加就把「为什么整块给」写成决策并同步上调基线',
    )
  }

  // 消费方计数：**全部插件的生产代码**（扩展层 + 控制面），测试文件不续命（）。
  // 控制面 loop / agent 也是插件、也经门面拿宿主面——它们的生产消费同样证明一条
  // 出口不是空转；旧口径把它们排除，等于让「只被控制面用」的活条目永远过不了这关，
  // 反过来又逼着控制面去挖 E-009 不允许的 sdk 直连。测试面不计（与 C-003 同尺）：
  // 只被测试用的条目是空转，通道归 `plugin-api::testkit`（E-009 ⑥ 的测试设施公共出口）。
  const used = collectConsumers(root, plugins)
  // 两模块都判：语法导出不计债，但同样不许有空转条目——它也是门面对插件的承诺。
  for (const s of [...wl, ...gram, ...contract, ...sdk]) {
    if (used.has(s)) continue
    errors.push(
      `门面白名单 \`${s}\` 在插件生产代码里零引用——HS-003：白名单每一条都要报得出消费方` +
        '（与 C-003 同一把尺子，测试面不续命），报不出的就是空转条目，删掉它',
    )
  }

  // HS-005：旧 core 名不得回到活跃区（门面 manifest + 任一活跃 crate 的源码 / manifest）。
  //
  // 前半（）：门面不得依赖旧 core。机制条目归零之后，这一条把「下次再为一条控制面
  // 符号整块依赖实现层」的路堵死——否则 21 个插件的编译图会重新背上控制面。
  // 后半（）：旧 core 整棵并入 sdk 之后，任何 `use` / 依赖键写它都是编译不了的
  // 死引用。**这条判据不是「名字不存在所以永远绿」**：被禁名以常量拼出，但扫描面是
  // 真实源码；回归用例把两种拼写写进夹具，各自必须红。
  const retiredCoreHits = []
  const nameRe = (name) => new RegExp(`\\b${name.replace(/[-/\\^$*+?.()|[\]{}]/g, '\\$&')}\\b`)
  const allRs = walkFiles(cratesDir, { exts: ['.rs'] })
  const allManifests = walkManifests(cratesDir)
  for (const f of allRs) {
    const code = stripRustCode(fs.readFileSync(f, 'utf8'))
    for (const name of [RETIRED_CORE_MODULE, RETIRED_CORE_CRATE]) {
      if (nameRe(name).test(code)) {
        retiredCoreHits.push(`${path.relative(root, f).split(path.sep).join('/')}（\`${name}\`）`)
      }
    }
  }
  for (const manifest of allManifests) {
    const lines = fs.readFileSync(manifest, 'utf8').split(/\r?\n/)
    for (const line of lines) {
      if (line.trim().startsWith('#')) continue
      for (const name of [RETIRED_CORE_MODULE, RETIRED_CORE_CRATE]) {
        if (nameRe(name).test(line)) {
          retiredCoreHits.push(
            `${path.relative(root, manifest).split(path.sep).join('/')}（\`${name}\`）`,
          )
        }
      }
    }
  }
  if (retiredCoreHits.length) {
    errors.push(
      `活跃区仍有已退役的旧 core 名：${[...new Set(retiredCoreHits)].join(' / ')}——HS-005 (/)：` +
        '旧 core 已整棵并入平台（`symbio-platform` 的 `sdk` 子模块）；源码里的 `use` 改成 `symbio_platform::sdk::…` / `symbio_platform::kernel::…`，' +
        'manifest 里的依赖键整条删掉。同一条判据也挡门面重新依赖实现层',
    )
  }
  const facadeManifest = path.join(root, 'crates', 'symbio-plugin-api', 'Cargo.toml')
  if (fs.existsSync(facadeManifest)) {
    const toml = fs.readFileSync(facadeManifest, 'utf8')
    if (dependenciesHas(toml, RETIRED_CORE_CRATE)) {
      errors.push(
        `crates/symbio-plugin-api/Cargo.toml  [dependencies] 里有 \`${RETIRED_CORE_CRATE}\`——HS-005 ()：` +
          '门面对宿主侧只依赖 `symbio-platform` 一条（语法 / 机制 / ABI 形状 / 部署常量都在它里面）；' +
          '要一条控制面符号，先论证它属于扩展面还是该换成宿主调用口',
      )
    }
  }

  // HS-004：插件胶水层的重依赖默认必须是关的。文件不存在 ⇒ 这个仓没有那层胶水，无此风险。
  const heavyP = path.join(root, HEAVY_ARM.manifest)
  const heavy = fs.existsSync(heavyP) ? heavyArmViolations(fs.readFileSync(heavyP, 'utf8')) : []
  errors.push(...heavy)

  if (errors.length) {
    for (const e of errors) console.log(`${red('[ERROR]')} ${e}`)
    console.log(`\n扩展层宿主面：${errors.length} 处违规（HS-001 / HS-002 / HS-004 / HS-005）`)
    return 1
  }

  if (n < WHITELIST_BASELINE) {
    console.log(
      yellow(
        `△ HS-002 门面机制条目 ${n} 条 < 基线 ${WHITELIST_BASELINE}：请把 ` +
          '`WHITELIST_BASELINE` 同步下调（账本只许降，基线跟着降才不是空转）',
      ),
    )
  }
  if (ns < SDK_BASELINE) {
    console.log(
      yellow(
        `△ HS-002 门面机制条目（SDK）${ns} 条 < 基线 ${SDK_BASELINE}：请把 ` +
          '`SDK_BASELINE` 同步下调（账本只许降，基线跟着降才不是空转）',
      ),
    )
  }
  console.log(
    green(
      `✓ HS-001 扩展层零直接依赖：${scannedPlugins} 个非控制面插件的 ${scannedFiles} 个源文件` +
        `没有 \`symbio_platform::sdk::\` / \`symbio_platform::deploy::\` / \`symbio_platform::kernel::\` 前缀（控制面 ${CONTROL_PLANE.length} 个源码前缀豁免：` +
        `${CONTROL_PLANE.join(' / ')}；manifest 依赖边归 E-009，控制面不豁免）· HS-002 机制条目 ${n} 条（基线 ${WHITELIST_BASELINE}，` +
        `读数来自 ${arms.read} 条 \`pub use\` 语句：` +
        `${FACADE_ARMS.map((c) => `${c} ${arms.counts[c] ?? 0}`).join(' · ')}）` +
        `+ 契约层 ${nc} 条（基线 ${CONTRACT_BASELINE}， 五层规划）` +
        `+ SDK 服务分支 ${ns} 条（基线 ${SDK_BASELINE}， 起同进棘轮；规则 D 长期只降）` +
        `· 语法导出 ${gram.length} 条（基线 ${GRAMMAR_BASELINE}，不计债但计件）` +
        `· 模块级转发 ${moduleEntries.length} 条（基线 ${MODULE_REEXPORT_BASELINE}）` +
        `· HS-003 每条都有扩展层消费方（0 空转）· HS-004 胶水层重依赖默认关闭（${HEAVY_ARM.feature}）` +
        `· HS-005 活跃区无旧 core 名（扫 ${allRs.length} 个源码 / ${allManifests.length} 个 manifest）`,
    ),
  )
  return 0
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const arg = process.argv.find((a) => a.startsWith('--root='))
  const root = arg ? path.resolve(arg.slice('--root='.length)) : path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..')
  process.exit(run(root))
}
