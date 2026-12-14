import './_selfrun.mjs';
// T4 多轮智能体：第二轮请求携带第一轮历史（flatten 验证）+ 转写落盘对账。
import {
  agentAdr, modelAdr, MockLlm,
  makeHomedir,
  dialogFaceOff,
  cleanupHomedir,
  runCli,
  nextPort,
  startReadbackCli,
  readAgentMessages,
  agentWalEvents,
  waitFor,
  assert,
  assertEq,
  defineCase,
  providerConfig,
  PROVIDER_ID,
  textOf,
  assertTranscriptInvariants,
  msgRoleOf,
} from '../helpers.mjs';

/** 一轮请求里最后一条 user 消息（诊断用）：mock 按它选场景，选错就说明这一轮
 * 请求带的不是刚写进去的那条。 */
const lastUserText = (req) => {
  const msgs = req.body?.messages ?? [];
  const last = [...msgs].reverse().find((m) => m.role === 'user');
  return last ? textOf(last) : '(无)';
};

/** 智能体事实里与轮次身份相关的落格顺序（诊断用）：两条 user.message 是否都落了、
 * config 与终答各几次。没有这三个数，「两轮并成一次请求」只能靠重跑来猜。 */
const walTurnTimeline = (homedir, aid) => {
  const KINDS = new Set(['user.message', 'agent.config', 'chat.assistant.final']);
  return agentWalEvents(homedir, aid)
    .filter((e) => KINDS.has(e.kind))
    .sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0))
    .map((e) => {
      const text = e.payload?.text ?? e.payload?.content ?? '';
      return `${e.kind}@${e.seq ?? '?'}${text ? ` ${JSON.stringify(String(text).slice(0, 40))}` : ''}`;
    })
    .join(' → ');
};

export default defineCase('T4 多轮智能体：第二轮请求携带第一轮历史', async () => {
  const llm = await new MockLlm([
    { id: 'r1', match: '第一轮', content: '第一轮回复' },
    { id: 'r2', match: '第二轮', content: '第二轮回复' },
  ]).start();
  // 本用例的主题与对话面正交 ⇒ 把两个开关钉死（理由见 `DIALOG_FACE_OFF`）。
  const GATEWAY_PORT = nextPort();
  const hd = makeHomedir({
    providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
    pluginConfigs: {
      // 转写经生产读出口读（gateway `invoke` → `vdfs.read`），入站口必须开着。
      gateway: {
        inbound_enabled: true,
        inbound_protocol: 'http',
        inbound_bind: '127.0.0.1',
        inbound_port: GATEWAY_PORT,
        inbound_token: '',
        inbound_readonly: false,
      },
      ...dialogFaceOff(),
    },
  });
  let api = null;
  try {
    // REPL 管道模式：两行输入 = 两轮对话
    const r = await runCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      modelAdr: modelAdr(PROVIDER_ID),
      agentAdr: agentAdr('e2e-t4'),
      stdinText: '第一轮问题\n第二轮问题\n',
    });
    assertEq(r.code, 0, `CLI 退出码（stderr: ${r.stderr.slice(0, 400)}）`);
    const reqs = await llm.requests();
    // 失败时把两侧输出、两轮请求的最后一条 user 消息、事实面落格顺序都带出来：
    // 只有一句「应含两轮回复」的话，看不出是少了一轮、答复走了 stderr，还是
    // 第二轮请求仍带着第一轮的消息（RE-014 §5 的「两轮并成一次请求」）。
    assert(
      r.stdout.includes('第一轮回复') && r.stdout.includes('第二轮回复'),
      `stdout 应含两轮回复（stdout 末 400 字: ${JSON.stringify(r.stdout.slice(-400))}；` +
        `stderr 末 400 字: ${JSON.stringify(r.stderr.slice(-400))}；` +
        `请求: ${reqs.map((q) => JSON.stringify(lastUserText(q).slice(0, 60))).join(' , ')}；` +
        `WAL: ${walTurnTimeline(hd.homedir, 'e2e-t4')}）`,
    );

    assertEq(reqs.length, 2, 'mock-llm 应收到两次请求');
    assert(
      reqs[1].body.messages.some((m) => m.role === 'user' && textOf(m).includes('第一轮问题')),
      '第二轮请求应携带第一轮用户消息（历史回灌）',
    );

    api = await startReadbackCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      agentAdr: agentAdr('e2e-t4'),
      modelAdr: modelAdr(PROVIDER_ID),
      gatewayPort: GATEWAY_PORT,
    });
    const msgs = await readAgentMessages(api, 'e2e-t4');
    assertTranscriptInvariants(msgs, 'T4');
    assertEq(msgs.filter((m) => msgRoleOf(m) === 'user').length, 2, '落盘应有两条 user 消息');
  } finally {
    api?.stop();
    llm.stop();
    cleanupHomedir(hd);
    // 收尾等子进程退干净（Windows 上带活子进程退出会撞 libuv 断言）。
    await waitFor(() => !process.getActiveResourcesInfo().includes('ProcessWrap'), {
      what: '读回 CLI / mock-llm 子进程退出',
    });
  }
});
