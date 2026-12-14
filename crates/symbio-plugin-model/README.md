---
kind: design
id: crates/symbio-plugin-model/README
title: Model 插件
status: active
created: 2026-07-20
impl: done
---

# Model 插件

## 职责

Model 是无状态单轮 LLM 网关：接收调用、传递消息与工具声明、流式返回结果。
它不执行工具、不维护智能体历史，也不驱动义务环。

它同时是所有可用模型的唯一登记处。模型服务有三种类型（命名对齐 MCP 传输层惯例，
裁决见 DE-066）：

- **远程服务**：`kind = http`（宽读兼容旧值 `remote`），直接连 API。
- **CLI 服务**：`kind = stdio`，拉起本地 CLI 进程（qoder / codebuddy / generic 家族），
  stdout 流即应答增量；CLI 专属字段为 `cli_family` / `executable` / `extra_args` /
  `permission_mode`。`executable` 可留空——探针按家族默认候选在 PATH 自动探测
  （generic 家族必须显式填写）；模型名与采样 / 协议 / 计价等远程参数对 CLI 无意义，
  表单按形态隐藏且不提交。工作目录取自智能体事实（`agent.config` 的 `workdir`），不在
  provider 配置里；CLI 侧会话续谈按智能体隔离，落在智能体事实流的
  `model.cli_session` 私有事实里。
- **本地模型**：`kind = local`（宽读兼容旧值 `local_model`），**预留**——引擎托管
  未实现（原 `engine` 插件与 `engine_control` 契约已退役），只保留模型文件字段与
  表单入口。

插件提供两个端口：

- `model`：带工具声明与流式事件的主模型调用。
- `model.assist`：一次性辅助问答，不带工具、不写智能体历史、不写展示流。

`project_tools` 路由负责当前轮 wire 别名投影与碰撞拒绝。

## 协议与配置

内置协议为 `openai_chat`、`openai_responses`、`anthropic_messages`、`gemini_api`。
未知协议在注册或调用时明确失败，不静默回退为另一协议。

- provider 配置与 CRUD 位于 `<根>/model`；provider 明细是资源，默认 provider 在 `PLUGIN.yml`。
- `ModelProvider` 是插件私有执行契约，实现体两个：`BoundProvider`（http 型，HTTP + SSE）与
  `StdioProvider`（stdio 型，CLI 进程）；不向其它插件公开为第二套模型协议。
- 智能体生效配置按“`model_adr` 选择 > 默认配置 > 首个启用配置”解析；公共请求、智能体 metadata 和选项值只传完整 `model_adr`，解析只发生在 model owner 内。
- `PLUGIN.yml/default_provider_id` 是 owner 内部的显式默认条目键，不跨插件；失效时不停改磁盘指针，而是由启用项
  按 id 排序计算有效默认。因此停用、删除或重建同一 id 后，运行期与重启后的有效默认一致。
- 单次请求偏好按“有效 `model_adr` > 本次智能体生效者”解析；空值、未知地址或停用配置回落到智能体生效者。
- 没有有效 provider 时不登记模型端口或能力，调用点响亮失败，不猜测替代模型。

## Provider 配置写入

- 新建提交完整配置；编辑既有 Provider 提交顶层补丁，省略字段保留，显式字段替换。
  读、合并、原子写在单文件存储的同一串行边界内完成；注册表与内存镜像也在释放该锁前
  发布，删除走同一边界，避免并发写/删让磁盘与运行期视图分叉。启动加载与显式默认动作也加入
  同一存储变更锁；磁盘提交后的发布不可被调用方取消。
- 地址中的 id 是身份权威；请求中的 `id` 不改变落点。未知扩展键保留，`skip_validation`
  等控制键不落盘。
- `api_key` 的缺省、`null` 与空串都表示保留现有密钥；通用 `read` 返回空投影，执行时
  仍使用存储中的真实凭据。前端密码控件不是安全边界。
- 「测试连接」携带当前表单草稿，按补丁语义合并后只验证、不落盘；成功回执带模型名、
  协议与实测耗时，前端持续展示结果，字段变化或切换详情后作废旧回执。探测的等待上限取
  Provider 的 `timeout_secs`（封顶 120s）：本地推理端冷加载首响可达十几秒，短于它的
  固定超时会把可用端点评成网络故障；传输层错误带上原因链（超时 / 连接被拒），
  不只给一句 `error sending request`。「跳过校验保存」
  经 `save` 动作提交 `{ payload: { fields, skip_validation } }`，落盘后回传新 adr。
- 「设为默认 Provider」先验证目标存在且启用，再持久化 `PLUGIN.yml/default_provider_id`，
  落盘成功后才发布运行期指针并广播所有发生默认标记变化的 Provider 节点。显式指针失效时
  按启用项 id 排序计算有效默认，不把回落结果回写成第二份持久权威；重启后重算一致。

## 流式语义

- OpenAI Chat 固定发送 `stream_options.include_usage=true`。
- Anthropic 的 cache token 计入 input；Gemini 的 thoughts token 计入 output。
- 只有瞬时传输失败且未超过 3 次重采样时重试；重采样会调整 temperature，最多 1.0。
- 重试复用已收口节点 id，并撤销播种但未触碰的工具槽位。
- 非 length 原因的空流属于瞬时失败；length 截断是非瞬时失败；reasoning 内容不算空流。
- `model.assist` 的 wire 名以 Agent 结尾时，请求补一条用户侧收束指令。

## 工具投影与限制

- 内部工具身份与模型侧 wire name 分离。字符集规则只在 `src/tool_projection.rs` 中实现。
- 非 wire 字符替换为 `__`；映射不保证单射。同一 wire name 的多个内部身份在请求成形前整组拒绝。
- 智能体只转交候选身份和投影结果，不在 agent 中复制协议字符集规则。
- 插件不保存跨轮工具别名；别名只属于当前轮快照。
- 审批与工具执行归 tool 端口；模型输出的 `approved` 等参数不构成授权。

## CLI 服务（stdio）

- 进程内直调：`round_trip` 把智能体消息拍平成 prompt（工具表不透传），按家族旗标拉起
  CLI，stdout 逐行灌进与 http 型**同一条** SSE 解析管道（`parse_sse_stream` +
  `openai_chat` 解析器），终答事实、流式帧、中止语义同源。
- prompt 走位置参数，超过 8000 字符或落在 `.cmd` / `.bat` 垫片上时改走 stdin。
- 每请求超时（`timeout_secs`）即 kill 进程树；客户端断连即 kill；插件停止即清全部子进程。
- 连接校验只核 `executable` 可解析（留空按家族候选探测；含 Windows 垫片查找），
  不做完整 CLI 调用。

## 本地模型（预留）

- `kind = local` 只是资源面占位：模型文件字段（`local_model_url` / `local_model_path`）
  与表单入口保留，引擎托管、下载、加载 / 卸载动作均已移除（DE-066 §7）。

## 测试入口

```sh
cargo test -p symbio-plugin-model
```

测试覆盖四种协议、流式事件与用量、provider 解析、空流重试、`model.assist`、wire 投影碰撞与端口债务。
核心实现位于 `src/model_providers.rs`、`src/bound_provider.rs`、`src/assist.rs` 与 `src/tool_projection.rs`。
