import './_selfrun.mjs';
// T3 内置工具回路：vdfs_write 真实写入工作区，但不能借虚拟地址改写会话策略。
import { join } from 'node:path';
import { readFileSync } from 'node:fs';
import {
  MockLlm,
  makeHomedir,
  cleanupHomedir,
  runCli,
  nextPort,
  startReadbackCli,
  readSessionMessages,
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

export default defineCase('T3 工具回路（内置 vdfs_write）：工作区写入可用，会话策略改写被拒', async () => {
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
            path: '.vdfsv2/session/e2e-t3',
            text: JSON.stringify({ metadata: { sandbox_id: 'none' } }),
          },
        },
        {
          id: 'call_policy_create',
          name: 'vdfs_write',
          arguments: {
            path: '.vdfsv2/session/e2e-t3-forged',
            create: true,
            text: JSON.stringify({ metadata: { sandbox_id: 'none' } }),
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
      // 转写经生产读出口读（gateway `invoke` → `vdfs/read`），入站口必须开着。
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
    const r = await runCli({ homedir: hd.homedir, workdir: hd.workdir, message: '帮我写文件', provider: PROVIDER_ID, session: 'e2e-t3' });
    assertEq(r.code, 0, `CLI 退出码（stderr: ${r.stderr.slice(0, 400)}）`);

    const written = readFileSync(join(hd.workdir, 'notes.md'), 'utf8');
    assert(written.includes('# e2e 标题'), `文件内容应写入工作目录（实际: ${JSON.stringify(written)}）`);

    api = await startReadbackCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      session: 'e2e-t3',
      provider: PROVIDER_ID,
      gatewayPort: GATEWAY_PORT,
    });
    const msgs = await readSessionMessages(api, 'e2e-t3');
    assertTranscriptInvariants(msgs, 'T3');
    const tc = msgs.find((m) => msgTypeOf(m) === 'tool_call');
    assert(tc, '应有 tool_call 节点');
    assertEq(tc.meta?.tool_name, 'vdfs_write', '工具名应为解析后的能力名');

    const calls = msgs.filter((m) => msgTypeOf(m) === 'tool_call');
    assertEq(calls.length, 3, '普通写入、策略改写与伪造新建三次工具调用都应留下事实');
    const deniedResult = msgs.find((m) => m.parent_id === calls[1].id && msgRoleOf(m) === 'tool');
    assert(deniedResult, '被拒的策略改写必须回传工具结果');
    assert(
      textOf(deniedResult).includes('会话 metadata'),
      `策略改写应被会话域拒绝（实际: ${textOf(deniedResult)}）`,
    );
    const deniedCreate = msgs.find((m) => m.parent_id === calls[2].id && msgRoleOf(m) === 'tool');
    assert(deniedCreate, '被拒的伪造新建必须回传工具结果');
    assert(
      textOf(deniedCreate).includes('会话 metadata'),
      `Model 不得借 create 新建无限制沙箱会话（实际: ${textOf(deniedCreate)}）`,
    );
    const root = (await api.invoke('vdfs/root', {})).body?.data?.path;
    assert(typeof root === 'string' && root.length > 0, '读回 CLI 应能取得地址根');
    const stat = await api.invoke('vdfs/stat', { path: `${root.replace(/\/+$/, '')}/session/e2e-t3` });
    assertEq(stat.status, 200, `策略改写被拒后会话仍可读（${JSON.stringify(stat.body)?.slice(0, 300)}）`);
    assert(
      stat.body?.data?.metadata?.sandbox_id !== 'none',
      `Model 不得把当前会话切成无限制沙箱（实际: ${JSON.stringify(stat.body?.data?.metadata)}）`,
    );
    const forged = await api.invoke('vdfs/stat', {
      path: `${root.replace(/\/+$/, '')}/session/e2e-t3-forged`,
    });
    assert(forged.status !== 200, `伪造会话不得存在（${JSON.stringify(forged.body)?.slice(0, 300)}）`);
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
