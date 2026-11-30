---
kind: design
id: crates/symbio-plugin-chat/README
title: 通用群聊插件
status: active
created: 2026-11-30
impl: done
---

# 通用群聊插件

提供房间、成员、消息和实时进展的统一 VDFS 机制。本插件不识别智能体，也不驱动任何成员工作。

## 资源与动作

- `<根>/chat/room.json`：房间及动态参与方清单。
- `<根>/chat/<房间>/room.json`：房间、成员、消息和进展快照。
- `create`、`send`、`join`、`leave`、`progress`、`update`：房间动作。
- 删除完整房间节点会递归移除消息、进展和 `participant_data` 扩展数据。

消息按单调 `seq` 排序。扩展数据位于 `participant_data/<principal id 的十六进制>/`，节点形状与消息一致，可由通用界面展示。

## 参与方接入

插件经父容器提供 `participants/list`，返回 `principal`、`source_plugin`、`detail_ref` 和成员策略。`principal` 只有身份呈现字段，不包含类型。`detail_ref` 是成员详情页的唯一地址来源。

每条消息提交后，房间内各来源插件收到 `notify`；房间删除后收到 `room_deleted`。通知只携带 `room_id`，成员自行读取历史并决定是否行动。通知异步且有界，单个来源故障或挂起不会阻塞消息提交；参与方发现也逐来源隔离。

## 边界

成员发送与进展更新由受信宿主路由调用；`principal_id` 是协议字段，不是凭证。插件间只经父容器路由、VDFS 和事件交互，不存在 Rust 编译依赖。
