import './_selfrun.mjs';
// T116 CLI 内嵌前端：`symbio-cli serve` 默认从二进制内嵌的 packages/ui/dist 提供 UI。
//
// 判据取「另一侧的观测」而不是读源码：
// 1. 从**不含 dist 的临时 cwd** 启动 serve（也不传 --frontend-dist）——若仍从磁盘
//    相对路径取产物，这里必然 404；能返回 index.html 就证明资源在二进制里。
// 2. 取 UI 引用的 JS 资源，确认 MIME 与内容非空（内嵌表不是只有空壳 index）。
// 3. SPA 回退：任意前端路由仍返回 HTML，不是 JSON 404。
// 4. HTML、打包脚本与 SPA 回退返回同一严格 CSP，首屏主题脚本被真实内嵌。

import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  cliExe,
  makeHomedir,
  cleanupHomedir,
  nextPort,
  assert,
  assertEq,
  defineCase,
} from '../helpers.mjs';

export default defineCase(
  'T116 CLI serve 内嵌前端：不依赖外部 dist 目录也能提供完整 UI',
  async () => {
    const port = nextPort();
    const hd = makeHomedir();
    // 关键：cwd 是一个全新的空目录，既没有 packages/ui/dist 也没有 index.html。
    const emptyCwd = mkdtempSync(join(tmpdir(), 'symbio-e2e-nodist-'));
    const child = spawn(cliExe(), ['serve', '--bind', '127.0.0.1', '--port', String(port), '--homedir', hd.homedir], {
      cwd: emptyCwd,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let stderr = '';
    child.stderr.on('data', (d) => { stderr += d.toString(); });
    const base = `http://127.0.0.1:${port}`;

    try {
      // 等 serve 就绪
      const deadline = Date.now() + 20_000;
      let ready = false;
      while (Date.now() < deadline) {
        try {
          const r = await fetch(`${base}/api/v1/health`);
          if (r.ok) { ready = true; break; }
        } catch { /* 尚未监听 */ }
        await new Promise((r) => setTimeout(r, 100));
      }
      assert(ready, `serve 未在 20s 内就绪；stderr: ${stderr.slice(-500)}`);

      const index = await fetch(`${base}/`);
      assertEq(index.status, 200, '内嵌 index.html 应返回 200');
      assert((index.headers.get('content-type') ?? '').includes('text/html'), 'index 应为 HTML');
      const csp = index.headers.get('content-security-policy') ?? '';
      assert(csp.includes("default-src 'self'"), '内嵌 HTML 应返回 CSP');
      assert(csp.includes("script-src 'self'"), 'CSP 应只允许同源脚本');
      assert(!csp.includes('unsafe-inline') && !csp.includes('unsafe-eval'), 'CSP 不应放行内联脚本或 eval');
      const html = await index.text();
      assert(html.includes('<div id="app"></div>') || html.includes('id="app"'), '内嵌 index 应含应用挂载点');
      const theme = await fetch(`${base}/theme-init.js`);
      assertEq(theme.status, 200, '首屏主题初始化脚本应被内嵌并提供');
      assert((await theme.text()).includes('symbio.appearance'), '首屏主题初始化脚本内容不完整');
      assertEq(theme.headers.get('content-security-policy'), csp, '静态资源应使用同一 CSP');
      assertEq(theme.headers.get('cache-control'), 'no-cache', '未哈希的主题脚本升级后必须重新校验');

      // 从 HTML 里取一个真实 JS 资源，验证内嵌表提供了完整内容
      const jsRef = /src="\/(assets\/[^"]+\.js)"/.exec(html)?.[1];
      assert(jsRef, '内嵌 index 应引用打包后的 JS 资源');
      const js = await fetch(`${base}/${jsRef}`);
      assertEq(js.status, 200, `内嵌 JS 资源 ${jsRef} 应返回 200`);
      assert((js.headers.get('content-type') ?? '').includes('javascript'), 'JS 资源 MIME 应为 javascript');
      assertEq(js.headers.get('content-security-policy'), csp, '打包 JS 应使用同一 CSP');
      const jsText = await js.text();
      assert(jsText.length > 1000, '内嵌 JS 资源不应为空壳');
      // 群聊不是独立路由：它是三栏工作台里的一个工作区（`ext = room`）。这里验的是
      // 「包里有真实应用代码」——路由表在，群聊工作区也在（不是只验证 SPA 空壳）。
      assert(jsText.includes('vdfs/:dir'), '内嵌包应包含 VDFS 工作台路由，不能只验证 SPA 空壳');
      assert(jsText.includes('还没有消息，先打个招呼吧'), '内嵌包应包含群聊工作区（它是工作台页面，不是独立路由）');

      // SPA 回退：前端路由未命中时仍返回 index，而不是 JSON 404
      const spa = await fetch(`${base}/sessions/any-route`);
      assertEq(spa.status, 200, 'SPA 路由应回退到内嵌 index.html');
      assertEq(spa.headers.get('content-security-policy'), csp, 'SPA 回退应使用同一 CSP');
      assert((await spa.text()).includes('id="app"'), 'SPA 回退应返回应用 HTML');
      // 房间深链同样是 SPA 地址：`/vdfs/chat/<房间>` 由工作台自己读房间地址铺界面。
      const room = await fetch(`${base}/vdfs/chat/demo-room`);
      assertEq(room.status, 200, '房间深链应回退到内嵌前端');
      assert((await room.text()).includes('id="app"'), '房间深链应返回应用 HTML');
    } finally {
      child.kill();
      try {
        rmSync(emptyCwd, { recursive: true, force: true });
      } catch {
        // Windows 上 libuv 句柄拆除比进程退出慢（同 cleanupHomedir），留给系统临时目录清理。
      }
      cleanupHomedir(hd);
    }
  },
);
