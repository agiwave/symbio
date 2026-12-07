---
kind: design
id: crates/symbio-plugin-agent/README
title: Agent Orchestration Architecture (会话编排架构说明书)
status: active
created: 2026-07-20
impl: done
---

# Agent Orchestration Architecture (会话编排架构说明书)

## 职责与边界

Agent 是会话持久化、事实源、地址面、装配与生命周期中心。

- 收件箱队首被写成 `user.message` 事实，宿主看到新事实后单次驱动该轮。
- Agent 只写事实、读事实，不直接调用模型、执行工具或拥有运行时 worker。
- WAL 是事实真源；转写、请求投影与 UI 树是读面。当前只承诺磁盘驻留会话。
- 每轮 `round_ctx` 独立，重置 Agent 权限、沙箱句柄与端口容器；开轮重挂工作区和会话 provider，
  保留已有 `AGENT_VDFS`。
- 流式进行态与增量不落盘；只有收口节点和终态事实进入持久层。

## 公开地址面

### 会话生命周期

- 创建、读取、更新、删除、停止与恢复会话。
- 会话删除由控制面先停 worker 子树，再删除对应 VDFS 数据。
- 嵌套会话按显式逻辑资源路径路由，metadata 中的会话上下文不能覆盖路径叶节点。

### 收件箱与补充整合

- 收件箱支持追加、列出、认领与删除；同一会话严格 FIFO，忙时排队，不抢占正在执行的轮次。
- 判空、占轮和出队在单会话状态锁内完成。首条消息未落盘时回滚占轮并回队；
  已落盘但后续装配失败时不重放，补失败终态。
- 启用补充整合时，批次边界最多抽取 `supplements_max_per_drain` 条，合并为一条 User 消息。
  纯文本以空行连接，混合片段保持顺序与类型；元数据保留全部原条目 id 与数量。
- 合并消息经唯一写入口落为 `message.added`。关闭补充整合时退化为一条消息一轮。
- 仍在排队的条目可以删除；已经出队的条目通过会话 abort 中止，不按队列项删除。

### 委托执行

`agent_run` 是当前公开委托入口，支持三种形态：

| 形态 | 主要参数 | 行为 |
|---|---|---|
| 新建 | `agent_adr?`、`prompt`、`working_dir?` | 创建子会话并入队；`agent_adr` 选择主体 |
| 续会话 | 已有 `child_agent_adr`、新 `prompt` | 作为目标子会话下一轮追加 |
| 恢复 | 审批载荷中的 `agent_adr` / `child_agent_adr` 或 `target_id` | 走普通工具恢复机制 |

- 候选来自作用域 VDFS，执行期重新校验目标与 epoch。
- 子会话经 `agent.subagent` 请求级端口和 durable inbox 启动或复用。
- 过程经 `ExecEventSink` 转播，工具不返回事件通道；结果末尾附 `[subagent_agent_adr: <完整会话地址>]`。
- 审批使用 collectors 写入的可信标记，不认模型伪造的 `args.approved`。

### 工具结果读取

工具结果文本按以下顺序抽取：

1. 字符串 `content`；
2. 字符串 `output`；
3. `success` 布尔：成功时序列化整包，失败时输出 `Error: <error>`，缺错误时为 `unknown error`；
4. 顶层字符串；
5. 其余对象序列化为 JSON。

控制流只使用明确的 `failure_kind`，不从 JSON 文案猜测审批、取消或重试意图。

## 配置

配置 owner 是 `AgentConfig`；完整字段与默认值见 `src/config.rs`。

| 字段 | 默认值 | 当前用途 |
|---|---:|---|
| `max_messages` | 100 | 按 User 轮 FIFO 裁剪历史，0 表示不限制 |
| `context_messages` | 6 | 当前只作为历史工具链裁剪分水岭 |
| `prune_tool_history` | true | 删除分水岭前的 Tool/ToolCall/Reasoning 及子节点 |
| `supplements_enabled` | true | 是否把收件箱补充条合并为一条 User 消息 |
| `supplements_max_per_drain` | 20 | 每次抽干最多合并的条目数 |
| `opening_enabled` | false | 是否生成开轮提示 |
| `progress_enabled` | false | 是否启用进度汇报 |
| `progress_interval_ms` | 60000 | 最小汇报间隔 |
| `progress_max_per_turn` | 5 | 每轮汇报上限 |
| `progress_min_rounds` | 1 | 开始汇报前的最小轮数 |
| `progress_lease_ms` | 60000 | 汇报租约时长 |
| `progress_max_attempts` | 1 | 单轮最大汇报尝试 |
| `presentation_tree` | `grouped` | 展示树投影形态 |

会话只保存 `sandbox_adr` 选择与 `risk_level` 自动放行偏好；最终有效阈值、审批范围与永久授权
由 sandbox 档案策略决定，会话配置不再持有 `approval_grants`。

`context_messages` 不是加载窗口。历史仍从 WAL 读取并投影，只有工具链裁剪以该字段为分水岭。

## 群聊参与

- 每个顶层 Agent 会话都是可邀请成员；房间、动态参与方与消息由 chat 插件拥有，Agent 只把会话投影成成员，不识别房间之外的资源。
- **多群聊互相隔离**：水位按 `(房间, 成员)` 持久化，调度也按房间独立；同一个 Agent 可以同时在不同的房间里各跑一轮，但每轮的系统提示、历史与回复只属于当前房间，`chat_send` 省略 `room_adr` 时只发往当前房间。
- **运行中不间断**：成员干活期间房间不冻结，新消息作为 user 事实追加到当前轮次，游标保证同一条消息只投递一次；轮末水位覆盖已插入的消息，未插入的由收尾调度再投递一轮。
- **点名是调度边界**：成员清单带主体地址、名称、简介与当前进度（「正在处理」= 它的这一轮还没结束，「上一轮失败」= 可以再派一次；“没有进度条目”不是“空闲”的同义词）；`mentions` 包含本成员时越过 `auto_reply`，只点名其他成员的消息不唤醒本成员。智能体之间未点名的发言不另起一轮，交接必须在 `chat_send.mentions` 中填写接手方完整地址；人或其他非 agent 参与方的无点名消息仍按 `auto_reply` 广播。跳过消息也推进水位，运行中增量使用同一投递判定。
- **重复发言被挡住**：`chat_send` 发送与自己在房间里紧邻的上一条完全相同的消息时，收到校验错误回灌（真实模型上观察到的复读），房间里不会出现两条一样的话。
- **派活有回执**：智能体点名叫了谁，就是给谁派活；接手者做完后的**第一条**无点名发言作为「派活回执」自动回到派活人（投递里标出「派活回执」，回执不广播、只回一次）。主控因此不需要等接手者回点自己，也不需要开口要结果——真实模型上「做完就结束」是常态，以前主控只能靠模型自觉回点，而回点又和「不要互相确认」打架。人自己点名的活不产生回执。
- **连续发言有硬上限**：同一条人发言之后，房间里智能体连续发言达到 `MAX_AGENT_SPEECH_PER_TURN`（16）条时，`chat_send` 直接返回校验错误，模型据此收尾。调度侧的派活封顶只管「要不要唤醒新成员」，管不住成员在**同一轮里**连续 `chat_send`——真实模型上两个成员把「确认已交付」在一轮内来回说到三十几条，房间看上去像卡住了。
- **派活有封顶**：最后一条人发言之后，智能体发出的**带点名发言**达到 `MAX_AGENT_DISPATCHES`（8）次时，新的点名不再唤醒成员，只为被点名者写一条可见进展；人再发一条即重新计数。回执不消耗预算（它一定来自某次派活），所以「设计 → 开发 → 测试」三步加一次返工装得下；真实模型上两个 agent 互相 @ 确认十几轮就是这么止住的。
- **落空可见**：被点名的成员跑完一轮却一句话都没发（没调 `chat_send`）时，它的进展写成 `error`（「被点名后没有说话就结束了本轮」），调度方会在成员清单里看到「上一轮失败」，可以再派一次或换人——而不是对着一个永远不动的「正在处理」等。
- **群内交接只走 mentions**：群聊轮次不注册 `agent_run`，文件、命令与网页工具仍可直接使用；被点名的成员在当前共享上下文中完成工作，再用 `chat_send` 汇报，不另起平行子会话。普通会话的 `agent_run` 不变。
- **一次发言后让出本轮**：同批工具调用中的 `chat_send` 成功并落盘后，本轮在工具结果齐全时结束，不再请求模型继续重复派活；发送失败不触发结束，模型可以修正。同批另有失败时，即使已有一条发送成功，也先把失败结果回灌给模型，不提前收束。该边界由工具声明的 `end_turn_after_success` 行为驱动，不按工具名特判。
- **自主扩编**：群聊轮次还提供 `chat_members`。`list` 返回当前成员与可邀请的已有 agent；`invite` 只接受候选中的完整地址；`create_and_invite` 要求标题、简介和角色指令，由宿主生成 ID、固定启用与自动回复并继承当前工作目录，不接受路径、主体、模型或权限参数。创建成功返回完整地址供 `chat_send.mentions` 使用；创建成功但入群失败会分别报告，可重试邀请。相同角色在同一轮重复创建返回既有地址，避免错误重试复制成员。
- **失效成员可见**：点名了会话已失效的智能体会写一条 `error` 进展，消息不会静默丢失。

## 裁剪与投影限制

- `max_messages` 只裁剪消息节点，不删除 `tool_archives/` 中的关联存档。
- `prune_tool_history` 只删除工具与推理节点，不删除存档；存档回收归 tool 插件的容量守卫。
- `replace_all` 只统计孤儿存档，不执行存档删除。
- 请求体来自事实网格投影；提示词、用户输入与工具结果是事实，展示树不是事实真源。
- 同一会话同一时刻只允许一个活动执行体；恢复与审批不得绕过 epoch 或作用域校验。

## 配置与文档入口

- 公开设置与插件声明：`PLUGIN.yml`、`src/setting.rs`。
- 轮首装配与收件箱：`src/plugin/round.rs`。
- 持久化与裁剪：`src/chat_agent/write.rs`。
- 委托工具：`src/tools/subagent.rs`。
- 专题说明见 [Agent 文档入口](src/docs/README.md "crates/symbio-plugin-agent/src/docs/README")。

## 测试入口

```sh
cargo test -p symbio-plugin-agent
```

测试覆盖 WAL 重建、transcript、轮首装配、历史裁剪、补充提示、委托续会话与恢复、作用域 provider 和删除路由。
