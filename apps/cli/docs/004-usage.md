---
kind: guide
id: GU-004-usage
title: 用法
status: active
created: 2026-09-11
---

# 用法

## 先构建

```bash
node scripts/build-cli.mjs # 在 apps/cli/ 下执行
# 产物：../../target/debug/symbio-cli.exe（仓库根的 target/，见 003-building）
```

详细构建约束（C 工具链注入、路径分隔符归一化、单一 target 目录、工具链唯一来源、缓存修复）见
[构建 (003-building.md)](003-building.md "GU-003-building")。

---

## 0. 配置模型（首次必做）

CLI 不硬编码模型配置地址：它按系统目录（homedir，默认 `<当前目录>/.symbio`）下的模型条目解析。
**第一次运行前必须至少有一个模型条目**，否则启动前会打印「没有可用 Provider」的提示。

在系统目录里放一份 `model/<id>/provider.json`（`<id>` 自取，与文件里的 `id` 一致）即可：

```json
{
  "id": "my-openai",
  "name": "My OpenAI",
  "provider": "openai",
  "api_base": "https://api.openai.com/v1",
  "model": "gpt-4o-mini",
  "api_protocol": "openai_chat",
  "api_key": "<你的 API Key>",
  "enabled": true
}
```

```bash
../../target/debug/symbio-cli.exe --homedir ~/.symbio -m "你好"
```

- `provider` / `model` / `api_protocol` 的合法取值见 model 插件的 PRESETS
  （`crates/symbio-plugin-model/src/detail.rs`）；配本地 Ollama / LMStudio 时用
  `provider: "openai_compatible"` 并把 `api_base` 指到本机端点。
- 上例直接写 `api_key`；完整字段形状（含 `max_tokens` / `timeout_secs` 等可选字段）以
  真实条目为准——仓库 `.symbio/model/*/provider.json` 就是现成样例。
- 桌面端在左侧「模型」面板新建条目，与 CLI **共用同一份配置**，配一次两端都能用。

`--model-adr <完整 model_adr>` 显式指定某个模型配置；不传即用系统目录配置。

---

## 五种运行模式

### ① 非交互：单条消息（`-m` 或位置参数）

```bash
../../target/debug/symbio-cli.exe \
 --homedir ~/.symbio \
 -m "用一句话解释什么是分形插件架构"
```

### ② 非交互：管道（脚本友好）

stdin 不是终端时自动进入管道模式；stdout 只含模型文本，可直接喂给下游程序。

```bash
echo "你好" | ../../target/debug/symbio-cli.exe --homedir ~/.symbio
# 或
printf '用一句话说明什么是插件系统。' | ../../target/debug/symbio-cli.exe
```

### ③ 交互：多轮 REPL

```bash
../../target/debug/symbio-cli.exe --homedir ~/.symbio
```

终端不支持 TTY、或想用脚本喂多轮输入来自动化验证智能体时，用 `--repl` 强制进入 REPL：

```bash
printf '第一轮\n/model-adr\n/exit\n' | ../../target/debug/symbio-cli.exe --repl
```

### ④ 心跳守护模式（`--heartbeat`）

```bash
../../target/debug/symbio-cli.exe --homedir ~/.symbio --heartbeat
```

驻留进程，为本 homedir 下**所有启用了心跳的智能体**按各自配置触发空闲心跳（空闲 N 秒自动注入
心跳提示词驱动一轮工作），并把工作/空闲/错误状态渲染到 stderr。与 `-m`、`--repl` 互斥。
机制细节见 [智能体心跳机制（heartbeat）](../../../crates/symbio-plugin-heartbeat/src/docs/113-heartbeat-mechanism.md "DE-113-heartbeat-mechanism")。

### ⑤ 浏览器 Server（`serve`）

```bash
# UI 已在编译期内嵌进二进制，serve 默认直接提供它，不需要外部 dist 目录
../../target/debug/symbio-cli.exe serve --homedir ~/.symbio

# 显式指定外部 Vue 构建产物可覆盖内嵌 UI（前端热调试等场景）
../../target/debug/symbio-cli.exe serve \
  --homedir ~/.symbio \
  --frontend-dist ../../packages/ui/dist
```

Server 与 CLI 共用同一个二进制和 `RuntimeHost`，通过 HTTP/WS 提供 Vue 前端：默认用
编译期从 `packages/ui/dist` 内嵌的静态资源； `--frontend-dist` 显式指定时改为读 Server
文件系统，此时目录选择在 Server 侧解析。非回环监听必须提供 `--token`。默认只允许
同源访问；确需跨源时同时提供 `--allowed-origin https://console.example` 与 `--token`，
Origin 必须精确匹配且不能使用通配符。接入与生命周期边界见
[crates/symbio-runtime/README](../../../crates/symbio-runtime/README.md)，完整 Server 选项用 `symbio-cli serve --help` 查看。

终端模式判定顺序：`--heartbeat` → `-m`/位置参数 → `--repl` → stdin 非终端则走管道 → 否则 REPL。

---

## 完整参数

> **参数清单不在本页**：权威清单是 [RE-006 §5.2](../../../docs/004-ref/006-当前事实表.md "RE-006-当前事实表")（从 `apps/cli/src/args.rs` 的 `HELP` 提取，改代码即变）。本页曾抄一份**逐字相同**的表，与那份形成两处并存——同一句事实存两份，改一次要动两处。

---

## REPL 内置命令

| 命令 | 作用 |
| --- | --- |
| `/help` | 命令列表 |
| `/new` | 新建智能体（生成新智能体 id） |
| `/agent-adr <完整 agent_adr>` | 切换/续接智能体（无参数则显示当前） |
| `/model-adr <完整 model_adr>` | 切换模型配置（`default` = 清除显式选择；无参数则显示当前） |
| `/principal-adr <完整 principal_adr>` | 设置发言主体 |
| `/workdir <路径>` | 切换工作目录（无参数则显示当前） |
| `/stats` | 查看当前智能体读数（后端下发的面板描述） |
| `/transport` | 查看本机传输指标（路由调用 / 错误、下行帧 / 坏帧、resync、等待超时；只在本端计数） |
| `/exit` / `/quit` / `/q` | 退出（Ctrl+D 亦可） |

`SYMBIO_ROUTE_LOG=1` 时逐行留痕出站路由与入站帧，并在退出前再打一次 `/transport` 的同款读数
——非交互 / 管道模式没有 REPL，那是拿到这组诊断数的唯一出口。

---

## 输出通道约定

| 通道 | 内容 |
| --- | --- |
| **stdout** | 模型正文 + 交互提示符（可直接管道给下游程序） |
| **stderr** | 进度、工具调用、错误、插件日志（可整体 `2>/dev/null` 静音） |

为此本 CLI **刻意不调用** `symbio::init::initialize`：它会安装写 stdout 的 tracing subscriber
（默认过滤 `info,symbio=debug`），把插件日志混进正文。不初始化时，插件日志宏退回 `eprintln!`，
正好落在 stderr。

---

## 系统目录（homedir）与模型配置语义

- **homedir**：默认 `<当前目录>/.symbio`。`--homedir` 参数在 `SymbioClient::start` 内注入
 **`SYMBIO_HOMEDIR` 环境变量**（先于插件树构建）；`HomedirRegistry` 的优先级链为
 **环境变量 > 用户主目录 bootstrap 文件 > 默认 `<当前目录>/.symbio`**。该目录下没有
 任何模型条目（`crates/symbio-plugin-model/src/<id>/provider.json`）时，CLI 提示并退回内置默认配置
 （通常表现为「没有可用 Provider」）。
- **model_adr**：默认 `None`（不硬编码模型配置地址）—— 交由 model owner 按系统目录配置解析，与桌面端
 「左侧模型面板建条目」用的是同一份配置。系统目录无任何模型条目时，CLI 在启动前打印配置提示。
 `--model-adr <完整 model_adr>` 显式覆盖；`--model-adr default` 清除本次显式选择，
 交由 model owner 解析有效默认配置。
- **mode**：默认 `auto`（无人值守）—— 遇到需审批的工具，后端返回友好错误后继续，不挂起等待。人在环的
 审批卡片属于浏览器前端的职责。

---

## 已知边界

- **不做工具审批交互**：默认 `--mode auto`，遇需审批的工具不挂起。
- **不做消息树持久渲染**：终端只做流式增量输出；历史回看用 `--agent-adr <完整 agent_adr>` 续接智能体（上下文由后端从
 存储加载），而非在本进程重放整棵树。
- **插件树全量启动**：`gateway` 会尝试监听 `127.0.0.1:9231`、`telegram` 会读自己的配置。与正在运行的
 另一个 CLI serve 实例并存时，gateway 端口冲突只在 stderr 记一条错误，不影响智能体。
