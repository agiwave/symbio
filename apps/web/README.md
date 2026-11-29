---
kind: guide
id: apps/web/README
title: Symbio Web 交付物
status: active
created: 2026-11-28
---

# Symbio Web 交付物

纯浏览器运行的 Symbio 前端。与桌面端、CLI serve 共用 [`packages/ui`](../../packages/ui) 的 Vue 实现，
三者的差异只在 transport 注入：

- **desktop**（`apps/desktop`）：轻量启动器拉起 CLI serve，浏览器同源 HTTP 连本机后端；
- **cli serve**（`apps/cli`）：同源 HTTP 连本机 CLI 后端；
- **web**（本包）：browser 环境，可选经 HTTP 连接远端 `symbio-cli serve`；无后端时读类走
  `packages/ui/src/services/fallback.ts` 的兜底，页面仍可交互。

## 构建

```
npm run build   # 产物在 packages/ui/dist，纯静态可部署
```

Vue 实现不在这里维护：改界面去 `packages/ui/src`。

## 部署响应头

外部静态托管不会自动继承 CLI / Tauri 的 CSP。发布前必须给 HTML、JS、CSS 等所有响应
加上同一条 `Content-Security-Policy`，并与源码保持一致：

```text
default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data: blob: http: https:; connect-src 'self' http: https: ws: wss:; font-src 'self' data:; media-src 'self' blob:; object-src 'none'; frame-src 'none'; worker-src 'none'; manifest-src 'self'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'
```

不要在 HTML 中加入内联脚本或内联样式来绕过策略；首屏主题初始化由同源
`theme-init.js` 负责。HTTP(S) 图片与 WS(S) 连接是产品明确支持的远端能力，收窄部署环境时
可进一步限制来源，但不得放宽脚本或样式执行边界。
