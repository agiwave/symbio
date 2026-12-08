---
lists: [e2e-cases=owner]
kind: guide
id: e2e/README
title: e2e 测试环境（CLI 模式）
status: active
created: 2026-09-22
---

# e2e 测试环境（CLI 模式）

以 `cli/`（进程内直连插件树）为被测前端，mock 与测试脚本全部为 Node `.mjs`，
Rust 侧只构建 CLI 二进制。mock 与被测系统之间走**真实边界**：
HTTP/SSE（LLM）、stdio/JSON-RPC（MCP）、磁盘（homedir）。

## 组件

| 文件 | 作用 |
|---|---|
| `mock-llm.mjs` | Mock LLM（**四协议线格式**：`openai_chat` / `openai_responses` / `anthropic_messages` / `gemini_api`，按请求路径分派——`resolveFormat`）：流式、场景编排（`match`/`matchSystem`/`afterTool`/`once`/`chunks`/故障注入，四格式共用一套）、请求记录 `GET /_requests`（含 `format` 字段） |
| `mock-mcp.mjs` | stdio JSON-RPC Mock MCP server：规范握手、可编排工具与错误/断连、调用记录 `--record` |
| `mock-http.mjs` | **本地 HTTP 靶子**（`web_fetch` / `http_request` 的对面那一端）：确定性端点 `/page` `/json` `/big` `/slow` `/missing` `/echo`，正文含每次启动随机生成的标记，请求留痕 `GET /_requests`。存在的理由是**真外网在 CI 上不存在、内容会变、对方会限流**——那三类失败都不在被测系统里，却会被记成产品缺陷。T65 起 |
| `mock-actions.json` | mock-mcp 行为脚本示例（T6：`add` 返回 JSON-RPC 错误） |
| `helpers.mjs` | 夹具与断言库：临时 homedir、mock 进程编排（`MockLlm` / `MockHttp`）、CLI 运行器、`defineCase`、共享不变量断言 |
| `llm-contract.mjs` | **LLM 调用契约断言库**（模型视角判据，LC-001…007）：从 mock-llm 的 `/_requests` 抽信封 / system 装配 / 历史 / 工具面 / 工具反馈 / user 纯度 / 辅助请求形状，判「用户请求 → 系统实际发给模型的调用」是否正确（配套 `t56`–`t63`，任务 ） |
| `cases/*.mjs` | **测试用例（每用例一文件）** |
| `cases/_selfrun.mjs` | 用例自执行引导（`_` 前缀 = 共享材料，不当作用例） |
| `run-tests.mjs` | runner：发现式加载 `cases/`，每用例独立子进程运行；开跑前确保被测二进制对应当前源码 |
| `real-provider.mjs` | **门外真实入口的共享闸门**：provider 配置读取（默认仓内 `.symbio/model/LMStudio/provider.json`，`<PREFIX>_*` 环境变量可覆盖）与服务可达性检查；缺服务时拒绝启动（退出码 2），**不回退 mock** |
| `real-team-mode.mjs` / `real-group-team.mjs` / `real-group-project.mjs` / `real-group-expand.mjs` / `real-agent-load.mjs` | 门外真实环境入口：委派/对等团队、群聊定向调度交接链、主控型多角色协作、自主邀请与创建成员、有界压测。显式运行，不进 CI 也不进门禁 |

## 运行

```bash
node e2e/run-tests.mjs # 全量（被测二进制由机制保证最新，见下）
node e2e/run-tests.mjs t2 # 按名称过滤
node e2e/cases/t5-llm-http-error.mjs # 单独跑一个用例（文件可直接执行）
E2E_DEBUG=1 node e2e/run-tests.mjs # 失败时输出错误堆栈
E2E_PROFILE=real node e2e/run-tests.mjs # 真实 provider 对照：等待沿用原上限（runCli 120s）
```

**等待档位**：默认 `mock`（本仓全部用例都打 `mock-llm`），`runCli` 与每个
`waitFor` / 轮询的上限都是 **5s**；`E2E_PROFILE=real` 时沿用各调用点原值。
超时信息会点名**卡在哪一步**（`等待「user.message 落库」超时`、`等待「CLI 完成本轮
（模型调用 + 工具往返）」超时` 等），不再只报一个「用例失败」。

**被测二进制不需要你记得重建**：`scripts/cli-binary.mjs` 是这条知识的唯一真相
（门禁与 e2e 共用）。判据是**内容指纹**——整个 `crates/` 树的源码与根清单
（`Cargo.toml` / `Cargo.lock`）算一个 sha256，构建成功后写成构建戳
（`.symbio-cli.build-stamp`，与二进制同目录）。使用前比对：戳一致就直接用；不一致就
`cargo build --release`（cargo 自己判增量，源码没真变时 0.3 s 结束）再写戳。

为什么不能用「文件在不在」当判据：照它判，本机那份过期 exe 就会被一直
用下去，e2e 的失败形态与**眼前的源码直接矛盾**（源码里明明有的字段，运行时是
`undefined`），排查方向被引到源码上——而真因只是产物旧。二进制是构建产物的函数，
产物比输入旧就是不可信的。

产物只有一个去处：`cli` 是根 workspace（根 `Cargo.toml` 的 `members`）的成员，cargo 把所有
成员的产物写进同一个 `<仓库根>/target/`，所以二进制就在 `target/release/symbio-cli.exe`。
`scripts/cli-binary.mjs` 只解析这一条路径。手工
`cargo build --release` 也可以，代价只是下次使用时会多跑一次 cargo（戳没更新）。

`E2E_CLI_EXE=<path>` 指向外部二进制会**绕过**新鲜度判定——外部产物无法用本仓源码
指纹衡量，这是知情选择。

诊断当前状态：`node scripts/cli-binary.mjs --check`（不构建，只判；不可信则退出码 1）。

每个用例独立临时 homedir + 独立 mock 实例（端口自动分配，18080 起），
进程结束自动清理；runner 层面每个用例再套一层独立子进程，互不拖垮。

异常注入的总体纪律：mock 模拟的是**真实 LLM 服务与真实网络环境**，
用例的判据从**用户视角**取（CLI 成败 / 转写读出口 / 可见错误信息 / 共享转写不变量），
不读后端内部状态——主体是黑盒。

## 新增一个用例

1. 新建 `cases/t7-<名字>.mjs`（`t<数字>` 前缀保证排序稳定）；
2. 首行 `import './_selfrun.mjs';`（自执行引导）；
3. `export default defineCase('T7 描述', async => { ... })`，
 断言用 `helpers.mjs` 的 `assert` / `assertEq` / `assertTranscriptInvariants`。

没有清单要登记：`run-tests.mjs` 与门控（`scripts/gate.d/58-e2e.mjs`）都按
目录**发现式**加载，保存即生效。

## 场景编排（mock-llm）

| 字段 | 语义 |
|---|---|
| `match` | 对最后一条 user 消息做子串匹配 |
| `matchSystem` | 对请求的 **system 正文**做子串匹配，且**优先于**只靠 `match` 的场景（两者同时写时必须同时命中）。一次性问答端口（`model.assist` 的摘要）与主请求的对话线同形、末条 user 逐字相同，只有 system 能区分两者 |
| `afterTool` | 只匹配「工具结果回灌轮」（最后一条消息 role=tool）；**不带它**的场景只匹配用户轮，防止工具循环 |
| `once` | 场景只消费一次（适合「第 N 轮才调工具」的编排） |
| `times: N` | 场景**至多被选中 N 次**（`once` 就是 `times: 1`）。给「同一轮里连调 N 次工具」用：`{ afterTool: true, times: 24, toolCalls: [...] }` 耗尽后，池子里**下一条**同族场景接上——不带 `match` 的候选是**先声明的先用**，所以循环要排在收束那条之前 |
| `chunks` + `chunkDelayMs` | 正文分片逐帧吐出（流式逼真） |
| `toolCalls` | 先吐 `tool_calls` delta（参数分两片流式），再吐正文 |
| `reasoning` | 正文前输出 `reasoning_content` SSE 分片（驱动 reasoning 节点） |
| `status` ≥ 400 | HTTP 故障注入 |
| `failTimes` + `errorStatus`/`retryAfterSec` | 前 N 次**逻辑请求**返回错误、之后正常应答（名额按请求体指纹计，退避重发不重复扣；详见 `mock-llm.mjs` 文件头「逻辑请求」） |
| `latencyMs` | 首字节延迟（真实 provider 的首 token 延迟） |
| `chunkJitterMs` | 每帧延迟叠加 0..N 随机抖动（真网络不止恒定 `chunkDelayMs`） |
| `stallAfter` + `stallMs` | 第 N 个事件后停顿一次再接着吐（连接不关；小于被测的流空闲超时才验「容忍停顿」） |
| `dropAfter` | 第 N 个事件后半途断开连接：无终止帧、无 `[DONE]`；`0` = 只发响应头就断 |
| `malformed` + `malformedAfter` | 第 N 个事件后混入一帧不规范内容再正常收尾：`badJson` / `truncated` / `garbage` |
| plan 级 `rateLimit: {limit, windowMs}` | 429 限流语义：滑动窗口配额（账号级），超额 429 + `retry-after` + `x-ratelimit-*`；被拒不占配额，冷却自动恢复。`MockLlm` 构造器第三选项 `rateLimit` 可传 |

管控面另有 `POST /_plan`（`MockLlm.setPlan(scenarios, fallback?)`）：**整张场景表换掉并清游标**。
需要「坏一段时间 → 在某个明确的时刻转好」的用例用它，而不是 `failTimes` 的指纹名额——后者按
请求体计，切分边界重复的编排会烧不满名额，「下一次就成功」就成了运气（参考 `t18`）。

## 用例与不变量

<!-- list:e2e-cases owner -->

| 用例 | 文件 | 验证 |
|---|---|---|
| T1 | `t1-text-stream` | SSE 分片 → stdout 拼接；转写落盘（turn/text 节点、status=completed）；请求含内置工具清单 |
| T2 | `t2-mcp-tool-roundtrip` | MCP stdio 工具回路：tool_calls → mock-mcp 执行（记录核对）→ 结果回灌 → 收尾；转写成对 |
| T3 | `t3-vdfs-write` | 内置 `vdfs_write`：文件真实写入工作目录 |
| T4 | `t4-multi-turn` | 多轮会话：第二轮请求携带第一轮历史 |
| T5 | `t5-llm-http-error` | LLM HTTP 500：失败收敛，存储中无停在 streaming/pending 的节点 |
| T6 | `t6-mcp-tool-error` | MCP 工具 JSON-RPC 错误：错误结果回灌，会话照常收敛（auto 模式） |
| T7 | `t7-abort-convergence` | 中止收敛：REPL 长驻 + gateway HTTP invoke 中止 → `vdfs.stat` 读 `outcome=aborted`，节点终态化 |
| T8 | `t8-compression` | 压缩水位触发：`max_context_tokens` 调小 → 摘要请求 → 快照落库 → 历史归并 |
| T9 | `t9-ws-stream` | gateway WS 实时面（`event_bus` 的 `vdfs` 频道 + `vdfs.watch` 登记）：变更非空（两步订阅缺一不可）、首帧全量 + 窄 `delta`、增量拼接 == 完整正文、同一节点 `seq` 逐帧相同、会话收尾帧到达晚于全部消息帧 |
| T10 | `t10-node-protocol` | 节点状态机全景：Turn/Reasoning/Text/ToolCall 三态协议（`delta` 必先有身份帧、终态收敛、无孤儿）；先后按**到达序**判（单一 FIFO） |
| T11 | `t11-compression-node` | 压缩节点协议：`msg_type=compression` 消息节点、两态流（终态带结果正文）、位置契约（早于所属 Turn）、失败 `failure_kind`、重写 `removed` + 快照收敛 |
| T12 | `t12-content-type` | LLM POST 必须带 `Content-Type: application/json`（`&[u8]` + `.body` 不会自动补） |
| T13 | `t13-agent-options` | 智能体选项 schema 化：定义挂 `new_type.schema` 与清单项 `schema`（逐字节相同）、值随节点 `metadata` 回读、`vdfs.write` 浅合并落库、`stat` 不带定义、重启后仍在 |
| T14 | `t14-no-redundant-vdfs` | **会话期间零回读**：一轮会话的路由留痕里不得出现 `vdfs.stat` / `vdfs.read` / `vdfs.list`——变更必须自带载荷（节点视图 / 正文 / 目录清单） |
| T16 | `t16-live-order` | 实时顺序与存储一致：`seq` 是唯一权威顺序锚点，在途节点带 `InflightSeq::BASE` 高位序 |
| T17 | `t17-plugin-assembly` | 装配全链路：homedir → 装配（清单落位、二进制落位）→ 工具 → 会话收尾 → 停止生效 |
| T18 | `t18-compression-streaming` | 压缩的六条契约：流式身份帧（摘要逐帧改道到压缩节点、无旁路节点）、结构化 meta（失败节点不带 `after_tokens`）、transcript 转存、失败纪律（failed + `failure_kind=llm_error` + 历史原封不动）、熔断（连续 3 个失败压缩节点后跳过自动压缩）、`retry_compaction` 重试恢复（删除-重建 → 成功 → 水位回落后不再压缩）；故障注入用静态 500，恢复由 `MockLlm.setPlan` 在重试前明确触发 |

每个用例共享的不变量断言（`assertTranscriptInvariants`）：

- `seq` 严格递增、消息 id 唯一；
- 每个 `tool_call` 必有 `role=tool` 结果子节点（「有请求必有响应」）；
- 失败路径不得留非终态节点（无「永远运行中」）。

> 上表**停在 T18**，后面的行没有补——它是一份人工索引，不是清单，也不写「现在共几例」
> （例数的 owner 是 `ls e2e/cases/` 与 `35-baseline` 的棘轮格，写在这里必然漂移）。
> **某一条用例测什么**归它自己的文件头（每条都在头部写清「钉的是什么 / 为什么这样取」），
> 新增文件即被 runner 与门控按目录发现式加载，无需在本表登记。

## 常见夹具陷阱（跨用例，踩过的）

写新用例时先过一遍这几条——它们的共同形状是**「用例看起来对、其实测的是别的东西」**：

1. **`gateway` 配置是 homedir 级的**。在 `pluginConfigs.gateway` 里开 `inbound_enabled`，
 同 homedir 下**每一个** CLI 进程（含一次性 `runCli`）都会去绑同一个 `inbound_port`：
 长驻进程没抢到端口时，「网关就绪」（`waitGatewayReady` 轮询的是那个端口）就时对时错。
 **不需要网关的用例就别配它**；需要时避免让多个进程同时活着（参考 `t28`：先用 `runCli`
 跑轮次，再起一个长驻 CLI 只用于读出口）。
2. **`startLongLivedCli({ agent: X })` 会在启动时把 X 的 `agent.json` 落一次盘**
 （`updated_at = now`）。所以：拿**被测会话**当 REPL 会话，会把你手工构造的会话状态
 （如回拨的 `updated_at`）抹掉。心跳/调度类用例要用**中立会话 id**。
3. **后台调度器有 tick，别用墙上时钟空等**。心跳调度器 15s 一 tick（
 `heartbeat/scheduler.rs::TICK_SECS`），且首次 tick 被跳过；触发还要等空闲满
 `interval_seconds + 抖动(0–30s)`。两招压时间：把 `updated_at` **回拨**（把「已空闲很久」
 这个前置条件直接摆好）＋ 让 `interval_seconds > 一个 tick`（保证观测窗内**恰好一次**
 触发，否则判据会随 tick 数漂移）。参考 `t36`。
4. **「事实先落」≠「那一轮跑完」**。若被测机制是「先落事实、再开轮」（心跳就是），
 等到事实出现只证明「要跑」，不证明「跑完了」——断言轮次之前要**再等**收束转写落格。
 参考 `t36` 的证据③。
5. **`serde_json::Value` 的键序是字典序**（底层 `BTreeMap`）。服务端回来的对象**不能**
 拿手写对象字面量直接 `JSON.stringify` 比对（字面量是书写序）——逐字段比。参考 `t28`。
6. **收尾等子进程退干净**。Windows 上带着活子进程 `process.exit` 会撞 libuv 断言，
 表现是「断言全过、退出码 `0xC0000409`」。`finally` 里要
 `await waitFor( => !process.getActiveResourcesInfo.includes('ProcessWrap'))`。
7. **mock-llm 的 `match` 是对「最后一条 user 消息」的子串匹配，而 `full` 档的 prompt
 是整段转写**（含长期记忆的注入段）。于是**第 2 轮起的 prompt 里会出现第 1 轮的用户
 发言**（它作为一条记忆被召回注入），早先写的 `match: <第 1 轮那句话>` 场景会把后面
 每一轮都吃掉——表现为「换了句话问，答的还是上一轮的模板」。**数组顺序即优先级**：
 把更具体的 `match` 排在前面，或改用 `once: true`。参考 `t63`。
8. **同一个 WAL 的写者令牌是独占的**（`wal.rs` 的 `<wal>.lock`，非阻塞 `try_lock`）。
 在测试里先 `EventWalStore::open(...)` 播种、再调被测函数（它自己也会 `open`），
 第二个句柄只能拿到**只读降级**（`append` 恒 `NotTheWriter`）——被测函数的落格会
 全线失败。播种要在**独立的块里做完并 drop**（参考 `turn_exec.test.rs` 的
 `a_skill_hit_never_takes_over_a_resumed_turn`）。
9. **REPL 的 stdin 是按行消费的**。一条带 `\n` 的发言写进去就是**两轮**（症状：轮次账
 比设计的多出几倍，而系统没坏）。负载类用例的发言文本必须单行；要多字节材料就让
 **工具结果**去承担。参考 `t47` 的 `TOPICS`。
10. **没有 `match` 的场景是「先声明者先被消费」**，而 `match` 命中者一律优先。于是长
 工具轮的**启动器**如果写成无 `match` 兜底项，会被第一个普通轮吃掉——表现为「长轮
 根本没跑，负载没压到机制」，而所有断言仍然绿（它判的是别的东西）。给每一个要按
 时序出场的场景配一个唯一 marker 做 `match`。参考 `t47`（`early-read` / `deep-start`）。
11. **`times: N` 与 `failTimes: N` 是两套计数器**：前者按**选中次数**（一次 HTTP 命中）
 计，后者按**逻辑请求**（请求体指纹）计。静态参数的工具循环里每个请求体逐字节相同，
 所以按 `times` 的名额会被一次用光 ⇒ 循环停不下来（实测 3400+ 次请求）。反过来说：
 需要「这条场景只被选 N 次」就用 `times`，别拿 `failTimes` 的口径去想它。
12. **压缩水位线要跟估算器对表，不是跟字节数**。mock 每轮恒报 `prompt_tokens: 64`，
 校准比值被压到下限 `0.2`（`tokenizer.rs::feedback` 的 clamp），于是估算 token 只有
 真实体量的两成——按字节算「该压了」的窗口值会让压缩**永不触发**，再小一档则顶到
 「摘要请求本身超上限」的注定失败分支并触发熔断。取值靠实测矩阵（见 `t47` 的
 `CONTEXT_WINDOW_TOKENS` 文档），而窗口大小本身**不是**判据。
13. **等「某一个」子进程退出不要用全局 `ProcessWrap` 探针**。用例跑到一半时 mock-llm
 还活着，全局探针永远非空 ⇒ 恒超时；那是等待写错了对象。挂在句柄的事件上：
 `cli.proc.once('exit', …)`（Windows 的 `kill` 走信号路径，`exitCode` 恒 `null`，
 只盯 `exitCode` 同样会等到超时）。全局那条只用在 `finally`（第 6 条）。
14. **`afterTool` 场景不写 `once` / `times` ⇒ 它吃掉每一个工具结果轮**（含它自己那一次
 的结果轮），于是模型反复发同一个工具调用：**无限工具循环**。症状是 CLI 撞满
 `runCli` 的档位上限（mock 5s / real 120s，**不是断言红**），日志里刷成百上千行 `⚙ 调用工具: <同一个>`，
 而「哪条场景失控」要翻到最前面才看得出。`afterTool` 只是「工具结果轮的**优先池**」
 （`pickScenario`：池里选不出才退回全池），池里**不限名额**的那一条会一直赢。
 收尾场景（`content`）与中间的每个工具场景**都要各写一条**，且除最后一条外都带
 `once: true`（或 `times: N`）。参考 `t64`（第一版漏了 `once`，跑了 8600 轮）。
15. **`mock-llm` 的工具结果轮判定必须按协议形状**（`readTurn`）：四协议的请求体不同，
 工具结果分别在 `messages[].role:"tool"`（openai_chat）/ `input[].function_call_output`
 （openai_responses）/ `messages[].content[].tool_result`（anthropic_messages）/
 `contents[].parts[].functionResponse`（gemini_api）。只认 openai_chat 一家的形状会让
 其余三协议的 `afterTool` **恒不命中** ⇒ 工具结果轮落到普通池 ⇒ 无限工具循环（症状同
 第 14 条：撞超时不是断言红）。参考 `t66`（负向自检：破坏 anthropic 判定即红）。
16. **`MockHttp.requests` 的留痕里含**控制面请求（`/_health` 是 `start` 的就绪探针、
 `/_requests` 是**读留痕这个动作本身**）⇒ 拿「留痕条数」当判据时必须**按路径过滤**，
 否则每读一次计数就涨一次，涨的还是自己的读动作。症状：第一条「未发生任何请求」的
 断言直接失败（实得 1 或 2），而用例看着完全合理。参考 `t69` 的 `hookHits`。
17. **`HookType::Command` 的钩子在 Windows 上跑不动含空格的命令**：
 `cmd /C <command> <event_path>` 里命令串被 Rust 转义成 `"echo X"`，`cmd` 对 `/C "…"`
 的引号解析把事件路径并进命令名 ⇒ 回包
 `Command error: 文件名、目录名或卷标语法不正确。 (os error 123)`。要验**钩子机制**
 就用 `Http` 类型指向本地靶子（跨平台，且能一并钉住「事件 JSON 透传」）；要验
 `Command` 类型本身则用**单 token** 命令。参考 `t69`。
18. **轮询事实源要等到「本用例断言的最后一格」，不是这一族的第一格**。派生事实（承诺族
 / 任务表 / 熔断…）由 `derived_facts.rs` 的 `for draft … store.append()` **逐格追加**，
 一次 append 一行、没有批原子性：等 `commitment.opened` 就去读 WAL，轮询正好落在两行之间
 时读到的是**一份没写完的账**——`opened` 在、`broken` 不在，断言红而系统没坏。症状只在并发
 阶段偶发（单跑不复现，因为那时追加早已完成）。同一次成格的几格按固定顺序追加，所以等到
 最后一格 ⇒ 前面几格齐。参考 `t71`（承诺族 `opened → broken → asserted`）。

**新增「接线判据」用例时另加一条纪律**：机制已经接进生产、只是缺判据时，用例必须证
**「接线前后行为可见地不同」**——把开关翻掉（如 `skill_compile_enabled` /
`conation_enabled`）跑一遍，确认用例**真的会红**。只跑一次绿，证明不了它测的是接线。
参考 `t35` / `t36`（各验过一次负向）。

**没有开关可翻的接线**（纯读列、投影消费）：负向自检就**把接线点临时改成常量**
（如把新读列写成 `json!({"entries": []})`）——若用例仍绿，说明它没在读那份事实。
参考 `t37`（转写读列）。注意别让临时改动**遮蔽同名函数**（局部 `let transcript`
会盖住 `transcript`，那是编译错、不是判据红——改完记得 `grep` 一遍临时标记）。

**恢复（resume）的驱动入口**：CLI 把 `resume: None` 写死（`apps/cli/src/client.rs`），
`runCli` / `startLongLivedCli.send` 都**不带** resume。要在 e2e 里驱动恢复（审批 / 回填答案），
走**智能体地址上的 owner 动作**，动作词取 `ResumeAction` 的线上词形：

```js
await cli.actionInvoke(
  agentAdr(AID),
  'agent.answer',
  { payload: { message_id: tcId, answer: { ... } } },
  { action: 'agent.answer', agent_adr: agentAdr(AID) },
);
```

（等价的封装是 `helpers.mjs` 的 `resumeAgent(cli, aid, targetId, action, payload, metadata)`。）
目标消息由 `payload.message_id` 定位（e2e 不拼消息地址）——恢复不产生新用户消息，入队会让它
排到新消息之后、候选早被改写。`message_id` = 提问 / 审批所在的 **ToolCall 节点 id**（从读出口取）；
恢复分支是 `start_turn` **spawn** 执行（立即返回 `accepted`，`ok` 为判据）⇒ 要轮询 WAL /
存储等收束。参考 `t27` / `t18`。

## 门外：真实模型上的行为验证（`e2e/real-*.mjs`）

真实入口只显式运行，共用 `real-provider.mjs` 的配置与可达性闸门。**等待预算由入口自己管**：
`helpers.waitFor` 的整例上限 120s 是 mock 用例的快速失败闸门，而真实模型单次请求在本机
实测可达 150s（含数千字符推理），一轮群聊是分钟级——沿用那条上限只会把产品行为判成超时。
所以 `real-group-team.mjs` 用 `--budget-ms` / `--poll-ms` 声明自己的预算，`real-agent-load.mjs`
用 `sendAndSettleLong`，两者同一条理由；**上限本身不为它们放宽**。

| 入口 | 判什么 |
|---|---|
| `real-team-mode.mjs` | 树形委派与对等协作轮：立约/守约、声誉列、产物格、子智能体落盘（每个场景一个子进程，各有一整份整例预算） |
| `real-group-team.mjs` | 群聊定向调度：用户只 @一人时其余成员不抢答；交接必须落结构化 `mentions`；被点名者回复一次；回执回到派活人后链路最终停住；双方水位覆盖末条 |
| `real-group-project.mjs` | 主控型协作：人把网页开发任务交给主控；实际被点名的设计/开发角色进入预期集合；接手者发言；明确终态、水位覆盖末条与静默窗口同时满足才收束 |
| `real-group-expand.mjs` | 自主扩群：主控通过 `chat_members` 邀请已有开发者并创建测试员；新成员入群后被点名、发言并到达明确终态；失败保留 homedir 与成员进度。模型是否稳定选工具只作真实场景证据，不替代 mock 契约测试 |

模型侧的复读（同一轮里重复发交接）不算框架失败：真实入口只把它记进摘要的 `handoffCount`，
判据仍然是「框架是否按点名派发、按水位收束」。

## 门外：真实模型上的形状对照（`e2e/ab/`）

`node e2e/ab/run.mjs` 跑的是**真 provider**（本机 `.symbio/model/` 里配好的那一个），CI 上没有
LMStudio / 付费端点 ⇒ 它**天然不进 58-e2e，也不进任何门禁阶段**（`e2e/ab/` 不在用例发现范围内）。
它把出厂形状与被否决的拍平形状，在同一份真实链路
捕获的请求体上各发一遍，比模型侧读数。判据口径归 `e2e/ab/tasks.mjs` 的文件头，
形状变换归 `e2e/ab/flatten.mjs`，读数由脚本打到 `tmp/prompt-ab/`（**一次性读数，不入库**）——
本处只留指路，不复述。

## 门控接入

e2e 是 `scripts/gate.mjs` 的一个阶段（`scripts/gate.d/58-e2e.mjs`）：

```bash
node scripts/gate.mjs --only=e2e # 只跑 e2e 阶段（先按源码指纹确保二进制最新）
node scripts/gate.mjs # 全量门禁（e2e 在静态审计之后）
```

用例清单不在门控里维护——与 runner 同一套发现逻辑，新增用例文件自动纳入。

## 墙钟：谁先跑，开几路

两件事都由**上一轮实测**决定，实现与判据在 `scripts/e2e-order.mjs`（门禁与 runner
共用同一份，`index` 仍是原序号 ⇒ 端口号段不随顺序变）：

| 量 | 取值 | 为什么 |
|---|---|---|
| 起跑顺序 | 上一轮耗时**降序**（LPT） | 墙钟是最后完成的那条泳道。耗时极端长尾（前 10 例占 72%），按文件名序慢例要到序号 36/53/90 才被捞起来，别的泳道空转等它们——实测 FIFO 50.7s / LPT 36.8s，**一个用例都没少跑** |
| 并发度 | `min(机器槽位, ⌈总工作量/最慢单例⌉)` | 并发吃不掉最慢的那一例，超过它就只买到调度抖动。旧默认 6 是「理论最优 ≈ 5.7」算出来的（当时最慢是 `t36` 的 15.5s）；慢例削平后这个数变成 10.7，**6 就成了瓶颈** |

耗时存在 `tmp/e2e-case-times.json`（本机账，不入库）：读不到就退化成
文件名序 + 6 路，与改造前一致。所以**首次跑会慢一点**，第二轮起才按实测排期。
结构上限 `CONCURRENCY_CEILING = 12` 也在同一个文件里——它是「再多也没用」，
与机器无关，`_machine.mjs` 直接引用它，不另写一个数。

`E2E_CONCURRENCY=1` 即串行（复现竞态用）；门禁侧是 `GATE_E2E_CONCURRENCY`。

**慢例为什么慢，以及它们的下界**：`t36`/`t90` 等的是心跳调度器的一个
tick（15s 一扫、首 tick 被丢弃），`t53` 等的是一次完整退避阶梯。这些是**生产定时器
本身**，不是测试的浪费——再往下只能给生产加测试旋钮或减少覆盖，两条都不做。

`t53` 的 20.6s 已经拆到底了：`401` 0.25s · 读回 0.1s · 恢复轮
0.06s，**其余全在「起点不可达」那一次**。其中 7.5s 是产品退避曲线（500ms→1s→2s→4s，
4 次重试，`http::backoff_delay`），另 10s 是本机平台税：`tokio` 连一个没人听的本机
端口**每次固定 2.045s** 才回 `ConnectionRefused`，而同一端口 `curl` 0.9ms、`node` 3ms
（实测，`TcpStream::connect` 与 `reqwest` 逐次都是 2.04s）。5 次尝试 × 2s = 10s，
换到 CI 的 Linux 上这 10s 直接不存在。所以这例的墙钟 ≈ 慢例本身，**并发再高也不会
更快**：e2e 整段的 21s 就是 `t53` 的 20.6s 加上起收，已经贴上理论下界。

## 提交

提交相关工作（门禁 → 生成合规消息 → git commit → 清理临时文件）收在一条命令里：

```bash
node scripts/commit.mjs # 交互式
node scripts/commit.mjs --dry-run --yes --type=feat --scope=e2e --title="..." # 预览消息
node scripts/commit.mjs --no-gate # 紧急热修跳过门禁（自担风险）
```

## 首个战果

T2 首轮即抓到一个单测覆盖不到的真 bug：
`mcp/stdio.rs::decode_line` 在 Windows 上先按 GBK 解码，导致规范 UTF-8
MCP server 的全部非 ASCII 内容**静默乱码**后回灌给模型（GBK 几乎能无错
解码任何 UTF-8 字节，「失败回退」的注释是虚构的）。现行实现先严格校验
UTF-8、仅非法时回退 GBK（见该函数文档）。
