---
kind: design
id: DE-057-作用域VDFS存储机制
title: 作用域 VDFS 存储机制
status: active
created: 2026-11-20
impl: partial
deps: []
---

# 057 作用域 VDFS 存储机制

## 作用域 VDFS 视图

宿主在上下文中只提供**一个**作用域键：地址即身份，视图是该地址上的可寻址面。

| 键 | 值 | 含义 |
|---|---|---|
| `AGENT_KEY` | `AgentHome` | 本会话的地址 + 会话数据视图 + 工作区视图 |

- `AgentHome` 三面：`addr` 是**对外身份**（`<scheme>://<会话插件段>/<id>`），跨插件只经它寻址；`store` 是该地址树的根视图（记忆 / 存档 / 插件私有数据）；`work_store` 是 `work/` 段的视图（用户目录）。
- 实例 id、物理目录、会话视图、工作区视图都描述**同一件事**（这个会话在地址空间里的位置），因此只住这一个键：分成多个键会让插件各自拼路径、各自判「哪一份才是真的」。裸 ids 对插件不可见——要人，读地址段；要数据，读视图。
- 值是进程内对象，`WIRE = false`，不进入网络协议；插件只经 route + vdfs 动作读写，不自行 `Path::join` 物理路径。
- 视图是可选面。`None` 表示作用域不存在（没选会话 / 没选工作区），不是存储故障；插件必须区分「缺席」与「调用失败」。地址仍然成立：没有视图时按地址报「没有这一层」。
- 当前磁盘后端为 `ScopeDirVdfs`。绑定固定根，只接受相对地址，并继承容量、路径与符号链接检查。会话地址树由 `AgentHomeVdfs` 按**首段**分流：根 → 会话数据，`work/` → 工作区（缺席时该段 `NotFound`，其余照常）。
- `work/` 段与 `work_store` 共用**同一个**工作区视图实例：树内的段只做转发，不重复建第二个根（两份会各自持有物理根，改一处另一处看不见）。
- 会话开轮重挂工作区、**保留**上下文已有的地址与文档视图；`fork()` 继承扩展。子树读写子树自己的作用域——系统树与子树可以拥有同名相对文件，物理根把两者隔开。

## 地址由部署层生产，sdk 只读

地址里的插件段是**部署身份**（`PLUGIN_ID_AGENT`）：只有部署层认得它，机制层不认识（`V-003`：平台 sdk 模块不得依赖 deploy 模块）。

- 地址只在 `providers::agent::agent_adr` 一处拼装；`sdk` 侧只做两件事——把宿主给的地址装进 `AGENT_KEY`、按**形状**从地址里取段（方案前缀 + 插件段后的第一段），不比对段名。
- 入站请求的线路 `metadata` 只声明会话地址（`agent_adr`，`<方案>://agent/<名>`），展开成会话作用域是宿主边界的事（`adopt_inbound_agent`），不写在请求装配的内核里——那一层既不该认识会话键，也不该认识部署身份。
- id 与地址的**互转同住** `providers::agent`（`agent_adr` / `agent_id_of` / `validate_agent_id` / `validate_agent_adr`）。它不在平台的 `sdk::keys`：那一域收的是**语义通用**的键，「值类型是 `String`」不等于「每个插件都该认识这个名词」。线上只有地址；id 只在插件内部与存储目录名上存在，反向映射只供部署层落目录。
- 注入只有一条通道：`attach_scope_providers`（全量：地址 + 视图）、`attach_round_providers`（开轮：保留已有地址，只重挂工作区）、`attach_agent_identity`（只要身份：地址 + 空视图）。消费方不自己拼存储形态，否则形态各写一份必然漂移。

## 身份与存储分家

`AGENT_KEY` 里的地址是授权、归属、审批、选择、血缘与路由的身份来源。**系统层主体只有一种表达：地址**——显示名由协议的 `title` 承担，不存在需要另行拼接的「主体名」层；裸 id 只住认它是 id 的那一侧（`providers::agent` 的字段名与形状校验），跨插件不外露、不派生、不解段。本轮主体（`AGENT_PRINCIPAL`）与沙箱选择（`SANDBOX_KEY`）同样是**地址**：读方原样取用（比较、转发、下发），不自己拼、也不自己拆。

- 数据地址由逻辑路径与作用域视图决定，不把主体 id 拼进物理路径。
- VDFS 事实源不能被绝对路径、目录接口或错误消息绕开暴露。
- 前端、HTTP 与 metadata 的外部头键保持稳定；本页不新增第二种作用域键。
- shell、hook 的 cwd 是执行环境，不是普通数据存储。物理执行根只由宿主或 internal 受控提供。

## 三格是下限，不是余量

`AgentHome` 的三格各挡一条歧义，折掉任何一格都要在别处补一份同类知识（`CS-009` 的放宽理由）：

- `addr` 不能省：它是跨插件唯一的身份表达。没有它就只剩裸 id，而裸 id 一旦外露，消费方又会拿它拼路径——正是本轮拆掉的形状。
- `store` 与 `work_store` 不能合成一格：两者的**相对根不同**（会话数据根 / 工作区根），合起来就会逼读方自己认 `work/` 这段路径，把「段名」变成插件必须知道的事实（`AGENT_WORK_SEGMENT` 是该事实的唯一 owner，读方只认常量、不认字面量）。
- 也不能靠「取地址再问 provider」凑出来：那要求读方持有地址到视图的映射，等于把注入点复制到每个读者。

## 事实源边界

- `store` 是会话的数据目录视图，不是 WAL 或会话状态的事实源。
- 插件不得从中读取隐藏状态文件，拼接 WAL，调用 `open_readonly` 或直接打开 `EventWalStore`。
- 会话状态通过公开事实与查询接口读取；数据文件通过对应作用域的 VDFS 操作读取。
- 工具超限结果写入会话数据根下的 `tool_archives/`。无会话宿主态时降级到工作区视图；两者都没有则不存档，但仍返回受容量约束的结果。
- 取回只接受会话逻辑地址，不在模型、前端或错误文本中打印物理绝对路径。

## 使用边界

- 动态记忆三层物理文件名均为 `MEMORY.md`；挂载名分别为 `MEMORY.md`、`WORKSPACE.md`、
  `AGENT.md`。稳定指令与人格不属于 memory。
- 写权限不因知道路径而自动成立；仍受调用主体、作用域与实现方的安全检查约束。
- 存储失败不回退为另一作用域，除非调用协议明确声明了无会话降级。
- 视图切换不迁移旧数据，也不让旧视图与新视图同时写同一逻辑地址。

## 实现入口

- 会话键与值：`crates/symbio-platform/src/sdk/agent/mod.rs`（`AGENT_KEY` / `AgentHome` / `AGENT_WORK_SEGMENT`）。
- agent 域的身份面：`crates/symbio-providers/src/agent.rs`（`AGENT_ADR_FIELD` / `agent_adr` / `agent_id_of` / `validate_agent_adr` / `attach_agent_identity` / `adopt_inbound_agent`）。
- 存储注入口：`crates/symbio-providers/src/vdfs_service/scope.rs`（`attach_scope_providers` / `attach_round_providers`）。
- 磁盘实现：`crates/symbio-providers/src/vdfs_service/scope.rs`（`ScopeDirVdfs` / `AgentHomeVdfs`）。
- 会话开轮重挂：`crates/symbio-plugin-agent/src/plugin/round.rs`。
- 工具超限存档：`crates/symbio-plugin-tool/src/result_guard.rs`。
- memory 三层挂载：`crates/symbio-plugin-memory/src/plugin.rs`。
