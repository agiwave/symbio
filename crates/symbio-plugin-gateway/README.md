---
kind: design
id: crates/symbio-plugin-gateway/README
title: Gateway 插件
status: active
created: 2026-09-09
impl: done
---

# Gateway 插件

入站网关：把 HTTP/WebSocket 客户端请求适配为插件路由调用，是三端前端与外部接入 Symbio 的统一入口。

## 路由

端点清单见 `docs/004-ref/003-ROUTES.md` §入站网关端点（**权威**，含逐条路径、鉴权与只读白名单）。
入站面按交付形态分四类——健康检查、一次性调用（对齐 `route_v2`）、WS 长连接（首帧即请求体，
此后双向 `PluginFrame`）、SSE 只读实时面（`event_bus/subscribe` 的包装）；**路径不在此复述**，
避免第二份会漂移的端点表。本插件自身接口**恒走进程内**（in-process），前端不经 HTTP 访问
（`gateway/status` 除外）。

> 「进程内」= 不经 HTTP/WS 传输、由宿主直接调用。这与已删除的 `PluginPayload::Native`
> 变体**无关**——那曾是协议层的一个死变体（见 `docs/003-design/005-协议规范.md` §载荷协议）。

## 机制

- **交付分类**：`classify_payload` 把 `PluginPayload` 的 3 态分成「一次性」（`Data` /
 `Empty`）与「长连接」（`Agent`）——**两个入口共用它**，各自只保留真差异（HTTP 把
 `Agent` 折叠为最后一帧、WS 双向转发；`Empty` 在 HTTP 写 `null`、在 WS 直接关连接）。
 从前这段分类在两个入口各写一遍，漏改一处就出现「HTTP 能调、WS 不能调」这类不对称。
- **协议转换**：HTTP body → `PluginInvokeRequest`（`path`/payload/AGENT_ID——`path` 从 metadata 提取为 `route` 的路径参数），响应 → `PluginInvokeResponse<PluginPayload>`。
- **流式**：WS 场景下把 `Agent(PluginChannel)` 帧逐条推送（智能体需双向通道）；SSE
  （`GET /api/v1/events`）只做单向只读的同构包装，帧形状不变。两端在连接结束时都
  **主动取消**通道的 cancel 令牌——只 drop 通道不会让 `event_bus` 的反注册任务触发。
- **入站边界**：有效令牌或同源证据赋予 Manager，其余请求为外部 Model；Model 在 Runtime 分发前只放行公开聊天面（根地址、事件订阅、智能体域读/监听与收件箱文本写入），metadata 清洗为固定来源，实时帧按智能体域过滤。内部 worker / 子智能体的 Model 语义不变。令牌只走 `Authorization`（浏览器 WS 走子协议 `bearer.<token>`，握手只回选
 `symbio.v1`），不接受查询串令牌；`inbound_max_connections` 经 `Semaphore` 在 `accept`
 之前取配额（背压交给内核队列）；`POST /api/v1/invoke` 的 `Idempotency-Key` 在分派前登记，
 重复即 409、失败释放。语义与理由见本插件专题设计 `src/docs/114-HTTP入站网关.md` §5.1.1 / §5.2 / §6。
- **鉴权与错误**：错误码遵循 `docs/004-ref/002-ERROR_CODES.md`。

## 关联

- 专题设计（实现锚点与完整语义）：`src/docs/114-HTTP入站网关.md`
- 数据流转：`docs/003-design/003-数据流与调用链.md`
