---
kind: design
id: crates/symbio-plugin-telegram/README
title: Telegram 插件
status: active
created: 2026-07-20
impl: done
---

# Telegram 插件

Telegram Bot 集成插件：长轮询收发与"继续会话"交互。

## 功能特性

- 消息发送与接收
- 命令处理
- 多会话管理

## Actions

| Action | 说明 |
|--------|------|
| `send` | 发送消息 |
| `get_updates` | 获取更新（长轮询） |
| `set_chat_id` | 设置当前会话 chat id |
| `start_listener` | 启动消息监听 |
| `stop_listener` | 停止消息监听 |
| `status` | 查询 Bot 状态 |

> 清单以本 README 与 `plugin.rs` 的 `route` / 动作表为准（**权威**）。

## 怎么被调用

这些运维动词是**模块内部面**，不是对外开放接口：外部 Model 在入口白名单被拒，
前端零使用，调用方只有 CLI 运维与 e2e。管理走**配置表单**——`PLUGIN.yml` 的
`chat_id` 等字段经通用 `vdfs.read` / `vdfs.write` 动作读写，监听器启停是运行态控制。
（审计报告里的 `refs=0` 只统计仓内调用方；网关转发只证明地址可达，不改变契约归属。）

监听器收到消息后要调会话，走的是 **`ctx.parent` → `parent.route(path, ctx)`**（绝对地址由容器分发）。
**不要**按值持有 agent 实例——`docs/003-design/006-插件路由与地址.md` 规则五，守卫 E-007 会拦。

调用的**形状**是「地址面入队 + 实时面取答复」，唯一实现在
`crates/symbio-plugin-telegram/src/round.rs`：

```text
vdfs.root → 根地址（唯一的「不给地址」入口）
vdfs.write <会话> → 建会话 / 落运行选项（一次写就是 upsert）
订阅总线 + vdfs.watch → 开实时面（两步缺一不可，且先于入队以免丢首帧）
vdfs.write <会话>/inbox → 用户消息入队
收帧 …… 智能体节点离开 working → 本轮结束的唯一判据 → 取最后一条已完成的助手正文
```

`agent/chat/send` **不再被本插件使用**：那条路由的 `message` 分支只是入队的薄包装，
回包恒为 `{"status":"accepted"}`，按 `agent_chat::Response` 解析必然失败——这正是
「用户永远收到『无响应』」这条回归缺陷的成因（见 `turn.rs` 的模块文档）。

## 配置

`bot_token` / `chat_id` / `api_base` / `poll_enabled` / `allowed_users` /
`update_offset` 是**可寻址的配置文件**：`<根>/telegram/PLUGIN.yml`（`ext = form`，字段定义随节点
`schema` 下发）。读写走 `vdfs.read` / `vdfs.write`，落盘就是本插件写自己目录里的
那个文件（`PluginConfigFile::apply`）——不再有 `config/get` / `config/set` 路由，
也不再经父插件转发。

`update_offset`（已确认到的 `update_id + 1`）与首次自动捕获的 `chat_id` 是**运行态事实**，
但 owner 仍是这个文件：轮询确认一批更新后整份写回，重启后不重复处理历史更新、
也不丢绑定。设置页保存的是整份配置，因此游标在表单里可见可改（改小 = 主动重放）。

```yaml
# <根>/telegram/PLUGIN.yml（顶层扁平键）
bot_token: "123456:ABC-DEF"
chat_id: "123456789" # 可选；未指定时按会话推送
api_base: "https://api.telegram.org" # 可选；缺省即官方端点（自建 / 代理端点填这里）
poll_enabled: true
allowed_users: [123456789]
update_offset: 0
```
