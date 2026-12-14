import './_selfrun.mjs';
// T65 VDFS 网络读取：`vdfs_read` 的 http/https 只读 GET 与 `web_search` 共用守卫 ·
// 本地目标被拒 · 拒绝发生在发请求之前。
//
// ## 这条用例补的是什么
//
// 原 `web_fetch` / `http_request` 已物理删除，http/https 内容读取并入 `vdfs_read`。
// 网络分支只做 GET、无 body、无自定义 header，风险等级对齐原 `web_fetch`（Low）；
// 真正高危的任意方法 + body 外发能力随 `http_request` 一起退场。本用例钉住两件事：
//
// 1. `vdfs_read` 确实在模型工具面上，`web_fetch` / `http_request` 不在；
// 2. 模型给的 URL 仍走同一套 SSRF / URL 判据——本地靶子被拒，且靶子零请求留痕。
//
// ## 靶子为什么是本地 mock
//
// 守卫不允许打本地/私网地址，所以靶子不是用来回包的，而是用来证明**没有出网**：
// `/_health` / `/_requests` 是控制面，业务请求留痕必须为零。错误文案可以照抄，
// 留痕不能——把校验挪到 `send()` 之后，文案一字不变而请求已经打到内网。
//
// ## 为什么不再测 file:// 的 scheme 拒绝
//
// `vdfs_read` 按 path 前缀分流：只有 `http://` / `https://` 才进入网络分支，
// `file://` 会按普通文件路径处理。因此非法 scheme 的判据改由 URL 凭据形态覆盖：
// `http://user:pass@example.com/` 进了网络分支，在解析前被共享 URL 形状判据拒绝，
// 不会触发 DNS，也不会出网。
import {
  modelAdr, agentAdr,
  MockLlm,
  MockHttp,
  makeHomedir,
  dialogFaceOff,
  cleanupHomedir,
  nextPort,
  startLongLivedCli,
  subscribeAgentRealtime,
  sendAndSettle,
  createAgent,
  waitFor,
  readAgentMessages,
  assert,
  assertEq,
  defineCase,
  providerConfig,
  PROVIDER_ID,
  assertTranscriptInvariants,
  msgTypeOf,
} from '../helpers.mjs';

const AID = 'e2e-t65';

/** gateway 入站配置（读出口与实时面都经它）。 */
function gatewayConfig(port) {
  return {
    inbound_enabled: true,
    inbound_protocol: 'http',
    inbound_bind: '127.0.0.1',
    inbound_port: port,
    inbound_token: '',
    inbound_readonly: false,
  };
}

export default defineCase(
  'T65 VDFS 网络读取：vdfs_read 对本地目标的 SSRF 拒绝（拒绝先于发请求）· URL 凭据被拒',
  async () => {
    const http = await new MockHttp({ port: nextPort() }).start();
    const PAGE = http.url('/page');

    const llm = await new MockLlm([
      {
        id: 'read-local',
        match: '取一下那个页面',
        once: true,
        toolCalls: [{ id: 'c1', name: 'vdfs_read', arguments: { path: PAGE } }],
      },
      // 工具结果轮：`afterTool` 优先池 + `once`，避免恢复 prompt 里的首句反复命中。
      {
        id: 'read-credentials',
        afterTool: true,
        once: true,
        toolCalls: [
          {
            id: 'c2',
            name: 'vdfs_read',
            arguments: { path: 'http://user:pass@example.com/' },
          },
        ],
      },
      { id: 'final', afterTool: true, content: '外取面跑完了。' },
    ]).start();

    const GATEWAY_PORT = nextPort();
    const hd = makeHomedir({
      providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
      pluginConfigs: {
        gateway: gatewayConfig(GATEWAY_PORT),
        ...dialogFaceOff(),
      },
    });

    const cli = startLongLivedCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      agentAdr: agentAdr(AID),
      modelAdr: modelAdr(PROVIDER_ID),
      gatewayPort: GATEWAY_PORT,
    });

    let rt = null;
    try {
      await cli.waitGatewayReady();
      rt = await subscribeAgentRealtime(cli, { agentAdr: agentAdr(AID), gatewayPort: GATEWAY_PORT });
      await createAgent(cli, AID, { workdir: hd.workdir, mode: 'auto' });
      await sendAndSettle(cli, rt, '取一下那个页面');

      // ── 证据①：三轮请求 = 用户轮 + 两轮工具结果回灌；工具面完成搬家 ─────────
      const reqs = await llm.requests();
      assertEq(reqs.length, 3, `应三次请求（1 用户轮 + 2 工具结果轮），实际 ${reqs.length}`);
      const wireNames = (reqs[0].body.tools ?? []).map((t) => t.function?.name);
      assert(
        wireNames.includes('vdfs_read'),
        `vdfs_read 应注册进模型可见工具面（实际: ${wireNames.join(',')}）`,
      );
      for (const gone of ['web_fetch', 'http_request', 'ask_user']) {
        assert(!wireNames.includes(gone), `${gone} 已物理删除，不该仍在工具面（实际: ${wireNames.join(',')}）`);
      }

      // ── 证据②：SSRF 拒绝指名主机（与 web_search 共用同一判据）─────────────
      const ssrfText = toolResultText(reqs[1]);
      assert(
        ssrfText.includes('127.0.0.1') && /阻止|私有|本地/.test(ssrfText),
        `vdfs_read 打本地主机应被出站守卫拒绝并指名主机（实际: ${ssrfText.slice(0, 400)}）`,
      );

      // ── 证据③：URL 凭据在解析前被拒（不会触发 DNS / 出网）───────────────
      const credText = toolResultText(reqs[2]);
      assert(
        /凭据|用户名|密码|credential/i.test(credText),
        `带用户名密码的 URL 应被共享 URL 形状判据拒绝（实际: ${credText.slice(0, 400)}）`,
      );

      // ── 证据④：拒绝发生在发请求之前──────────────────────────────────────
      const seen = (await http.requests()).filter((r) => !r.path.startsWith('/_'));
      assertEq(
        seen.length,
        0,
        `被守卫拒绝的请求不得打到靶子（实际: ${seen.map((r) => r.path).join(',')}）`,
      );

      // ── 证据⑤：转写落格，两次工具调用都终态化────────────────────────────
      const msgs = await readAgentMessages(cli, AID);
      assertTranscriptInvariants(msgs, 'T65');
      const calls = msgs.filter((m) => msgTypeOf(m) === 'tool_call');
      assertEq(
        calls.map((c) => c.meta?.tool_name).join(','),
        'vdfs_read,vdfs_read',
        '工具名与顺序应保持',
      );
      for (const c of calls) {
        assertEq(c.status, 'completed', `tool_call(${c.meta?.tool_name}) 终态应为 completed`);
      }
    } finally {
      rt?.close();
      cli.stop();
      llm.stop();
      http.stop();
      cleanupHomedir(hd);
      await waitFor(() => !process.getActiveResourcesInfo().includes('ProcessWrap'), {
        what: '长驻 CLI / mock-llm / mock-http 子进程退出',
      });
    }
  },
);

/** 取「本轮工具结果回灌」的那条 `role=tool` 消息正文（取最后一条）。 */
function toolResultText(req) {
  const msgs = req?.body?.messages ?? [];
  const tool = [...msgs].reverse().find((m) => m.role === 'tool');
  if (tool) return typeof tool.content === 'string' ? tool.content : JSON.stringify(tool.content);
  return '';
}
