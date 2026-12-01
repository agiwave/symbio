---
kind: design
id: crates/symbio-plugin-agent/README
title: 协同智能体插件
status: active
created: 2026-11-30
impl: done
---

# 协同智能体插件

管理多个协同智能体（每个智能体一个目录），并作为群聊参与方自行决定是否回复。

## 资源与默认成员

**每个智能体就是一个目录**：`<根>/agent/<id>/`。

- `agent.json`：名称、介绍、每轮指令、启用与自动回复开关；`id` 由目录名回填。
- `state.json` / `conversation/` / `attachments/`：这个智能体自己的对话状态与内容。
- 首次启动幂等创建默认 `assistant` 目录；默认成员不可删除。
- `participants/list` 只公开启用成员，身份为 `agents/<id>`，不向 chat 协议添加类型字段。
- **会话选项**：在 `traverse(available_options)` 贡献 `agent_id` 字段（号段 20），候选来自本插件的成员清单；会话把它落成 `metadata.agent_id`。

## 群聊轮次

收到 `notify` 后读取房间快照，按房间与成员串行调度。自定义指令与有界历史拼入本轮提示词；成员自行回复或输出 `[NO_REPLY]`。自己的消息不触发新轮次，运行期间的新消息在结束后续跑。水位只在轮次成功后推进，启动时扫描未完成房间恢复回复。

每轮通过通用 `model` / `tool` 端口独立执行模型—工具循环：agent 构造事实输入、发现工具、绑定本轮权限并写工作消息。共享事实词汇保留历史 `session.*` 名称，但执行不调用 session 插件，也不创建 session 地址。

工作消息持久化在 `<根>/chat/<room_id>/participant_data/<hex(principal)>/work.stream/`，成员详情指向该稳定目录。chat 以通用 `.stream` / `.message` 约定投影目录与消息，前端按 `stream` 渲染消息和参与角色。进展与水位仍写入房间扩展区；房间删除只取消在飞任务，工作目录由 chat 随房间一并删除。

## 边界

本插件只依赖插件 API，经父容器、VDFS、通用端口与 chat 交互；与 session 无运行依赖。身份使用 `agents/<id>`，本轮授权通过 `PortExecContext::bind_authority` 的进程内绑定生命周期收口，不借用 session 主体。
