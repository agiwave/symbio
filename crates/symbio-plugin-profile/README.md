---
kind: design
id: crates/symbio-plugin-profile/README
title: 我的资料插件
status: active
created: 2026-11-30
impl: done
---

# 我的资料插件

管理当前用户的名称、介绍和头像，并向群聊提供固定成员 `me`。

## 资源与参与方

- `<根>/profile/me/profile.json`：名称与介绍。
- `<根>/profile/me/avatar`：头像；就是一张二进制资源，标准 `vdfs.write`（`b64` + `mime`）即可覆盖，最大 2 MiB，仅允许 PNG、JPEG、GIF、WebP（按内容魔数校验）。
- `<根>/profile/participants`：只读子集合，只有一个 `me` 节点；它设置 `auto_join=true`、`required=true`、`removable=false`，因此自动加入每个房间且不可移除。

资料更新不会把请求中的身份写进协议；固定成员身份由插件持有。
