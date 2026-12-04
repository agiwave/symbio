---
kind: task
id: T-383-principal_adr与残留清扫
title: 主体地址命名与剩余标识分类清扫
status: todo
created: 2026-12-04
track: arch
prio: next
parent: T-377-资源地址统一SPRINT
---

# 主体地址命名与剩余标识分类清扫

## 内容

实际表示地址的 Principal.id / principal_id 统一为 principal_adr，同步 mentions、事件、鉴权和前端。逐条分类 session/chat/channel/conversation 等剩余词；外部平台句柄和记录内部 id 保留，本系统会话地址纳入 agent_adr。

## 处理过程

待实施。
