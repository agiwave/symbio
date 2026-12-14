// 门外真实模型入口：主控自主邀请已有开发者，并创建一名测试员入群协作。
// 显式运行，不进 CI：node e2e/real-group-expand.mjs --budget-ms=1800000
import './cases/_selfrun.mjs';
import {
  assert, assertEq, agentAdr, nextPort, makeHomedir, cleanupHomedir,
  startLongLivedCli, createAgent,
} from './helpers.mjs';
import { loadRealProvider, requireServer } from './real-provider.mjs';
import { settlementIssues, describeMembers } from './real-group-observe.mjs';

const args = new Map(process.argv.slice(2).flatMap((arg) => {
  const match = /^--([^=]+)(?:=(.*))?$/.exec(arg);
  return match ? [[match[1], match[2] ?? true]] : [];
}));
const BUDGET_MS = Number(args.get('budget-ms') ?? 1_800_000);
const QUIET_MS = Number(args.get('quiet-ms') ?? 20_000);
const POLL_MS = 1_000;
const LEAD = agentAdr('lead');
const DEVELOPER = agentAdr('developer');
const ASK = '请开发者做出一个最小 index.html，再安排一名测试员验证。当前没有测试员，你可以自行创建并邀请合适的新角色。';
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function waitUntil(what, probe, timeoutMs = BUDGET_MS) {
  const started = Date.now();
  for (;;) {
    const value = await probe();
    if (value) return value;
    if (Date.now() - started > timeoutMs) throw new Error(`等待「${what}」超时（${timeoutMs}ms）`);
    await sleep(POLL_MS);
  }
}

const cfg = loadRealProvider({ envPrefix: 'SYMBIO_EXPAND' });
await requireServer(cfg);
const port = nextPort();
const hd = makeHomedir({
  providers: [{ id: cfg.id, config: cfg }],
  pluginConfigs: { gateway: {
    inbound_enabled: true, inbound_protocol: 'http', inbound_bind: '127.0.0.1',
    inbound_port: port, inbound_token: '', inbound_readonly: false,
  } },
});
let api;
let exitCode = 0;
try {
  api = startLongLivedCli({ homedir: hd.homedir, workdir: hd.workdir, agentAdr: agentAdr('expand-host'), gatewayPort: port });
  await api.waitGatewayReady(20_000, ' real-expand');
  await createAgent(api, 'lead', {
    title: '主控', description: '负责组建团队、派活与验收',
    instructions: '你是主控。需要成员时先用 vdfs_read 读房间看候选；缺角色就用 vdfs_write 新建智能体并以 create=true 创建，再向房间 members 写入邀请。每次派活后本轮结束，等回执再继续。',
    enabled: true, auto_reply: true, workdir: hd.workdir,
  });
  await createAgent(api, 'developer', {
    title: '开发者', description: '负责实现最小网页',
    instructions: '你是开发者。完成被点名的实现后用 post_message 汇报结果，不需要点名任何人。',
    enabled: true, auto_reply: true, workdir: hd.workdir,
  });
  const root = 'vap://';
  const created = await api.actionInvoke(`${root}/chat`, 'vdfs.write', {
    content: { text: JSON.stringify({ title: '真实自主扩群', members: [LEAD] }) },
  }, { workdir: hd.workdir });
  assertEq(created.status, 200, JSON.stringify(created.body).slice(0, 500));
  const room = created.body.data.adr;
  const snapshot = async () => {
    const response = await api.actionInvoke(room, 'vdfs.read', { parts: ['body'] });
    assertEq(response.status, 200, JSON.stringify(response.body).slice(0, 300));
    return JSON.parse(response.body.data.body?.content?.text);
  };
  const sent = await api.actionInvoke(room, 'message.post', { text: ASK, mentions: [LEAD] }, { workdir: hd.workdir });
  assertEq(sent.status, 200, JSON.stringify(sent.body).slice(0, 300));
  console.error(`[real-expand] ${room}；等待主控邀请/创建成员并完成任务 …`);

  const initialAgents = new Set([LEAD, DEVELOPER]);
  const joined = new Set([LEAD]);
  let tester = null;
  const developer = DEVELOPER;
  await waitUntil('已有开发者被邀请入群，且出现新创建的测试角色', async () => {
    const snap = await snapshot();
    const agents = snap.members
      .map((member) => member.principal.principal_adr)
      .filter((address) => address.startsWith('vap://agent/'));
    for (const address of agents) joined.add(address);
    tester = agents.find((address) => !initialAgents.has(address)) ?? tester;
    return joined.has(DEVELOPER) && tester;
  }).catch(async (error) => {
    const snap = await snapshot();
    throw new Error(`${error.message}；成员=${JSON.stringify(describeMembers(snap))}；最近消息=${JSON.stringify(snap.messages.slice(-4).map((m) => ({ seq: m.seq, from: m.principal.principal_adr, text: m.text.slice(0, 160) })))}`);
  });
  console.error(`[real-expand] 成员已入群：developer=${developer} tester=${tester}`);

  const expected = [...new Set([LEAD, developer, tester].filter(Boolean))];
  const observed = new Map();
  const watermarks = {};
  let stableSince = null;
  let stableSeq = -1;
  let lastIssues = [];
  const settled = await waitUntil('全体参与者明确终态、水位覆盖末条且静默', async () => {
    const snap = await snapshot();
    const lastSeq = snap.messages.at(-1)?.seq ?? 0;
    for (const address of expected) {
      // 读游标是成员状态资源：地址由快照给出。
      const member = snap.members.find((item) => item.principal.principal_adr === address);
      const response = member?.state_ref
        ? await api.actionInvoke(member.state_ref, 'vdfs.read', { parts: ['body'] })
        : null;
      if (response?.status === 200) {
        watermarks[address] = JSON.parse(response.body.data.body?.content?.text).last_seq;
      }
    }
    lastIssues = settlementIssues(snap, observed, expected, watermarks, lastSeq);
    if (lastIssues.length || lastSeq !== stableSeq) {
      stableSeq = lastSeq;
      stableSince = Date.now();
      return false;
    }
    return Date.now() - stableSince >= QUIET_MS ? snap : false;
  }).catch(async (error) => {
    const snap = await snapshot();
    throw new Error(`${error.message}；阻塞=${JSON.stringify(lastIssues)}；成员=${JSON.stringify(describeMembers(snap))}`);
  });

  assert(settled.messages.some((m) => m.principal.principal_adr === developer), '开发者应发言');
  assert(settled.messages.some((m) => m.principal.principal_adr === tester), '新测试员应发言');
  assert(developer !== tester, '开发与测试应由不同成员承担');
  console.log('\n══ 真实群聊自主扩群（LMStudio）══');
  console.log(`  provider: ${cfg.id} · ${cfg.model}`);
  console.log(`  邀请已有开发者: ✓`);
  console.log(`  创建新 agent: ✓ ${tester}`);
  console.log(`  新成员发言: ✓`);
  console.log(`  严格收束: ✓ ${settled.messages.length} 条`);
  console.log(JSON.stringify({
    room, tester,
    messages: settled.messages.map((m) => ({ seq: m.seq, from: m.principal.principal_adr, mentions: m.mentions ?? [], text: m.text.slice(0, 240) })),
  }));
} catch (error) {
  exitCode = 1;
  console.error(`\n✖ 失败: ${error.message}`);
  console.error(`  （现场保留: ${hd.homedir}）`);
} finally {
  api?.stop();
  if (exitCode === 0) cleanupHomedir(hd);
  process.exitCode = exitCode;
}
