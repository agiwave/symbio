---
kind: design
id: crates/symbio-plugin-web/README
title: Web 插件
status: active
created: 2026-09-09
impl: done
---

# Web 插件

Web 工具集：提供网络检索能力，经 `traverse` 向智能体贡献工具。

## 工具

| 工具 | 说明 |
|------|------|
| `web/web_search` | 网络搜索 |

> **内容读取与通用 HTTP 请求已精简**：http/https 的只读 GET 抓取并入 `vdfs_read`
> （给它一个 URL 即可）；能带 body/自定义方法的 `http_request` 整体移除。
> 网络检索仍在本插件，`web_search` 的上游请求走共享出站守卫。

> 清单以 `docs/004-ref/003-ROUTES.md` §Web 插件为准（**权威**）；此处仅列机制相关的简表。

## 机制

- 与 local 插件同构：经 `traverse` 注册 Capability，agent 收集后进入模型工具定义。
- 结果为纯文本/JSON 回传，超大结果由 agent 侧压缩守卫处理。

## 出站守卫与配置

- **同一套地址判据**：出站守卫住在共享层 `symbio_providers::net`，本插件的 `web_search`
 与 `vdfs` 插件的 `vdfs_read` 共用——拦回环、私有网段、链路本地与云元数据地址
 （按 IP 语义判定，含 IPv4-mapped IPv6），且都要求 `http` / `https` scheme。
 判据只有一份，两个插件都不能私自复制。
- **超时**：`web_search` 读 `web_timeout`，单次请求逐次取值——保存配置后立即生效，
 不需要重载插件。配置定义见 [001-CONFIGURATION](../../docs/004-ref/001-CONFIGURATION.md "RE-001-CONFIGURATION")。

## 关联

- 工具收集管线与结果守卫由宿主经端口提供；本插件只经 `traverse` 交出能力行
