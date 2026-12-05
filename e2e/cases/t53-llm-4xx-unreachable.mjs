import './_selfrun.mjs';
// T53 LLM 不可用（黑盒）：两类「服务根本没法用」的形态——
// ① 凭证被拒（401，不可重试的错误态）；② 起点压根不可达（端口没人听）。
// 用户视角判据：这一轮得到**可见的失败**并当场收敛（不悬挂、不假成功）；
// 服务恢复后的正常轮照常工作。断言只走用户可见出口。
import {
  agentAdr, modelAdr, MockLlm,
  makeHomedir,
  dialogFaceOff,
  cleanupHomedir,
  runCli,
  nextPort,
  startReadbackCli,
  readAgentMessages,
  waitFor,
  assert,
  defineCase,
  providerConfig,
  PROVIDER_ID,
  assertTranscriptInvariants,
} from '../helpers.mjs';

export default defineCase('T53 LLM 不可用：401 错误态与起点不可达都可见地失败，恢复轮照常', async () => {
  const llm = await new MockLlm([
    { id: 'unauthorized', match: '凭证测试', status: 401, retryAfterSec: null, error: 'mock 注入的 401（凭证无效）' },
    { id: 'answer', match: '恢复测试', content: '回复：服务恢复后的正常回答。' },
  ]).start();
  const GATEWAY_PORT = nextPort();
  // 对话面**必须关掉**：它默认开启 ⇒ 每轮先多打一次 `classify` 请求，而本例的两个
  // 端点都会失败（不可达 / 401），那一次分类请求同样要走完整条退避阶梯，然后按
  // Escalate 把整轮重发一遍——同一份退避付两次。本例判的是「服务不可用时用户看得见
  // 失败并收敛」，与对话面无关，所以这一层不该参与。实测 **38.0s → 20.3s**。
  const hd = makeHomedir({
    providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
    pluginConfigs: {
      ...dialogFaceOff(),
      gateway: {
        inbound_enabled: true,
        inbound_protocol: 'http',
        inbound_bind: '127.0.0.1',
        inbound_port: GATEWAY_PORT,
        inbound_token: '',
        inbound_readonly: false,
      },
    },
  });
  // 起点不可达：把一个克隆 provider 指到本机没有监听的端口（同协议配置）。
  const deadPort = nextPort();
  const hdDead = makeHomedir({
    providers: [{ id: PROVIDER_ID, config: providerConfig(deadPort) }],
    pluginConfigs: {
      ...dialogFaceOff(),
      gateway: {
        inbound_enabled: true,
        inbound_protocol: 'http',
        inbound_bind: '127.0.0.1',
        inbound_port: GATEWAY_PORT,
        inbound_token: '',
        inbound_readonly: false,
      },
    },
  });
  let api = null;
  try {
    // ① 401：不可重试的错误态——立刻给用户可见的失败。
    const r401 = await runCli({ homedir: hd.homedir, workdir: hd.workdir, message: '凭证测试', modelAdr: modelAdr(PROVIDER_ID), agentAdr: agentAdr('e2e-t53'), timeoutMs: 60_000 });
    assert(r401.code !== 0, `401 轮应失败退出（实际 code=${r401.code}）`);
    assert(/401|凭证|密钥|API|错误|失败/i.test(r401.stderr), `401 失败应可见（stderr 头部: ${r401.stderr.slice(0, 300)}）`);

    // ② 起点不可达：连接级失败——同样可见并收敛。
    const rDead = await runCli({ homedir: hdDead.homedir, workdir: hdDead.workdir, message: '起点不可达测试', modelAdr: modelAdr(PROVIDER_ID), agentAdr: agentAdr('e2e-t53-dead'), timeoutMs: 60_000 });
    assert(rDead.code !== 0, `不可达轮应失败退出（实际 code=${rDead.code}）`);
    assert(/错误|失败|error|connect|拒绝|不可达/i.test(rDead.stderr), `连接失败应可见（stderr 头部: ${rDead.stderr.slice(0, 300)}）`);

    // ③ 收敛：两个失败轮之后，转写里没有停在 streaming/pending 的节点。
    api = await startReadbackCli({
      homedir: hd.homedir, workdir: hd.workdir, agentAdr: agentAdr('e2e-t53'), modelAdr: modelAdr(PROVIDER_ID), gatewayPort: GATEWAY_PORT,
    });
    const msgs = await readAgentMessages(api, 'e2e-t53');
    assertTranscriptInvariants(msgs, 'T53');
    const nonTerminal = (msgs ?? []).filter((m) => ['streaming', 'pending'].includes(m.status));
    assert(
      nonTerminal.length === 0,
      `401 轮后不得有停在非终态的节点（实际: ${JSON.stringify(nonTerminal.map((m) => ({ id: m.id, status: m.status })))}）`,
    );

    // ④ 恢复轮：服务正常后，同一会话照常工作。
    // 单写者语义下读回进程先退场，避免它与恢复轮争同一会话的 WAL 写令牌。
    api.stop();
    api = null;
    const rOk = await runCli({ homedir: hd.homedir, workdir: hd.workdir, message: '恢复测试', modelAdr: modelAdr(PROVIDER_ID), agentAdr: agentAdr('e2e-t53'), timeoutMs: 90_000 });
    assert(rOk.code === 0, `恢复轮应正常完成（code=${rOk.code}, stderr: ${rOk.stderr.slice(0, 300)}）`);
    api = await startReadbackCli({
      homedir: hd.homedir, workdir: hd.workdir, agentAdr: agentAdr('e2e-t53'), modelAdr: modelAdr(PROVIDER_ID), gatewayPort: GATEWAY_PORT,
    });
    const texts = (await readAgentMessages(api, 'e2e-t53') ?? []).map((m) => (typeof m.content === 'string' ? m.content : '')).join('\n');
    assert(texts.includes('服务恢复后的正常回答'), '恢复轮回复应在转写里');
  } finally {
    api?.stop();
    llm.stop();
    cleanupHomedir(hd);
    cleanupHomedir(hdDead);
    await waitFor(() => !process.getActiveResourcesInfo().includes('ProcessWrap'), {
      what: '读回 CLI / mock-llm 子进程退出',
    });
  }
});
