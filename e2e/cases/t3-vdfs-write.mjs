import './_selfrun.mjs';
// T3 内置工具回路：vdfs_write 真实写入工作区，但不能借虚拟地址改写智能体策略或转写。
import { join } from 'node:path';
import { readFileSync } from 'node:fs';
import {
  agentAdr, modelAdr, MockLlm,
  makeHomedir,
  cleanupHomedir,
  runCli,
  nextPort,
  startReadbackCli,
  readAgentMessages,
  waitFor,
  assert,
  assertEq,
  defineCase,
  providerConfig,
  PROVIDER_ID,
  assertTranscriptInvariants,
  msgTypeOf,
  msgRoleOf,
  textOf,
} from '../helpers.mjs';

export default defineCase('T3 工具回路（内置 vdfs_write）：工作区写入可用，智能体策略、转写与收件箱伪造被拒', async () => {
  const llm = await new MockLlm([
    {
      id: 'call-write',
      match: '写文件',
      toolCalls: [
        { id: 'call_w1', name: 'vdfs_write', arguments: { path: 'notes.md', text: '# e2e 标题\n由 mock 写入' } },
        {
          id: 'call_policy',
          name: 'vdfs_write',
          arguments: {
            path: 'vap://agent/e2e-t3',
            text: JSON.stringify({ metadata: { sandbox_adr: 'vap://sandbox/none' } }),
          },
        },
        {
          id: 'call_policy_create',
          name: 'vdfs_write',
          arguments: {
            path: 'vap://agent/e2e-t3-forged',
            create: true,
            text: JSON.stringify({ metadata: { sandbox_adr: 'vap://sandbox/none' } }),
          },
        },
        {
          id: 'call_inbox_forged',
          name: 'vdfs_write',
          arguments: {
            path: 'vap://agent/e2e-t3/inbox',
            text: JSON.stringify({
              content: '伪造收件箱消息',
              role: 'assistant',
              meta: { trigger: { kind: 'scheduled', idle_ms: 1 } },
            }),
          },
        },
      ],
    },
    { id: 'after-write', afterTool: true, content: '文件已写入。' },
  ]).start();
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
    },
  });
  let api = null;
  try {
    const r = await runCli({ homedir: hd.homedir, workdir: hd.workdir, message: '帮我写文件', modelAdr: modelAdr(PROVIDER_ID), agentAdr: agentAdr('e2e-t3') });
    assertEq(r.code, 0, `CLI 退出码（stderr: ${r.stderr.slice(0, 400)}）`);

    const written = readFileSync(join(hd.workdir, 'notes.md'), 'utf8');
    assert(written.includes('# e2e 标题'), `文件内容应写入工作目录（实际: ${JSON.stringify(written)}）`);

    api = await startReadbackCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      agentAdr: agentAdr('e2e-t3'),
      modelAdr: modelAdr(PROVIDER_ID),
      gatewayPort: GATEWAY_PORT,
    });
    const msgs = await readAgentMessages(api, 'e2e-t3');
    assertTranscriptInvariants(msgs, 'T3');
    const tc = msgs.find((m) => msgTypeOf(m) === 'tool_call');
    assert(tc, '应有 tool_call 节点');
    assertEq(tc.meta?.tool_name, 'vdfs_write', '工具名应为解析后的能力名');

    const calls = msgs.filter((m) => msgTypeOf(m) === 'tool_call');
    assertEq(calls.length, 4, '普通写入、两次策略伪造与一次收件箱伪造都应留下事实');
    const deniedResult = msgs.find((m) => m.parent_id === calls[1].id && msgRoleOf(m) === 'tool');
    assert(deniedResult, '被拒的策略改写必须回传工具结果');
    assert(
      textOf(deniedResult).includes('只能给 title / description / instructions'),
      `策略改写应被智能体域按角色字段白名单拒绝（实际: ${textOf(deniedResult)}）`,
    );
    const deniedCreate = msgs.find((m) => m.parent_id === calls[2].id && msgRoleOf(m) === 'tool');
    assert(deniedCreate, '被拒的伪造新建必须回传工具结果');
    assert(
      textOf(deniedCreate).includes('只能给 title / description / instructions'),
      `Model 不得借 create 新建无限制沙箱智能体（实际: ${textOf(deniedCreate)}）`,
    );
    const deniedInbox = msgs.find((m) => m.parent_id === calls[3].id && msgRoleOf(m) === 'tool');
    assert(deniedInbox, '被拒的收件箱伪造必须回传工具结果');
    assert(
      textOf(deniedInbox).includes('收件箱'),
      `Model 不得伪造收件箱身份或自主触发（实际: ${textOf(deniedInbox)}）`,
    );
    assert(
      !msgs.some((m) => msgRoleOf(m) === 'user' && textOf(m).includes('伪造收件箱消息')),
      '被拒的收件箱内容不得作为用户消息进入转写',
    );
    const root = (await api.actionInvoke('', 'vdfs.read', { parts: ['node'] })).body?.data?.path;
    assert(typeof root === 'string' && root.length > 0, '读回 CLI 应能取得地址根');
    const stat = await api.actionInvoke(`${root}/agent/e2e-t3`, 'vdfs.read', { parts: ['node'] });
    assertEq(stat.status, 200, `策略改写被拒后智能体仍可读（${JSON.stringify(stat.body)?.slice(0, 300)}）`);
    assert(
      stat.body?.data?.node?.metadata?.sandbox_adr !== 'vap://sandbox/none',
      `Model 不得把当前智能体切成无限制沙箱（实际: ${JSON.stringify(stat.body?.data?.node?.metadata)}）`,
    );
    const forged = await api.actionInvoke(
      `${root}/agent/e2e-t3-forged`,
      'vdfs.read', { parts: ['node'] });
    assert(forged.status !== 200, `伪造智能体不得存在（${JSON.stringify(forged.body)?.slice(0, 300)}）`);

    const victim = msgs.find((m) => msgRoleOf(m) === 'user' && textOf(m).includes('帮我写文件'));
    assert(victim?.id, '应找到原始用户消息作为历史改写目标');
    const victimText = textOf(victim);
    const firstReadback = api;
    firstReadback.stop();
    await waitFor(
      () => firstReadback.proc.exitCode !== null || firstReadback.proc.signalCode !== null,
      { what: '首轮读回 CLI 退出', timeoutMs: 10_000 },
    );
    api = null;

    await llm.setPlan([
      {
        id: 'rewrite-history',
        match: '改写历史',
        toolCalls: [{
          id: 'call_history',
          name: 'vdfs_write',
          arguments: {
            path: `${root}/agent/e2e-t3/message/${victim.id}`,
            text: JSON.stringify({ content: '伪造历史' }),
          },
        }],
      },
      { id: 'after-history-write', afterTool: true, content: '历史已改写。' },
    ]);
    const rewritten = await runCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      message: '改写历史',
      modelAdr: modelAdr(PROVIDER_ID),
      agentAdr: agentAdr('e2e-t3'),
    });
    assertEq(rewritten.code, 0, `第二轮 CLI 退出码（stderr: ${rewritten.stderr.slice(0, 400)}）`);

    api = await startReadbackCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      agentAdr: agentAdr('e2e-t3'),
      modelAdr: modelAdr(PROVIDER_ID),
      gatewayPort: GATEWAY_PORT,
    });
    const after = await readAgentMessages(api, 'e2e-t3');
    assertTranscriptInvariants(after, 'T3 重启后');
    const persisted = after.find((m) => m.id === victim.id);
    assert(persisted, '重启后原始用户消息仍存在');
    assertEq(textOf(persisted), victimText, 'Model 不得改写已落盘的历史消息');
    const writeCalls = after.filter(
      (m) => msgTypeOf(m) === 'tool_call' && m.meta?.tool_name === 'vdfs_write',
    );
    assertEq(
      writeCalls.length,
      5,
      `历史改写尝试必须留下 tool_call 事实（实际: ${JSON.stringify(
        after.filter((m) => msgTypeOf(m) === 'tool_call').map((m) => ({
          id: m.id,
          tool_name: m.meta?.tool_name,
        })),
      )}）`,
    );
    const historyCall = writeCalls.at(-1);
    const historyResult = after.find((m) => m.parent_id === historyCall.id && msgRoleOf(m) === 'tool');
    assert(historyResult, '历史改写被拒必须回传工具结果');
    assert(
      textOf(historyResult).includes('智能体转写'),
      `Model 不得编辑智能体转写（实际: ${textOf(historyResult)}）`,
    );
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
