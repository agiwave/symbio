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
- `<根>/chat/<房间>/attachments/`：消息里的图片（只读目录）。
- `create`、`send`、`join`、`leave`、`progress`、`update`：房间动作。
- 房间的创建、列表、快照、水位与 `work_ref` 动作均以完整 `room_adr` 标识房间；调用方不解析房间地址或拼接内部路径。
- `send` 的载荷包含 `text`、`principal_adr`（发送者）、`quote`（被引用消息的记录 `id`）与
  `mentions`（被 @ 的成员主体地址）。群聊插件只提供这条**与发言者类型无关**的接口：
  智能体、Telegram 等通道各自适配，插件不为某一种发言者提供工具。
- **紧邻的完全相同消息只落一条**：同发送者、同正文、同引用、同点名的消息紧接在自己
  上一条之后时，`send` 返回校验错误而不是追加第二条。模型的重复调用、通道重试与界面
  双击因此得到同一结果；中间插了别的消息后再发同样的话仍然允许。
- 删除完整房间节点会递归移除消息、进展、附件和 `participant_data` 扩展数据。

消息按单调 `seq` 排序。消息可以带正文、图片或两者（`send` 的 `images` 是一次上行，落盘后变成 `attachments/<消息 id>-<序号>.<ext>`，消息里只留地址 / MIME / 大小的引用）——房间是目录，图片就是目录里的文件，于是「读一份工作区」的体积不随图片数量增长。扩展数据位于房间 owner 管理的 `participant_data/` 内，调用方通过 `work_ref` 动作取得详情地址，不自行从主体地址推导目录。以 `.stream` 结尾的目录投影为只读**文件节点**（`ext=stream`）——目录优先于扩展名，只有文件形态才能进入三栏右栏按 `ext` 分发；其内部 `.message` 文件投影为 `ext=message`，结构进入节点 attributes，`content` 文本通过 `read` 返回。chat 不解释这些消息的角色或业务，只提供与房间同生命周期的通用存储。

## 参与方接入

插件经父容器提供 `participants/list`，返回 `principal`、`source_plugin`、`detail_ref` 和成员策略。`principal` 只有身份呈现字段，不包含类型。`detail_ref` 是成员详情页的唯一地址来源。

每条消息提交后，房间内各来源插件收到 `notify`；房间删除后收到 `room_deleted`。通知只携带 `room_adr`，成员通过房间地址上的 owner 动作读取历史并决定是否行动。通知异步且有界，单个来源故障或挂起不会阻塞消息提交；参与方发现也逐来源隔离。

## 边界

成员发送与进展更新由受信宿主路由调用；`principal_adr` 是协议字段，不是凭证。调用方
必须自行用可信身份填充它（例如智能体工具取上下文里的主体地址），不接受模型自报。插件间只经父容器路由、VDFS 和事件交互，不存在 Rust 编译依赖。
