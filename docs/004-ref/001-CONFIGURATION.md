---
lists: [plugin-configs=owner]
kind: ref
id: RE-001-CONFIGURATION
title: Symbio 配置参考
status: active
created: 2026-09-07
---

# Symbio 配置参考

> **文档类型：参考** — 配置文件结构与字段说明。

## 配置文件位置

**一个插件 = 一个目录**：配置是该目录下的 `PLUGIN.yml`，与该插件自己的数据 / 资源
同处一个目录，因此整个目录可以直接拷贝移植（机制见
[ADR 前端页面规范](../003-design/010-ADR前端页面规范.md "DE-010-ADR前端页面规范") §3 地址模型 / §8 一致性要求）。

| 文件 | 用途 |
|------|------|
| `~/.symbio/PLUGIN.yml` | 系统级插件（`home`）的配置——工作区与最近记录 |
| `~/.symbio/<插件>/PLUGIN.yml` | 各插件的配置（`agent` / `model` / `web` / `local` / `gateway` / `telegram` …） |
| `~/.symbio/<插件>/<id>/<主文件>` | 插件资源条目（`model/<id>/provider.json`、`mcp/<id>/server.json`、`skill/<id>/SKILL.md`…） |
| `~/.symbio/agent/<id>/` | agent 目录（`agent.json` 定义 + `state.json` + `conversation/`；由 `agent` 插件自管） |

`PLUGIN.yml` 是一个 YAML 映射，其中两个**身份字段**——`plugin_provider`（工厂 id）与
`plugin_name`（实例名，缺省 = 目录名）——**不参与配置反序列化**，由 `PluginDir` 读写时
自动剥离 / 补回。加载判据 = 文件存在 + 可解析 + `plugin_provider` 指向已注册的工厂。

**配置的地址**：`<根>/<插件>/PLUGIN.yml`（`ext = form`，`rw`，`schema` = 该插件自己的
`DetailDefinition`）。读写用的就是 `vdfs.read` / `vdfs.write` 动作——与任何其它资源同一条
链路，因此前端与 LLM 用同一种方式改配置。**没有第二条配置协议。**

---

## 系统根配置（`~/.symbio/PLUGIN.yml`）

`home` 的目录就是**系统根**，它不与业务插件并列——否则容器扫描插件根时会把它当
普通插件再构造一次，而那个 `home` 又会构造容器，自举成环。它的配置只有**应用级状态**：

```yaml
# ~/.symbio/PLUGIN.yml
plugin_provider: home
plugin_name: home
work:
 workdir: ~/.symbio
 recent_workspaces: []
```

**没有集中式配置**：不存在 `~/.symbio/config.yaml` 这类汇总文件，也没有
`plugins:`（插件挂载表）、`embedding:`、`logging:` 段。插件挂载由**扫描插件目录**
决定（容器不内置任何清单），嵌入服务与日志级别由代码默认值 / 环境变量决定。

### Worker 落点与容器资源

以下变量只由启动 worker 的宿主进程读取；会话 metadata 与模型可控字段不能选择落点。
默认 `SYMBIO_WORKER_MODE=host`。容器模式缺少 Docker、摘要镜像、构建标签、挂载或安全参数时
直接失败，不回退 host。

| 环境变量 | 默认值 | 含义 |
|---|---|---|
| `SYMBIO_WORKER_MODE` | `host` | `host` / `container` |
| `SYMBIO_WORKER_IMAGE` | 无 | 容器模式必填，形状为 `repository@sha256:<64 hex>`；镜像 OS 与宿主一致，`symbio.build-id` 必须等于宿主可执行文件 SHA-256 |
| `SYMBIO_DOCKER` | `docker` | 只接受 `docker` |
| `SYMBIO_WORKER_CPU` | `2` | CPU 上限，`(0, 256]` |
| `SYMBIO_WORKER_MEMORY` | `2g` | 内存与 swap 上限，正数加 `k` / `m` / `g` |
| `SYMBIO_WORKER_PIDS` | `128` | 正整数 PID 上限 |
| `SYMBIO_WORKER_TMPFS` | `64m` | `/tmp` tmpfs 容量，正数加 `k` / `m` / `g` |
| `SYMBIO_BROKER_MAX_STREAMS` | `32` | 单 worker 凭证代理并发流上限，`1..=256` |

容器使用 `network none`、只读根文件系统、非 root 用户、全 capability 丢弃、
`no-new-privileges`、Docker 默认 seccomp 与上述资源上限。 homedir 只挂载脱敏运行时投影；
实际会话目录和会话明确选择的 workdir 分别按原绝对路径挂载。workdir 不得覆盖 homedir、
智能体树、模型/MCP 目录，且其目录树内不得出现凭证文件或目录（如 `.env`、私钥与证书）。容器 UID/GID 取会话所有者，会话与
workdir 必须由当前非 root 用户所有并可写；rootless Docker 的 UID 映射与该契约不同，直接失败。
Docker 检查和容器清理均有 15 秒上限，清理失败会留下明确告警，不假装容器已删除。模型与
HTTP MCP 仅经 worker 内回环 shim 和宿主 broker 出口；stdio MCP 及没有受控出口的
`gateway` / `telegram` / `web` 插件在投影中明确停用。

---

## 资源与数据的落盘位置

**没有全局「存储后端」开关**：配置里不存在 `storage.backend` 之类的键，
也不存在一个统一的存储服务。落盘位置由「谁的数据」决定，各走各的：

| 数据 | 位置 | 由谁决定 |
|------|------|----------|
| **插件配置** | `<homedir>/<插件>/PLUGIN.yml`（系统级插件在 `<homedir>/PLUGIN.yml`） | 配置的**拥有者**自己读写（`PluginConfigFile`）；地址 `<根>/<插件>/PLUGIN.yml`，**没有第二条配置协议** |
| 插件资源（model / mcp / skill 等） | `<homedir>/<类别>/<id>/<主文件>` | 类别段名 = 插件名（如 `model/<id>/provider.json`、`mcp/<id>/server.json`、`skill/<id>/SKILL.md`）；由 `crates/symbio-providers/src/vdfs_service/` 的集中实现读写，**不可配置、无第二种后端** |
| 智能体与其消息 | 智能体自己的 store（`AgentStore`），不走插件资源的 `<类别>/<id>/<主文件>` 布局 | 是**单一具体类型**：智能体恒为磁盘 `<根>/<id>/{agent.json, messages.json}`；临时会话（无事实源的进程内驻留）已退场，不得以构造器回来。`store_kind` / sqlite / memory 后端选型**已删除**，边界说明见 `agent/store/mod.rs` 顶部「它不是什么」|
| Agent 目录 | agent 目录（工作区级 + 全局级双层，`AgentDirStore` 自管） | 工作区切换，不经 `vdfs_service` |
| 应用级状态 | `<homedir>/PLUGIN.yml` | homedir 由前端「系统目录」切换（`home/reload`） |

> 换 homedir 即换一切：`<homedir>` 由 `HomedirRegistry` 现取，资源类别根每次解析时
> 拼接，因此切换后无需重启即可读到新址的清单（内存镜像随之重建）。

---

## 插件配置

各插件的配置都在**自己目录**的 `PLUGIN.yml` 里；前端「设置」页（`<根>/plugin_manager`）会把
它们一并列出，但条目携带的是**各自的真实地址**——点开读写的还是拥有者那份文件，
设置页只是指路，不代理、不复制。

下表是各插件的配置地址与主要键。**默认值以代码为准**：字段定义由配置的拥有者产出，
默认值从该插件自己的 `Default` 读出，因此面板显示值与实际行为同源。

<!-- list:plugin-configs owner -->

| 插件 | 配置地址 | 主要键 |
|---|---|---|
| `home` | `<根>/PLUGIN.yml` | `work.workdir` / `work.recent_workspaces` |
| `agent` | `<根>/agent/PLUGIN.yml` | `max_messages` / `context_messages` / `prune_tool_history` / `memory_max_bytes` / `memory_inject_max_bytes` / `opening_enabled` / `progress_enabled` / `progress_interval_ms` / `progress_min_rounds` / `progress_max_per_turn` / `progress_lease_ms` / `progress_max_attempts` / `supplements_enabled` / `supplements_max_per_drain` / `presentation_tree` / `resource_tree_enabled` / `default_system_prompt`；字段全表见 `agent/config.rs::AgentConfig`，覆盖性由单测 `config_definition_covers_every_agent_config_field` 守着（少一个字段 = 后端存在、产品里开不了）。**能力开关不在这里**：`classify_enabled` / `compose_enabled` / `conation_enabled` / `skill_compile_enabled` / `readyset_cap` 归各自能力包，本行不再列它们。智能体存储**无选型项**——已收为单一具体类型；上下文压缩的入口与配置都不在会话侧（`symbio-plugin-compact` 两行债） |
| `memory` | `<根>/memory/PLUGIN.yml` | `agent_enabled` / `memory_max_bytes` / `memory_inject_max_bytes`（智能体作用域）+ `workspace_enabled` / `workspace_max_bytes` / `workspace_inject_max_bytes`（工作区作用域）+ `agent_enabled` / `agent_max_bytes` / `agent_inject_max_bytes`（智能体作用域）；字段全表见 `memory/config.rs::MemoryConfig` |
| `setting` | `<根>/setting/PLUGIN.yml` | `agents_file_name`（两级指令文件名，默认 `AGENTS.md`；工作区级存在即覆盖智能体级） / `display_name` / `description` / `reply_language` / `verbosity`（字段全表见 `setting/config.rs::SettingConfig`） |
| `web` | `<根>/web/PLUGIN.yml` | `web_timeout` / `tavily_api_key` / `serper_api_key` / `search_api_base`（**空 = 各供应商官方端点**）/ `http_allowed_domains`（**空列表按缺省 `*` 处理**；字段全表见 `web/web_config.rs::WebConfig`）。曾登记的 `web_enabled` 是**无读者的死键**（③改判不做：开关语义由 `plugin_enabled` 承担），已从注册面移除 |
| `local` | `<根>/local/PLUGIN.yml` | `shell_timeout`（默认 60 秒）/ `autonomy`（readonly\|supervised\|full，默认 supervised）/ `workspace_only`（默认 true）/ `allowed_commands`（**空 = 不限制命令种类，但审批仍生效**）/ `forbidden_paths` / `allowed_roots` / `max_actions_per_hour`（**0 = 不限流**）/ `require_approval_for_medium_risk`（默认 true）/ `block_high_risk_commands`（默认 false）（字段全表见 `local/local_config.rs::LocalConfig`） |
| `gateway` | `<根>/gateway/PLUGIN.yml` | 见下 |
| `telegram` | `<根>/telegram/PLUGIN.yml` | 见下 |
| `model` | `<根>/model/PLUGIN.yml` | `default_provider_id`（仅 model owner 内部使用的默认条目键，不出插件；公共选择与会话字段为 `model_adr`。每个 Provider 的明细是资源，见下） |
| `mcp` | 无配置文档 | 配置就是它的资源树（`<根>/mcp/<id>`） |
| `classify` | `<根>/classify/PLUGIN.yml` | `classify_enabled` / `rule_shortcut` / `model_adr` / `system_prompt`（字段全表见 `classify/config.rs::ClassifyConfig`） |
| `compose` | `<根>/compose/PLUGIN.yml` | `compose_enabled` / `model_adr` / `instruction`（字段全表见 `compose/config.rs::ComposeConfig`） |
| `skill` | `<根>/skill/PLUGIN.yml` | `skill_compile_enabled`（字段全表见 `skill/types.rs::SkillConfig`） |
| `conation` | `<根>/conation/PLUGIN.yml` | `conation_enabled`（字段全表见 `conation/config.rs::ConationConfig`） |
| `task` | `<根>/task/PLUGIN.yml` | `readyset_cap`（字段全表见 `task/config.rs::TaskConfig`） |

`local` 缺省采用监督姿态：中风险命令需要批准，高风险命令默认仍提供一次性审批机会，
`workspace_only=true` 同时约束文件操作与 shell 命令中的工作区外路径。`autonomy=full`
是显式开发者选择，只关闭本地监督审批，不关闭平台审批、路径守卫或 VDFS 访问控制。
普通插件配置正文仅可信 Manager 可读写；Model 可查看不含正文的节点元数据。HTTP 外部 Model 还受独立的公开聊天白名单约束：只允许会话域 VDFS 读/监听动作、收件箱文本写入、`vdfs.root` 与 `event_bus/subscribe`；其余管理、内部、命令和资源写路由在 Gateway 入口拒绝。

> **对话面两个插件的 `model_adr` 填的是模型配置条目的完整地址**（`vap://model/<名>`），不是模型名或裸 id——
> **温度是条目的参数**（`provider.json`），因此它们各自不需要 `temperature` 键：换条目就是换温度。
> 键缺席（或为空串）⇒ 落回**会话选定的**模型；填了一个取不到的地址同样落回会话选定值
> （**降级而不失效**，但 typo 无错误信号，只有 `plugin_debug!` 留痕）。

### Model 插件

跨条目状态只有默认指向，写在自己的 `PLUGIN.yml`：

```yaml
# ~/.symbio/model/PLUGIN.yml
plugin_provider: model
plugin_name: model
default_provider_id: openai_main
```

每个 Provider 是一份**自己的**资源，落 `<根>/model/<id>/provider.json`：

```json
// ~/.symbio/model/openai_main/provider.json
{
 "id": "openai_main",
 "name": "OpenAI 主账号",
 "provider": "openai",
 "api_base": "https://api.openai.com/v1",
 "api_key": "sk-...",
 "model": "gpt-4o",
 "api_protocol": "openai_responses",
 "temperature": 0.7,
 "rate_limit_ms": 1000,
 "enabled": true
}
```

| 字段 | 类型 | 必填 | 说明 |
|------|------|------|------|
| `id` | String | ✅ | 条目 id（= 目录名；缺省由地址末段补全） |
| `name` | String | ❌ | 展示名（缺省 `Default`，空串回落目录名） |
| `provider` | String | ✅ | 供应商标识（`openai` / `anthropic` / `ollama` …） |
| `api_base` | String | ✅ | API 端点 |
| `api_key` | String | ❌ | API 密钥 |
| `model` | String | ✅ | 模型名称 |
| `api_protocol` | String | ❌ | `openai_chat` / `openai_responses` / `anthropic_messages` / `gemini_api`（缺省 `openai_responses`） |
| `temperature` / `max_tokens` | Float / Int | ❌ | 采样温度 / 最大输出 token 数。`max_tokens` 缺省 = 不限制（请求里省略该字段，由供应商默认决定）；Anthropic Messages 必填，缺省回落 8192 |
| `rate_limit_ms` | Int | ❌ | 两次模型请求的最小间隔（毫秒）；不足则等待到可发送时刻再调用，0 = 不限制 |
| `enabled` | Bool | ❌ | 是否可被选为活动 Provider（缺省 `true`） |

其余字段（`max_context_tokens` / `reserved_tokens` / `timeout_secs` /
`store` / `reasoning`）全表见 `model/model_providers.rs::ModelProviderConfig`。
系统提示词**不在模型配置里**——它由智能体配置持有（见 agent 插件）。

### Agent 插件（智能体）

智能体的配置分两处，**不在同一个文件**：

| 位置 | 装什么 | 谁改 |
|------|--------|------|
| `<根>/agent/PLUGIN.yml` | 会话基底的旋钮（消息数 / 上下文 / 汇报 / 建树 / 资源树可见 / **默认系统提示词**） | 前端设置页 |
| `<根>/agent/<id>/agent.json` 的 `metadata` | **每个智能体自己**的 `title`、`system_prompt` 与 `system_prompt_override` | 定义页 `<根>/agent/<id>/definition` |

系统提示词是**智能体自己的**：一个智能体一段，开轮时作为一段注册进系统提示词。
但插件本身也有一份**默认系统提示词**（`default_system_prompt`，缺省空 = 无兜底），
它是显式关覆盖的智能体的兜底人格。两者由智能体级的开关 `system_prompt_override`
裁决，开轮装配点见 `plugin/round.rs`。该开关在 metadata 里是**三态**：

- 开关**开**（`true`）⇒ 用智能体自己的 `metadata.system_prompt`（可写任意内容，含空串 = 显式不注入）；
- 开关**显式关**（`false`）⇒ 回落插件级 `default_system_prompt`（空 = 无兜底，不注入）；
- 开关**缺席**（存量定义里根本没这一键）⇒ 向后兼容分支：用智能体自己的提示词，**不**回落默认（否则所有没写过开关的存量定义都会突然换人格）。

两者都空 ⇒ 不注入（与引入默认提示词之前逐字一致）。开关之所以是**开关**而不是
「留空即用默认」：留空与「用默认」在表单上是同一个值，用户无法表达「这个智能体
不要任何 persona」；开关把两种意图分开。表单里「关」会显式写入 `false`，与
「从没写过」是两件事——装配读侧因此必须区分键的缺席与显式假。

定义页的「系统提示词」那一格挂 `visible_when`（开关开时才渲染），且**不参与保存**
——因此写侧按「键缺席 = 不动那一格」处理，关一次开关不会抹掉已写的提示词。

`resource_tree_enabled`（缺省 `false`）控制开轮时是否把 `vap://` 下挂的**系统资源树**
（两层：根下各目录 + 各目录里的条目）合并进系统提示词，智能体据此用
`vdfs_list` / `vdfs_read` / `vdfs_write` 寻址系统资源，不必依赖专门的工具。
取不到根 / 列不出 ⇒ 不注入（降级，开轮不因一段可选提示词而失败）。

### MCP 插件

**本插件不设配置文档**——配置就是它的资源树：一个 server 一个目录，主文件
`server.json`（`<根>/mcp/<id>`）。

```json
// ~/.symbio/mcp/filesystem/server.json
{
 "type": "stdio",
 "command": "npx",
 "args": ["-y", "@modelcontextprotocol/server-filesystem", "/path"]
}
```

| 字段 | 类型 | 必填 | 说明 |
|------|------|------|------|
| `type` | String | ✅ | `stdio` / `http`（默认 `stdio`） |
| `command` | String | stdio 时 | 可执行文件 |
| `args` | List[String] | ❌ | 命令行参数 |
| `env` | Map[String,String] | ❌ | stdio 环境变量 |
| `url` | String | http 时 | 端点 |
| `enabled` | Bool | ❌ | 运行时是否启用（激活标记） |

### Telegram 插件

```yaml
# ~/.symbio/telegram/PLUGIN.yml
plugin_provider: telegram
bot_token: "123456:ABC-DEF..."
chat_id: ""
api_base: "https://api.telegram.org"
poll_enabled: true
allowed_users: [123456789]
update_offset: 0
```

| 键 | 类型 | 默认值 | 说明 |
|----|------|--------|------|
| `bot_token` | String | 空 | BotFather 下发的令牌 |
| `chat_id` | String | 空 | 默认会话（留空 = 由用户消息决定） |
| `api_base` | String | `https://api.telegram.org` | Bot API 上游基址（自建 / 代理端点填这里；尾随 `/` 会被剥掉） |
| `poll_enabled` | Bool | `true` | 是否轮询接收更新 |
| `allowed_users` | List[Int] | `[]` | 允许使用的 Telegram 用户 ID（空 = 不限制） |
| `update_offset` | Int | `0` | `getUpdates` 游标（已确认到的 `update_id + 1`）；轮询自动推进并落盘，重启后不重复处理历史更新。改小 = 主动重放 |

> `chat_id` 的自动捕获（首条用户消息的 chat）与 `update_offset` 同属**运行态事实**，
> 但 owner 只有这一个文件：两处落盘就会有两处真相。设置页保存整份配置，因此游标
> 也在表单里可见可改。

> `allowed_users` 的落盘形态是**数字数组**，而配置文件的 `list` 控件提交的是
> **每行一项的字符串数组**——两者都是「用户 ID 列表」，转换在插件边界完成
> （宽松反序列化），磁盘形态不受前端控件形态影响。

### Gateway 插件

```yaml
# ~/.symbio/gateway/PLUGIN.yml
plugin_provider: gateway
inbound_enabled: false
inbound_protocol: native
inbound_bind: 127.0.0.1
inbound_port: 9231
inbound_token: ""
inbound_readonly: false
inbound_max_connections: 64
```

扁平键配置，**整体读写于插件自己的文件**（前端「设置」页点开 `<根>/gateway/PLUGIN.yml`
就是这份表单；`vdfs.write` 动作是整体替换，与其它资源同一条链路）：

| 键 | 默认值 | 说明 |
|----|--------|------|
| `inbound_enabled` | `false` | 是否启动 HTTP/WS 入站服务（默认不监听端口） |
| `inbound_protocol` | `native` | `native`（不监听）或 `http`（监听端口） |
| `inbound_bind` | `127.0.0.1` | 监听地址 |
| `inbound_port` | `9231` | 监听端口 |
| `inbound_token` | 空 | Bearer 令牌；**为空仅允许回环地址**，非回环监听必须设置 |
| `inbound_readonly` | `false` | 只读模式：仅放行查询类路径（白名单见 `symbio-http/src/ingress_policy.rs::is_readonly_allowed`） |
| `inbound_max_connections` | `64` | 同时存活的连接上限（HTTP 一次调用占一个、WS 一条连接活到关闭）；到顶后新连接在内核队列等待（背压），不报错 |

> 出站配置（前端连向何处）不在这里——连接目标由前端"系统目录"切换器统一管理（localStorage 为权威），经 `initGatewayTransport` 决定同源 / 远端 HTTP 出站。
>
> 只读白名单是独立第二层限制：精确放行 `vdfs.root`、`vdfs.list`、`vdfs.tree`、`vdfs.stat`、`vdfs.read`、`vdfs.search` 动作；`vdfs.watch` / `vdfs.unwatch`、SSE 与所有写操作拒绝。**白名单与可达面必须一致**：home 的四条路由不被只读白名单放行；可信 Manager 在非只读模式下可经网关访问，外部 Model 则由公开聊天白名单拒绝。设计定位是**兜底而非完整安全边界**：即便令牌泄露到可信内网，也只能读取而无法触发写操作与命令执行。
>
> **外部 Model 公开聊天面**始终生效，与只读模式叠加：允许 `vdfs.root`、`event_bus/subscribe`，以及**声明域内**（`metadata.agent_adr`，无默认值）的 `vdfs.list|tree|stat|read|search|watch|unwatch` 与只读动作 `agent.stats|agent.changes`；`vdfs.write` 仅允许文本写入精确的 `<agent_adr>/inbox`。`agent/*`、`hook/*`、`telegram/*`、`home/*`、`sandbox/*`、`plugin_manager/*`、`local/*` 与 `vdfs.delete|mkdir|edit` 及一切实现方自持动作均拒绝。地址先做共享 VDFS 词法归一化，拒绝父穿越、绝对路径、Windows 尾点/尾空格和 NTFS 备用数据流（`message/<虚拟节点 ID>` 的身份冒号除外）。**`agent_adr` 是可见范围的唯一来源**：读 / 写 / 订阅三类动作都必须声明，未声明即拒——不存在任何「默认域」，那等于拿部署拓扑当授权依据。**实时订阅按地址投递**：订阅地址是通用地址语法（`<根>/agent` 是智能体列表、`<根>/model` 是模型列表），随 WS 首帧 `metadata.scope`（字符串或数组）或 SSE 的 `?agent_adr=` 声明，缺省取声明的 `agent_adr`；每个订阅地址都必须落在可见范围内。Model metadata 只保留 `path`、`action`、`trace_id`、校验后的 `agent_adr` 与 `scope`，来源主体固定为 `person/gateway`，其余客户端字段全部剥离。这是地址范围隔离，不是用户级 ACL。
>
> **配置文件本身不在白名单内**：`vdfs.read` 只要地址落在任一插件的 `PLUGIN.yml` 或 `plugin_manager/<插件名>` 配置别名上就一律拒绝（`reads_config_document`）——配置可能含凭据（网关访问令牌、搜索服务 API Key），放行等于只读模式下就能把它们读走。判定先做共享 VDFS 词法归一化，`PLUGIN.yml/.`、反斜杠和重复分隔符与规范地址同禁；Windows 的 NTFS 备用数据流别名（如 `PLUGIN.yml::$DATA`）也在文件 I/O 前拒绝，`canonicalize` 会隐藏流名，不能作为唯一判据；虚拟根名运行期取自 `vdfs.root`，不写字面量。模型 `provider.json` 的 `api_key` 由 provider 在通用 `read` 出口投影为空，HTTP 层不维护资源类型表；插件配置目录与运行期数据目录另由宿主注入物理层保护，绝对路径直读不能绕过该投影。网关自身的 `gateway/*` 接口也恒走 native（前端不经 HTTP 访问本插件）。

---

## 环境变量

| 变量 | 用途 | 示例 |
|------|------|------|
| `RUST_LOG` | Rust 日志级别（`symbio_platform::sdk::logger` 读取） | `debug`, `symbio=trace` |
| `VITE_LOG_LEVEL` | 前端日志级别（`packages/ui/src/utils/logger.ts` 读取） | `debug`, `info` |

> 工作区路径**不是**环境变量：它由前端「系统目录」切换器决定，落在
> `<homedir>/PLUGIN.yml` 的 `work.workdir`。API Key 也不是环境变量——它属于**资源**，
> 在模型条目自己的 `provider.json` 里。

---

## 配置热加载

部分配置支持热加载 (无需重启)：

| 配置 | 热加载方式 |
|------|-----------|
| 插件配置（`PLUGIN.yml`） | 一次 `vdfs.write` 动作 → `PluginConfigFile::apply` = **校验 → 原子落自己的文件 → 发布内存 → 广播**；落盘失败时内存与事件均不变。订阅方（前端 / LLM）随事件收敛；需要副作用的插件（如网关重建监听）在自己的 `write` 返回后执行 |
| 插件集合 | 容器**不缓存**子插件清单——每次现取（`children_of`），因此新增 / 移除插件目录即时可见 |
| 资源条目 | 走 VDFS 的 `watch` / `unwatch` 事件，前端按路径防抖刷新（**禁止轮询**） |

---

## 配置验证

启动时验证：

1. **必填字段**：缺失则启动失败
2. **插件注册**：`plugin_provider` 必须在 `ObjectCreatorRegistry` 中存在
3. **路径合法性**：`workdir` 必须存在且可写

---

> **维护原则**：新增配置项必须在此文档登记，包括类型、默认值、验证规则。
