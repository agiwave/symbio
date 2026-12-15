---
kind: design
id: crates/symbio-plugin-chat/README
title: 通用群聊插件
status: active
created: 2026-11-30
impl: done
---

# 通用群聊插件

提供房间、成员与消息的统一 VDFS 机制。本插件不识别智能体，也不驱动任何成员工作。

## 资源与动作

- `<根>/chat/room.json`：房间及动态参与方清单。
- `<根>/chat/<房间>/room.json`：房间资源（标题、成员、末序号）；`vdfs.read` 时投影为含消息的快照。
- `<根>/chat/<房间>/attachments/`：消息里的图片（只读目录）。
- `create`、`send`、`join`、`leave`、`update`：房间动作；房间清单走标准 `vdfs.read`。
- 房间的快照、处理进度与成员工作流地址均以完整 `room_adr` 标识房间；工作流地址、状态地址与当前处理进度（`processed_seq`）都作为成员属性（`work_ref` / `state_ref` / `processed_seq`）随快照返回，调用方不解析房间地址或拼接内部路径。
- `send` 的载荷包含 `text`、`principal_adr`（发送者）、`quote`（被引用消息的记录 `id`）与
  `mentions`（被 @ 的成员主体地址）。群聊插件只提供这条**与发言者类型无关**的接口：
  智能体、Telegram 等通道各自适配，插件不为某一种发言者提供工具。
- **自己最近发过的相同消息只落一条**：同发送者、同正文、同引用、同点名的消息出现在
  自己最近 `DEDUPE_RECENT_SELF_MESSAGES`（8）条之内时，`send` 返回校验错误而不是追加
  第二条。模型的重复调用、通道重试与界面双击因此得到同一结果；真实模型上还见过隔着
  几条把同一段派活再发一遍，只看紧邻的一条挡不住。
- **点自己不保留**：`mentions` 里的发送者本人会被去掉——自己不是自己的接手方，留着只会
  把一条回执伪装成一次派活（真实模型上出现过接手者把收到的点名原样回指自己）。
- **加入位置就是历史边界**：首次加入及离开后重新加入时，成员处理进度初始化为房间当前 `last_seq`，
  不回放加入前的广播；重复加入和持续保留的成员不重置进度。成员集合写入与房间整体成员写面
  都遵守这一语义，加入与发送在同一房间锁内串行。
- **成员是集合项**：加入 = 向 `<房间>/members` 写入 `principal_adr`（回执给出成员资源地址），
  退出 = 删除该成员地址；两者都是标准 `vdfs.write` / `vdfs.delete`，不再有专用动作。
- **处理进度是资源**：`participant_data/<键>/agent-state.json` 可读可写，内容只有 `{last_seq}`，
  表示成员在本房间已消费到的消息序号（不是人类已读回执）；节点自述 `last_seq` 属性与写入契约，
  写入由 owner 取新旧较大值，所以「只前进」不靠调用方自觉。快照与成员节点把当前值投影为
  `processed_seq`，调度方读快照即可，不必再读一次正文。
- 删除完整房间节点（标准 `vdfs.delete`）会递归移除消息、附件和 `participant_data` 扩展数据。

消息按单调 `seq` 排序。消息可以带正文、图片或两者（`send` 的 `images` 是一次上行，落盘后变成 `attachments/<消息 id>-<序号>.<ext>`，消息里只留地址 / MIME / 大小的引用）——房间是目录，图片就是目录里的文件，于是「读一份工作区」的体积不随图片数量增长。扩展数据位于房间 owner 管理的 `participant_data/` 内，调用方从房间快照的成员属性 `work_ref` 取得详情地址，不自行从主体地址推导目录。以 `.stream` 结尾的目录投影为只读**文件节点**（`ext=stream`）——目录优先于扩展名，只有文件形态才能进入三栏右栏按 `ext` 分发；其内部 `.message` 文件投影为 `ext=message`，结构进入节点 attributes，`content` 文本通过 `read` 返回。chat 不解释这些消息的角色或业务，只提供与房间同生命周期的通用存储。

## 参与方接入

来源插件在根下投影一个只读子集合 `<根>/participants`（如 `vap://agent/participants`、`vap://profile/participants`）。chat 对每个来源发标准 `vdfs.read` 取子项，节点属性带 `principal_adr`、`source_plugin`、`detail_ref` 和成员策略；字段映射的唯一 owner 是契约模块 `participant`。没有这个子集合的来源没有候选，静默跳过。

每条消息提交后，房间内各来源插件收到 `notify`。通知只携带 `room_adr`，成员通过房间地址上的 owner 动作读取历史并决定是否行动。通知异步且有界，单个来源故障或挂起不会阻塞消息提交；参与方发现也逐来源隔离。

## 边界

成员发送由受信宿主路由调用；`principal_adr` 是协议字段，不是凭证。调用方
必须自行用可信身份填充它（例如智能体工具取上下文里的主体地址），不接受模型自报。插件间只经父容器路由、VDFS 和事件交互，不存在 Rust 编译依赖。
