---
kind: design
id: crates/symbio-plugin-agent/README
title: 协同智能体插件
status: active
created: 2026-11-30
impl: done
---

# 协同智能体插件

管理多个协同智能体，并作为群聊参与方自行决定是否回复。既有 `session` / `subagent` 行为不变。

## 资源与默认成员

- `<根>/agent/agents.json`：只读定义清单。
- `<根>/agent/<id>/agent.json`：名称、介绍、每轮指令、启用与自动回复开关。
- 首次启动幂等创建默认 `assistant`；默认成员不可删除。
- `participants/list` 只公开启用成员，身份为 `agent:<id>`，不向 chat 协议添加类型字段。

## 群聊轮次

收到 `notify` 后读取房间快照，按房间与成员串行调度。自定义指令与有界历史拼入本轮提示词；成员自行回复或输出 `[NO_REPLY]`。自己的消息不触发新轮次，运行期间的新消息在结束后续跑。水位只在轮次成功后推进，启动时扫描未完成房间恢复回复。

每轮复用 `<根>/session/<稳定命名 id>`，遵循创建、订阅、watch、写 inbox、等待离开 `working` 的既有协议。进展写入房间扩展区的 `agent-state.json` 水位与 `progress`；详情指向对应命名 session。房间删除会取消在飞轮次并清理这些会话。

## 边界

本插件只依赖插件 API，经父容器、VDFS 和事件与 chat/session 交互，不依赖二者的 Rust 实现。
