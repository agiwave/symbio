---
kind: ref
id: RE-003-ROUTES
title: Symbio 路由参考
status: active
created: 2026-09-07
lists: [route-contracts=owner]
---

# Symbio 路由参考

> **文档类型：参考（手写）** — 本文是路由的**机制叙述 + 契约表**。
>
> - **地址与一句话职责的唯一表是 [RE-006 §2.3](006-当前事实表.md "RE-006-当前事实表")**（从插件 `route` 的 `match` 分支提取，改代码即变）——本文不列第二张地址表；它只收**对外可见**路由（模块内部实现细节不在全局文档描述）。
> - **契约表**（下文）：只放只有人知道的事——调用方 / 返回类型 / 备注，以地址为**键**。键必须是 §2.3 里的静态路由（多一个键判红，见 `scripts/facts.test.mjs`）；可以缺（新路由还没人写契约行）。
> - 改契约只改本文这张表；改地址 = 改代码（`route` 加 `match` 分支 + 分支上一句职责注释）。
> - 「仓内无调用方」的口径 = `plugin-entry-audit` 路由表的 `refs=0`（只统计仓内）。一条路由**是否对外看调用方事实**：前端 / 外部客户端真实消费才进本表——仅被 CLI 运维与 e2e 调用的运维动词（如 telegram 六条）是模块内部面，不进全局文档。

## 路由契约表

<!-- list:route-contracts owner -->

| 地址 | 调用方 | 返回类型 | 备注 |
|---|---|---|---|
| `event_bus/subscribe` | 前端实时面 / CLI | 帧订阅连接 | 收 `kind = "vdfs"` 频道；作用域随连接声明（载荷 `scopes`），订阅即投递 |
| `home/get_homedir` | 前端（`services/home.ts`） | `home_get_homedir::Response` | 只读；可信 Manager 经 gateway 可达，外部 Model 在入口拒绝 |
| `home/get_workspace` | 前端（`services/home.ts`） | `home_get_workspace::Response` | 只读；读 home 自己的 `work.workdir` 配置段；可信 Manager 经 gateway 可达，外部 Model 在入口拒绝 |
| `home/reload` | 前端（`services/home.ts`） | `home_reload::Response` | 写操作；切换 homedir（可选）并重建全部子插件 |
| `home/set_workspace` | 前端（`services/home.ts`） | `home_set_workspace::Response` | 写操作；写入 home 自己的 `work.workdir` 与最近使用列表 |

> 运行期动态分发的地址（`local/<工具短名>` / `web/<工具短名>` / **资源地址本身** `vap://…` / 容器挂载名）没有可静态枚举的 `match` 分支，不在本表——各插件节有说明；动作闭集见 [RE-006 §2.2](006-当前事实表.md "RE-006-当前事实表")。

## 资源动作契约

对资源 adr 发动作的控制动词，契约住在动作/请求模块，调用方只需持有完整地址：

| 动作 | 落点地址 | 载荷 | 返回 | 备注 |
|---|---|---|---|---|
| `agent.stats` | `<agent_adr>` | `{principal?}`（读侧闸声明） | `AgentStats` | 只读读数，不得另写统计口径（[DE-016](../003-design/016-工程落地与验证.md "DE-016-工程落地与验证") §4） |
| `agent.changes` | `<agent_adr>` | `{principal?}` | `AgentChanges` | 只读读数：`artifact.added` 的投影 |
| `sandbox.grant` | `<sandbox_adr>` | `{sandbox_adr, tool, risk}` | `{profile_id, grants}` | 策略与持久化归 sandbox，执行仍须经平台审批闸门 |
| `sandbox.grants` | `<sandbox_adr>` | `{sandbox_adr}` | `{profile_id, grants}` | 读当前持久化授权；不接受 Model 身份 |
| `sandbox.revoke` | `<sandbox_adr>` | `{sandbox_adr, tool}` | `{profile_id, grants}` | 仅管理面可调用 |

## 路由语法

```
{container}/{plugin}/{path}
```

- `{container}` - 容器插件 (如 `worker`)
- `{plugin}` - 目标插件 (如 `home` / `event_bus`)
- `{path}` - 该插件自己终结的相对路径（控制面动词）

> `worker` 前缀可省略也可显式写出：`home/get_homedir` 与 `worker/home/get_homedir` 等价
> （前者由 home 兜底转发给 worker）。
>
> **资源动作不走这条语法**：资源调用的 route 就是**地址本身**（`vap://agent/<名>/…`）+
> `metadata.action`——地址直接是分发键（首段找子插件、剩余段是相对路径），动作标识不占
> 路径段。配置就是资源树里的一个文档
> （`<根>/<插件>/PLUGIN.yml`），不是路由；本文件的 `{plugin}/*` 只剩控制面静态路由。

### 配置管理（**没有配置路由**）

配置就是一个**普通的可寻址文档**：`<插件目录>/PLUGIN.yml`，对外地址`<根>/<插件>/PLUGIN.yml`（`ext = form`）。读写用的就是 `vdfs.read` / `vdfs.write` 动作——与其它资源同一条链路、同一套寻址；但配置写入只接受可信宿主注入的 `VdfsCaller::Manager`，Model 与缺失调用身份的请求一律拒绝。定义与校验归**配置的拥有者**，默认值从它自己的 `Default` 读出（见 [DE-010](../003-design/010-ADR前端页面规范.md) §3 地址模型）。

`<根>/plugin_manager/<插件名>` 是配置管理视图的**寻址别名**，不是第二条路由协议：
读取与写入均转发到该插件的 `PLUGIN.yml`，读取额外叠加只用于呈现的装配态投影键。该别名
与真实配置文档适用同一凭据边界；入站只读模式对二者都拒绝读取。

### 资源（VDFS）

> **节点可自述契约**：`VdfsNode.schema` 只有一个键，呈现定义与契约分区共存；契约住在 `schema.contract`，是**节点自身 schema 的三个投影**——`own`（节点自身的可写属性，`kind` 的 enum 住在这里）、`body`（正文结构，对应 `r` / `w` 位）与 `children`（本目录接受哪些子节点，对应 `l` 位）。`body` 与 `children` 在逻辑上都是 `own` 的属性；分面声明是为了不重复机制的公共字段（`name` / `access` / `size` …）、让各面被各自的消费者按需取用，以及保住 `$ref` 的粒度。契约从属于能力、不是能力的来源：机制不从契约推断访问位。某一面可以是 `{"$ref": "<地址>", "bytes": N}`，正文住在一个可 `vdfs_read` 的节点里（约定段名 `_schema`，`hidden`，内核常量 `NODE_SCHEMA_DOC_SEG`），高频写入点因此不必每次读节点都重复付正文的上下文费。模型的读工具只有一个 `vdfs_read`：三个面 `node` / `children` / `body` 一次给齐，`children` 每项回显 `access`（能力位）、`description`（一行）与 `contract` 面名（标题与路径段不同时另带 `title`），契约全文在 `node.schema.contract`。详见 [crates/symbio-plugin-vdfs/README](../../crates/symbio-plugin-vdfs/README.md)。

资源型插件**不提供任何资源类私有路由**：资源就是完整 adr（`vap://<插件名>/…`），对地址发动作即可。**动作闭集见 [RE-006 §2.2](006-当前事实表.md "RE-006-当前事实表")**（契约住 `crates/symbio-platform/src/contract/` 的各动作模块，`ACTION_KEY` 是唯一标识）——本文不抄那份清单。每个挂载点由对应插件**在自己的 `route` 上应答动作**来提供，落盘经 `crates/symbio-providers/src/vdfs_service/`（见 [DE-010](../003-design/010-ADR前端页面规范.md "DE-010-ADR前端页面规范") §2 分层与落点 / §8 一致性要求）。

---

## Home 插件（根容器）

根插件，自身终结以下路径；其余路径按首段剥离后转发给 `worker`（Composite），未命中的一律兜底转发给 `worker`（源码：`crates/symbio-plugin-home/src/plugin.rs` 的 `route`）。四条静态路由（`home/get_homedir` / `home/get_workspace` / `home/reload` / `home/set_workspace`）的契约见上表。

> **这四条路由全部以 `home/` 开头**（`home` 是系统根、前缀即目录名）：工作区切换与 homedir 管理是同一份 home 自有状态（`PLUGIN.yml` 的 `work` / `homedir` 配置段），故同一条命名空间。它与 `memory` 插件的记忆挂载点（`<根>/memory`）互不相干；`memory` 插件的 `route` 恒 `NotFound`，故不冲突。

---

## Agent 插件

**本插件无对外只读静态路由**：`agent/stats` 与 `agent/changes` 已搬成智能体地址上的动作 `action(<agent_adr>, "agent.stats" | "agent.changes")`（契约见 `crates/symbio-plugin-agent/src/plugin/actions.rs`，前端 `services/agentChanges.ts` 经 `callAction` 取用；读数由状态页节点直接读出）——调用方只需持有完整 `agent_adr`，不必知道读数由哪个插件提供。**智能体编排同样没有私有路由**：发言、恢复、中止全部落在智能体自己的地址上。

> **智能体级操作已并入 VDFS（专用路由不再存在）**：列智能体清单 · 读整份转写 · 新建智能体（id 由后端生成）· 新建 / 打开**具名**智能体（id 由调用方给）· 删除智能体 · 改 metadata / 标题 ·改写某条消息 · 删该条及其后 · 列待消费的用户消息（收件箱） · **发一条用户消息 / 取消一条排队中的消息** ·清空待消费队列 · **中止进行中的一轮** · **恢复（审批 / 回填答案 / 重试）**——地址清单与各自职责见 [RE-006 §2.3](006-当前事实表.md "RE-006-当前事实表") 与 [DE-109](../../crates/symbio-plugin-agent/src/docs/109-vdfs-agent-messages.md "DE-109-vdfs-agent-messages")。
>
> **一条用户消息只有一个入口**：往收件箱写一条（不再有「发消息」专用路由），因此子智能体空间这类**没有调用方**的智能体也能被驱动——写它的收件箱即可。新增消息触发一整轮编排（在空间空闲时由空间自己消费）；而**改写与删除**是普通的 VDFS节点操作——判据是「触发不触发编排」，不是「碰不碰消息」。
>
> **运转选项（provider / mode / risk）不在写入面上**：它们的唯一 owner 是智能体 metadata（对 `<根>/agent/<id>` 发 `vdfs.write` 动作、`create: true` upsert），消费链的回退顺序是「调用级 → 智能体 metadata → 默认值」（[DE-012](../003-design/012-智能体输入与地址.md "DE-012-智能体输入与地址")）。恢复的 `mode` / `risk_level` 是这一格的仅有的两个**调用级**字段——恢复本就是「用当时的选项把当时那一轮做完」，与消息写入不是同一层级。
>
> `stats` 的读数只能调已有的投影、不得另写一份统计口径
> （[DE-016](../003-design/016-工程落地与验证.md "DE-016-工程落地与验证") §4 的复算判据）；实现见 [`crates/symbio-plugin-agent/src/stats.rs`](../../crates/symbio-plugin-agent/src/stats.rs)。
> `changes` 同理：只调 core 的 `workdir_changes`，不在出口再判「哪些工具算写」——
> 实现见 [`crates/symbio-plugin-agent/src/changes.rs`](../../crates/symbio-plugin-agent/src/changes.rs)。
>
> 读侧闸（[DE-001](../003-design/001-核心架构.md "DE-001-核心架构") §7）：**不声明 `principal` = 本机默认读数**；声明了才按 `can_see` 判可见域（`thread_private` 缺省，C10）——属主全量、**非属主读数为空**（含矩阵内主体；`has_wal` 仍为真，于是「有源但不给你看」与「没有源」可分辨）。载荷只回答「我是谁」，不接受声明「能看到什么」——那等于给自己授权。可见域**只判一次**：四列、不变量、声誉、就绪集与转写列共用同一个答案，读不出时声誉是**整列**`{}`（不是零值条目）——全有全无，免得「没人立过约」与「不给你看」同形；就绪集与转写列跟四列同形（空切片 ⇒ `{ready: []}` / `{entries: []}`）——「没有就绪任务 / 没有对话」与「不给你看」由 `has_wal` 与列的上下游分辨。

### 聊天流程

```
1. 对 `<根>/agent/<id>` 发 `message.post`（`{text}`）→ 入队（受理即返回，回执 `{id}`）
2. 空间空闲时自行消费该条，由宿主执行体（`symbio-providers/src/orchestrator`）驱动该轮
3. 下行：event_bus/subscribe（作用域 = `<根>/agent`）收 vdfs 频道
 帧类型:
 - 智能体节点 <…>/agent/<id>：全量节点视图（status 离开 working = 本轮结束）
 - 消息节点 <…>/message/<mid>：delta 追加 / content 替换 / status = removed
```

---

> **轮驱动没有独立插件/路由**：`symbio-providers/src/orchestrator` 是装配层持有的
> `DriveRunner`，宿主按 `drive` 族取用；不再存在 `loop/<aid>` 的 `run_turn` 地址。

---

## Classify 插件（对话面：判决）


---

## Compose 插件（对话面：措辞）


---

## Model 插件

**无对外路由**：模型往返由环按端口名 `model` 取到本插件注册的 `PortProvider`，执行体在插件内部完成一次往返；配置读写全在 VDFS 上（`<根>/model/<id>` 与 `<根>/model/PLUGIN.yml`）。Provider 的写入、删除与节点动作只接受可信 Manager；通用 `read` 将 `api_key` 置空并移除 `api_base` 的 userinfo、查询串与 fragment，提交未变化的脱敏端点时保留原端点凭据。路由面是本插件的**内部实现细节**，不在全局文档描述——机制见[本插件的 README](../../crates/symbio-plugin-model/README.md "crates/symbio-plugin-model/README")。

### 支持的协议

| protocol_id | 提供商 | API 端点 |
|------|------|------|
| `openai_chat` | OpenAI | `/v1/chat/completions` |
| `openai_responses` | OpenAI | `/v1/responses` |
| `anthropic_messages` | Anthropic | `/v1/messages` |
| `gemini_api` | Google | `generateContent` |

> 协议适配内化于 `crates/symbio-plugin-model/src/protocols/`，机制见 `crates/symbio-plugin-model/README.md`；各协议共用端口契约，差异留在适配器内。

---

## Local 插件

> **工具不经路由**：工具只在 `traverse("available_tools")` 时注册成能力，执行走 `port.tool` 契约；按工具名 `route` 一律 `NotFound`。成员清单与风险等级见 [RE-006 §2.1](006-当前事实表.md "RE-006-当前事实表")（工具面），本文不列第二遍。`shell` 族工具名按操作系统取（Windows = `cmd`），静态抽取只见占位名。

> **文件编辑类原生工具归 VDFS 物理层**，由 `vdfs` 插件以`vdfs_read` / `vdfs_write` 等统一暴露，本插件不提供。需要用户动作的恢复机制只有审批卡（`needs_approval`）与子智能体冒泡（`needs_interaction`），与本插件无关。

### Shell 命令策略

工具调用先由 sandbox 档案求值，平台的 `GatedExecutor` 再强制消费审批结论。交互模式需用户
批准，自动模式返回 `PERMISSION_DENIED`；策略缺席时失败关闭。沙箱选择、阈值、动态规则与
永久授权的职责见 [DE-058-沙箱机制](../003-design/058-沙箱机制.md)。

---

## Task 插件

**VDFS 资源**：本插件挂载 `<根>/task/table`（智能体级任务清单），经通用 `vdfs_write` 交 JSON 清单声明，不注册专用 LLM 工具；同时贡献任务族的链接期扩展面——行为 `resource_write`（按写目标 `task/table` 过滤、本插件实现折叠）、就绪集上下文段、收束调度贡献、`task.overview` / `task.readyset` 报表。资源与它落的事实同属一个能力包，停用本插件即两者同时消失。资源与语义见 [RE-006](006-当前事实表.md "RE-006-当前事实表")。

---

## Web 插件

> **路由按工具名动态分发**：`web/<工具短名>`，与 LLM 工具同一份集合（同 `local`）。本插件只贡献 `web_search`；清单与语义见 [RE-006 §2.1](006-当前事实表.md "RE-006-当前事实表")。http/https 只读 GET 正文读取归 `vdfs` 的 `vdfs_read`（出站守卫与 `web_search` 共用 `symbio_providers::net`）。

---

## Sandbox 插件

**无对外静态路由**：授权控制（永久放行的授予 / 读数 / 撤销）已搬成**资源动作** `action(<sandbox_adr>, "sandbox.grant" | "sandbox.grants" | "sandbox.revoke")`（契约见「资源动作契约」节；`ACTION_KEY` 单一定义点在 [`crates/symbio-plugin-sandbox/src/plugin.rs`](../../crates/symbio-plugin-sandbox/src/plugin.rs)）——调用方只需持有沙箱档案的完整地址，不必知道控制由哪个插件提供。策略与持久化归 sandbox 拥有，执行仍须经平台审批闸门。

---

## Skill 插件

> 技能**不设执行入口**：没有 `skill.execute` 动作、没有按名路由、也不再注册模型工具。已安装技能经 `<根>/skill` 寻址（一个技能 = 一个目录，主文件 `SKILL.md`，条目内部可下钻），智能体用 `vdfs_read` 读 `SKILL.md` 原文。技能包的写入、删除、导入与导出只接受可信 Manager；普通读取与列举不随之收紧。

> 本插件**不设配置文档**（设置页那格只有技能编译开关）。配置真源见 `crates/symbio-plugin-skill/src/types.rs`。

### Skill 结构

```
skills/<name>/
├── SKILL.md # Skill 定义 (frontmatter + 说明)
└── ... # 附带资源
```

---

## MCP 插件

**本插件无自有路由，也不设配置文档**——配置就是它的资源树。Server 清单与详情不设私有路由：注册 / 列举 / 启停 / 连通性自检一律经 `<根>/mcp`（一个 server = 一个目录，主文件 `server.json`），「测试连接」是 `vdfs.test` 动作（载荷 `{ payload }`，形状由 provider 自持）。

### MCP 配置

```yaml
mcp_servers:
 my_server:
 transport: stdio # 或 http
 command: "npx"
 args: ["-y", "mcp-server"]
 # transport: http
 # url: "http://localhost:3000"
```

---

## Telegram 插件

> 本插件无对外静态路由。通道运维动词（send / set_chat_id / start_listener / …）是**模块内部面**：管理走配置表单（`PLUGIN.yml` 的 `chat_id` 等字段，经通用 `vdfs.read` / `vdfs.write` 动作），监听器的启停是运行态控制——外部 Model 在入口白名单被拒，前端零使用。

> 本插件挂载 `<根>/telegram`，内容就是一份配置文档 `<根>/telegram/PLUGIN.yml`（`ext = form`），读写走 `vdfs.read` / `vdfs.write` 动作。

---

## 入站网关端点

HTTP/WebSocket 入站网关（实现锚点见[入站网关专题设计](../../crates/symbio-plugin-gateway/src/docs/114-HTTP入站网关.md "DE-114-HTTP入站网关")），外部客户端与 route_v2 同构接入插件树。四类端点：`POST /api/v1/invoke`（对齐 `route_v2`）、`WS /api/v1/ws`（首帧即请求体，此后双向 `PluginFrame`）、`GET /api/v1/events`（SSE，`event_bus/subscribe` 的只读包装，信封原样、订阅地址随 `?agent_adr=` 声明）、`GET /api/v1/health`。

令牌只走 `Authorization: Bearer`；浏览器 WS 经 `Sec-WebSocket-Protocol: symbio.v1, bearer.<token>` 携带（握手只回选 `symbio.v1`）。查询串令牌不被接受。`POST /api/v1/invoke` 可带 `Idempotency-Key`：分派前登记，TTL 内重复回 409，失败释放（语义见 [入站网关专题设计](../../crates/symbio-plugin-gateway/src/docs/114-HTTP入站网关.md "DE-114-HTTP入站网关") §5.1.1）；SSE 在只读模式下拒绝（§5.5）。

### 作为插件的路由

挂载于 `worker`（Composite）之下，外部入站请求最终由 gateway 转发给父级 composite：本插件无对外静态路由（配置面就是 `<根>/gateway/PLUGIN.yml`，走 `vdfs` 动作读写）。

> 配置就是 `<根>/gateway/PLUGIN.yml`（扁平键 `inbound_*`）；写入走 `vdfs.write` 动作 →`PluginConfigFile::apply` 落盘后，本插件在自己的 `write` 里做副作用（**内部 stop + start 重建监听**）。本插件没有宿主进程内的前端消费面。
>
> 安全：有效令牌或同源证据赋予 Manager；其余请求为外部 Model，只允许公开聊天面（空地址 `vdfs.read`、事件订阅、智能体域 VDFS 读/监听动作和收件箱文本写入），并在分发前清洗 metadata。非回环地址需 `inbound_token` 鉴权（回环地址免鉴权）；`inbound_readonly` 开启后仅放行只读白名单（`vdfs.read` 动作；`gateway/*` 显式排除，且 `vdfs.read` 只要落在任何插件的 `PLUGIN.yml` 上就拒绝——配置可能含凭据），详见 [RE-001-CONFIGURATION](001-CONFIGURATION.md "RE-001-CONFIGURATION")。

---

## Plugin_manager 插件（插件管理）

**本插件无自有路由**。清单与取值都由 `<根>/plugin_manager` 上的 `vdfs.read` 动作承担。

它是本智能体**插件集合**的门面：清单 = **各插件交出来的配置条目 + 自有分区**（`appearance` / `about`）。前者由各插件在 `traverse` 里经 `capability_announce_configurable` 声明，容器用共享收集器收下并写回请求 ctx（见 [DE-010](../003-design/010-ADR前端页面规范.md "DE-010-ADR前端页面规范") §2 分层与落点）——因此**新增一个可配置插件不需要在本插件登记任何东西**；自有分区的数据在前端 store，`read` / `write` 对它们恒 `Forbidden`。

配置条目**不是第二种东西**：它就是那个插件的配置，入口挂在`<根>/plugin_manager/<插件名>`，读 / 写转发到容器根下的 `<插件名>/PLUGIN.yml`——同一份配置仍然只有一个**文件**、一份**定义**（拥有者给的那份）。

装配动作（启用 / 停用 / 卸载）与「添加插件」也走这里，但**动词在容器**：本插件只把`Action(enable|disable)`（插件名进载荷）、`Delete(<插件名>)`、根上的 `Write`（安装）转发回所在容器（见 `composite/vdfs.rs` 的「插件注册表」一节）。必需插件（构造者经`REQUIRED_PLUGINS` 声明）**不可删除，但可停用**；界面底座插件（`undisablable_plugins()`，来自各插件自报的 `undisablable`）连停用也拒绝——停掉它就没有界面再把它打开。

---

### 系统事件

> `pre_tool_use` · `post_tool_use` · `pre_file_write` · `post_file_write` · `pre_shell_execute` · `post_shell_execute` · `user_prompt_submit` · `agent_start` · `agent_end`

---

## Event Bus 插件

进程内事件总线：聚合各插件发出的帧并向订阅连接广播（连接级 SSE 风格推送）。两条静态路由（`subscribe` / `ping`）的契约见上表。

> `event_bus/publish` **不存在**：本插件是进程内帧广播（如 VDFS 变更、总线自身握手），发布方在进程内直接调用，不经路由。

---

## 退役路由索引

**只登记「路径 → 现在去哪」，不写过程叙述**（变更史与迁移审计只在 `git log`）：

> `{plugin}/config/get` · `{plugin}/config/set` · `{plugin}/config/schema` · `{plugin}/entities/*` · `model/chat` · `model/status` · `model/chat_sync` · `agent/list` · `get` · `upload` · `delete` · `preview` · `export` · `agent/append` · `agent/open` · `agent/update` · `agent/clear` · `agent/chat/send` · `agent/chat/abort` · `agent/chat/update_message` · `agent/chat/delete_message` · `agent/chat/clear_messages` · `agent/get_messages` · `agent/options/list` · `agent/stream` · `agent/heartbeat/trigger` · `agent/grant` · `event_bus/publish` · `gateway/status` · `loop/<aid>`（`run_turn` → 宿主执行体，无独立路由） · `agent/stats`（→ `action(<agent_adr>, "agent.stats")`）· `agent/changes`（→ `action(<agent_adr>, "agent.changes")`）· `sandbox/grant`（→ `action(<sandbox_adr>, "sandbox.grant")`）· `sandbox/grants`（→ `action(<sandbox_adr>, "sandbox.grants")`）· `sandbox/revoke`（→ `action(<sandbox_adr>, "sandbox.revoke")`）· `skill/execute`（→ 已移除：技能无执行入口，读它走 `vdfs.read(<skill 挂载面>/<名>/SKILL.md)`）

---

> **维护原则**：新增**对外**路由 = 在插件 `route` 加 `match` 分支 + 分支上一句职责注释（地址与职责自动进 [RE-006 §2.3](006-当前事实表.md "RE-006-当前事实表")），契约（调用方 / 返回类型 / 备注）来本文的契约表补一行；新增**资源动作** = 不加 `match` 分支，动作标识住动作/请求模块（`ACTION_KEY`），契约来本文「资源动作契约」节补一行；**模块内部的路由动词不进全局文档**——记载权归插件自己的模块文档；删除路由时**只把路径挪进 §退役路由索引**，不在此处写过程叙述。
