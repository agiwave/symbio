// CSP 的单一事实源：vite.config.ts（开发 / preview 响应头）与 release-check 回归
// 测试（对照 Tauri 与 CLI 运行时的 CSP 防漂移）都从这里读。刻意不写成 .ts：
// 回归测试用裸 node 直接 import，而发行版 node 可能没有编译进 TS 支持
// （ERR_NO_TYPESCRIPT），.ts 会让「CSP 不漂移」这条判据本身跑不起来。
export const csp = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data: blob: http: https:; connect-src 'self' http: https: ws: wss:; font-src 'self' data:; media-src 'self' blob:; object-src 'none'; frame-src 'none'; worker-src 'none'; manifest-src 'self'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'"

// 开发态只放开样式内联（HMR 注入），其余与生产逐字一致。
export const devCsp = csp.replace("style-src 'self'", "style-src 'self' 'unsafe-inline'")