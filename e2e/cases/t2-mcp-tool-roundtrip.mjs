import './_selfrun.mjs';
// T2 MCP stdio 工具回路：tool_calls → mock-mcp 执行 → 结果回灌 → 收尾。
import { join } from 'node:path';
import { readFileSync } from 'node:fs';
import {
  agentAdr, modelAdr, E2E_ROOT,
  MockLlm,
  makeHomedir,
  dialogFaceOff,
  addMcpServer,
  cleanupHomedir,
  runCli,
  nextPort,
  startReadbackCli,
  readAgentMessages,
  waitFor,
  readFileSyncSafe,
  assert,
  assertEq,
  defineCase,
  providerConfig,
  PROVIDER_ID,
  assertTranscriptInvariants,
  msgTypeOf,
} from '../helpers.mjs';

export default defineCase('T2 工具回路（MCP stdio）：tool_calls → 执行 → 结果回灌 → 收尾', async () => {
  const llm = await new MockLlm([
    {
      id: 'call-echo',
      match: '帮我回显',
      toolCalls: [{ id: 'call_1', name: 'mcp__mockserv__echo', arguments: { text: 'mock 回显内容' } }],
    },
    { id: 'after-echo', afterTool: true, content: '工具调用完成，回显成功：mock 回显内容。' },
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
  addMcpServer(hd, 'mockserv', {
    type: 'stdio',
    command: process.execPath,
    args: [join(E2E_ROOT, 'e2e', 'mock-mcp.mjs'), '--record', join(hd.homedir, 'mcp-record.ndjson')],
    enabled: true,
  });
  let api = null;
  try {
    const r = await runCli({ homedir: hd.homedir, workdir: hd.workdir, message: '帮我回显一下', modelAdr: modelAdr(PROVIDER_ID), agentAdr: agentAdr('e2e-t2') });
    assertEq(r.code, 0, `CLI 退出码（stderr: ${r.stderr.slice(0, 400)}）`);
    assert(r.stdout.includes('工具调用完成，回显成功'), `stdout 应为收尾正文（实际: ${JSON.stringify(r.stdout)}）`);
    // 工具真的被调用、且结果进了用户看到的答复：**从用户角度**测能力，不绑引擎/日志措辞
    // （「stderr 播报调用工具」是 v1 遗物，v2 的工具往返以事实表达，不该拿它当判据）。
    assert(
      r.stdout.includes('mock 回显内容'),
      `收尾正文应体现工具返回的关键内容（实际: ${JSON.stringify(r.stdout)}）`,
    );

    // 每棵插件树只加载一次：控制面根与智能体 worker 根各构造一棵，两个进程各自经
    // `ensure_loaded`（互斥 + 完成标志）合并 build 预热与首请求的加载。多于两行才说明
    // 同一进程里出现了「预热直调 load_from_storage」那样的重复入口。
    const loadLines = r.stderr.split('\n').filter((l) => l.includes('加载了') && l.includes('MCP Server'));
    assertEq(loadLines.length, 2, `MCP 配置应每棵插件树加载一次（实际 ${loadLines.length} 行: ${loadLines.join(' | ')}）`);

    // mock-mcp 真被 spawn 且执行了调用
    const record = readFileSyncSafe(join(hd.homedir, 'mcp-record.ndjson'));
    const calls = record.split('\n').filter(Boolean).map((l) => JSON.parse(l)).filter((e) => e.kind === 'call');
    assertEq(calls.length, 1, 'mock-mcp 应恰好收到一次 tools/call');
    assertEq(calls[0].name, 'echo', '被调工具名');
    assertEq(calls[0].args, { text: 'mock 回显内容' }, '工具参数');

    // 两次 LLM 请求：第一次带工具清单与 tool_calls 回复，第二次带工具结果
    const reqs = await llm.requests();
    assertEq(reqs.length, 2, 'mock-llm 应收到两次请求（工具轮 + 收尾轮）');
    const toolWireNames = (reqs[0].body.tools ?? []).map((t) => t.function?.name);
    assert(toolWireNames.includes('mcp__mockserv__echo'), `MCP 工具应注册进请求（实际: ${toolWireNames.join(',')}）`);
    // 第二次请求里工具结果以 `role=tool` 消息出现——判据取「**结果正文**」这一层：
    // 它才是「结果真的回灌给模型了」这件事本身，`role=tool` 只是承载方式。
    const secondBody = reqs[1].body;
    const toolMsg =
      (secondBody.messages ?? []).find((m) => m.role === 'tool') ??
      (secondBody.messages ?? [])
        .filter((m) => m.role === 'user')
        .map((m) => String(m.content ?? ''))
        .join('\n');
    assert(
      toolMsg,
      '第二次请求应携带工具结果（`role=tool` 消息）',
    );
    assert(
      JSON.stringify(toolMsg).includes('mock 回显内容'),
      `工具结果应回灌给模型（实际: ${JSON.stringify(toolMsg).slice(0, 400)}）`,
    );

    // 转写落盘：tool_call 与结果成对——经生产读出口读
    api = await startReadbackCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      agentAdr: agentAdr('e2e-t2'),
      modelAdr: modelAdr(PROVIDER_ID),
      gatewayPort: GATEWAY_PORT,
    });
    const msgs = await readAgentMessages(api, 'e2e-t2');
    assertTranscriptInvariants(msgs, 'T2');
    const tc = msgs.find((m) => msgTypeOf(m) === 'tool_call');
    assert(tc, '应有 tool_call 节点');
    assertEq(tc.status, 'completed', 'tool_call 终态应为 completed');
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
