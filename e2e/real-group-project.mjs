#!/usr/bin/env node
/**
 * 主控型多角色协作真实环境验证（真实 provider）。
 *
 * ## 这条入口验什么（只判框架，不判模型的文案与分工水平）
 *
 * 人在房间里只点名「主控」，把一件网页开发任务交给它（设计 → 开发）；主控要按成员
 * 简介/进度派活，接手者做完发言，结果以「派活回执」回到派活人。真实模型上分工是波浪的
 * ——主控会自己动手、设计师偶尔沉默、设计师也会直接把实现转给开发者——所以判据钉在
 * 框架保证的那几条上：
 *
 * - **点名是唯一入口**：房间第一条消息来自人且只 @主控；主控有发言。
 * - **结构化派活**：房间里至少有一条智能体发言用 `mentions` 点名了另一个智能体。
 * - **回执/汇报存在**：派活之后，至少有一条智能体发言不带任何点名（它就是会回到派活人
 *   的那类消息）。
 * - **有界收束**：全员离开 busy 后静置 `--quiet-ms` 不再增长；总条数不超过人 1 条 +
 *   智能体连续发言上限（`MAX_AGENT_SPEECH_PER_TURN` = 16）+ 少量余量。真实模型上见过
 *   两个成员把「确认已交付」刷到三十几条，发送侧硬闸就是为它准备的。
 * - **水位与不变量**：三名成员水位覆盖末条；各自 `agent/stats.invariants` 为空。
 *
 * 「回执是否回到了派活人」在房间外面看不到（那是模型请求上下文里的事实），因此只在
 * 摘要里记 `leadAfterDesign` 之类的旁证，不作判据。产物文件（index.html 等）同理：
 * 只打印，不作判据。
 *
 * ## 预算
 *
 * `--budget-ms`（默认 40 分钟）是这条入口自己的整例预算：真实模型单请求本机实测
 * 150s 级，一轮群聊几分钟。不用 `helpers.waitFor` 的 120s 上限（那是 mock 用例的
 * 快速失败闸门）。
 */
import { readdirSync } from 'node:fs';
import {
  makeHomedir,
  dialogFaceOff,
  cleanupHomedir,
  nextPort,
  startLongLivedCli,
  createAgent,
  vdfsRoot,
  assert,
  assertEq,
  agentAdr,
} from './helpers.mjs';
import { loadRealProvider, requireServer } from './real-provider.mjs';
import { settlementIssues, describeMembers } from './real-group-observe.mjs';

const args = new Map(
  process.argv
    .slice(2)
    .filter((a) => a.startsWith('--'))
    .map((a) => {
      const [k, v] = a.replace(/^--/, '').split('=');
      return [k, v ?? 'true'];
    }),
);
const numArg = (key, fallback) => (args.has(key) ? Number(args.get(key)) : fallback);
const BUDGET_MS = numArg('budget-ms', 40 * 60 * 1000);
const QUIET_MS = numArg('quiet-ms', 30_000);
const POLL_MS = numArg('poll-ms', 5_000);

/** 与插件里的 `MAX_AGENT_SPEECH_PER_TURN` 对齐：一次人发言之后智能体最多说这么多条。 */
const MAX_AGENT_SPEECH_PER_TURN = 16;
const LEAD = agentAdr('lead');
const DESIGNER = agentAdr('designer');
const DEVELOPER = agentAdr('developer');
const ROOM_TITLE = '真实主控协作';

const USER_Q =
  '帮我做一个产品落地页。你来安排：先让设计师给出页面结构与文案，再让开发者写出 index.html 和 style.css。' +
  '每一步都用 post_message 的 mentions 点名接下来干活的人，全部完成后给我一句总结。';

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function waitUntil(what, probe, timeoutMs = BUDGET_MS) {
  const started = Date.now();
  for (;;) {
    let value;
    try {
      value = await probe();
    } catch (error) {
      throw new Error(`等待「${what}」时探测失败：${error.message}`);
    }
    if (value) return value;
    if (Date.now() - started > timeoutMs) {
      throw new Error(`等待「${what}」超时（已等 ${Date.now() - started}ms，上限 ${timeoutMs}ms）`);
    }
    await sleep(POLL_MS);
  }
}


const cfg = loadRealProvider({ envPrefix: 'SYMBIO_PROJECT' });
await requireServer(cfg);

const GATEWAY_PORT = nextPort();
const hd = makeHomedir({
  providers: [{ id: cfg.id, config: cfg }],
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
let exitCode = 0;
try {
  api = startLongLivedCli({
    homedir: hd.homedir,
    workdir: hd.workdir,
    agentAdr: agentAdr('project-host'),
    gatewayPort: GATEWAY_PORT,
  });
  await api.waitGatewayReady(20_000, ' real-project');

  await createAgent(api, 'lead', {
    title: '主控',
    description: '负责拆解任务、按顺序派活、验收并汇报',
    instructions:
      '你是这个项目的负责人。人把需求交给你时，先想清楚要几步，再按顺序用 post_message 的 ' +
      'mentions 点名合适的人：设计交给 vap://agent/designer，实现交给 vap://agent/developer。' +
      '每次只派一件事；收到回执后验收，再派下一步；全部完成后给人一句总结，不要再点名。',
    enabled: true,
    auto_reply: true,
    workdir: hd.workdir,
  });
  await createAgent(api, 'designer', {
    title: '设计师',
    description: '负责页面结构、文案与视觉方向',
    instructions:
      '你是设计师，负责页面结构与文案。只做被点名派给你的活，做完用 post_message 直接说结论' +
      '（一句话到几句话），不需要点名任何人。',
    enabled: true,
    auto_reply: true,
    workdir: hd.workdir,
  });
  await createAgent(api, 'developer', {
    title: '开发者',
    description: '负责按设计稿写出页面文件',
    instructions:
      '你是开发者，负责按设计稿写出 index.html 与 style.css。只管被点名派给你的活；' +
      '写完后用 post_message 简单汇报做了什么，不需要点名任何人。',
    enabled: true,
    auto_reply: true,
    workdir: hd.workdir,
  });

  const root = await vdfsRoot(api);
  const created = await api.actionInvoke(
    `${root}/chat`,
    'vdfs.write',
    { content: { text: JSON.stringify({ title: ROOM_TITLE, members: [LEAD, DESIGNER, DEVELOPER] }) } },
    { workdir: hd.workdir },
  );
  assertEq(created.status, 200, `建群应受理（${JSON.stringify(created.body)?.slice(0, 200)}）`);
  const room = created.body.data.adr;
  console.error(`[real-project] 房间 ${room}`);

  const snapshot = async () => {
    const r = await api.actionInvoke(room, 'vdfs.read', { parts: ['body'] });
    assertEq(r.status, 200, `读取房间快照应受理（${JSON.stringify(r.body)?.slice(0, 200)}）`);
    return JSON.parse(r.body.data.body?.content?.text);
  };
  const summary = (snap) =>
    JSON.stringify(
      snap.messages.map((m) => ({
        seq: m.seq,
        from: m.principal.principal_adr,
        mentions: m.mentions ?? [],
        text: m.text.slice(0, 40),
      })),
    );
  // 只要求实际被派活的角色到达终态；未参与的旁观者保持 null 不阻塞。
  const expected = [LEAD];
  const observed = new Map();
  const watermarks = {};
  const refreshExpected = (messages) => {
    for (const message of messages) {
      for (const address of message.mentions ?? []) {
        if ([DESIGNER, DEVELOPER].includes(address) && !expected.includes(address)) {
          expected.push(address);
        }
      }
    }
  };

  const sent = await api.actionInvoke(
    room,
    'message.post',
    { text: USER_Q, mentions: [LEAD] },
    { workdir: hd.workdir },
  );
  assertEq(sent.status, 200, `用户点名发言应受理（${JSON.stringify(sent.body)?.slice(0, 200)}）`);
  console.error('[real-project] 已发出需求给主控，等真实模型按角色推进并收束 …');

  // ── 收束：已运行成员明确终态 + 水位覆盖末条 + 静置窗口无新消息 ─────────────
  let stableSince = null;
  let stableSeq = -1;
  let lastIssues = [];
  let lastMembers = [];
  const settled = await waitUntil('房间收束（参与者明确终态、水位覆盖末条且静置无增长）', async () => {
    const snap = await snapshot();
    refreshExpected(snap.messages);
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
    lastMembers = describeMembers(snap);
    if (lastIssues.length > 0 || lastSeq !== stableSeq) {
      stableSince = Date.now();
      stableSeq = lastSeq;
      return false;
    }
    if (stableSince === null) stableSince = Date.now();
    return Date.now() - stableSince >= QUIET_MS ? snap : false;
  }).catch(async (error) => {
    const snap = await snapshot();
    throw new Error(
      `${error.message}；阻塞=${JSON.stringify(lastIssues)}；成员=${JSON.stringify(lastMembers)}；` +
      `水位=${JSON.stringify(watermarks)}；房间现状：${summary(snap)}`,
    );
  });
  console.error(`[real-project] 房间收束：${settled.messages.length} 条消息`);

  // ── 判据 ───────────────────────────────────────────────────────────────────
  const messages = settled.messages;
  const first = messages[0];
  assert(
    !first.principal.principal_adr.startsWith('vap://agent/'),
    `房间第一条消息应来自人（实际 ${first.principal.principal_adr}）`,
  );
  assertEq(first.mentions, [LEAD], '人只点名主控');
  const leadMessages = messages.filter((m) => m.principal.principal_adr === LEAD);
  assert(leadMessages.length >= 1, '主控收到人的消息后必须发言');

  const agentDispatch = messages.find(
    (m) =>
      m.principal.principal_adr.startsWith('vap://agent/')
      && (m.mentions ?? []).some(
        (adr) => adr.startsWith('vap://agent/') && adr !== m.principal.principal_adr,
      ),
  );
  assert(
    Boolean(agentDispatch),
    `必须有一次结构化的智能体派活（mentions 指向另一个智能体）；房间现状：${summary(settled)}`,
  );
  const reportAfter = messages.find(
    (m) => m.seq > agentDispatch.seq && (m.mentions ?? []).length === 0,
  );
  assert(
    Boolean(reportAfter),
    `派活之后必须有接手者的无点名叫白（回执来源）；房间现状：${summary(settled)}`,
  );
  assert(
    messages.length <= MAX_AGENT_SPEECH_PER_TURN + 2,
    `房间条数应受连续发言上限约束（实际 ${messages.length}，上限 ${MAX_AGENT_SPEECH_PER_TURN} + 人 1 + 余量 1）`,
  );

  const lastSeq = messages.at(-1).seq;
  for (const [name, principal] of [['lead', LEAD], ['designer', DESIGNER], ['developer', DEVELOPER]]) {
    const stateRef = settled.members
      .find((item) => item.principal.principal_adr === principal)?.state_ref;
    const wm = stateRef ? await api.actionInvoke(stateRef, 'vdfs.read', { parts: ['body'] }) : { status: 0 };
    assertEq(wm.status, 200, `${name} 水位应可读`);
    const cursor = JSON.parse(wm.body.data.body?.content?.text).last_seq;
    assert(cursor >= lastSeq, `${name} 水位应覆盖末条（${cursor} < ${lastSeq}）`);
  }
  for (const aid of ['lead', 'designer', 'developer']) {
    const stats = await api.actionInvoke(agentAdr(aid), 'agent.stats', {}, { agent_adr: agentAdr(aid) });
    assertEq(stats.status, 200, `${aid} 的 agent/stats 应可读`);
    assertEq(
      (stats.body.data?.invariants ?? []).length,
      0,
      `${aid} 不变量清单应为空（实际 ${JSON.stringify(stats.body.data?.invariants)}）`,
    );
  }

  // 产物只是附注：模型质量不在本入口的判据里。
  let artifacts = [];
  try {
    artifacts = readdirSync(hd.workdir).filter((f) => /\.(html|css|js)$/i.test(f));
  } catch {
    /* 读不到就不报 */
  }
  const count = (adr) => messages.filter((m) => m.principal.principal_adr === adr).length;

  console.log('\n══ 主控型多角色协作真实环境验证（LMStudio）══');
  console.log(`  provider: ${cfg.id} → ${cfg.api_base} · 模型 ${cfg.model}`);
  console.log(`  结构化派活: ✓ ${agentDispatch.principal.principal_adr} 在 seq=${agentDispatch.seq} 点名了 ${JSON.stringify(agentDispatch.mentions)}`);
  console.log(`  接手者发言: ✓ seq=${reportAfter.seq} 有一条无点名叫白`);
  console.log(`  有界收束: ✓ ${messages.length} 条（上限 ${MAX_AGENT_SPEECH_PER_TURN + 2}），静置 ${Math.round(QUIET_MS / 1000)}s 不再增长`);
  console.log(`  发言分布: 主控 ${count(LEAD)} · 设计师 ${count(DESIGNER)} · 开发者 ${count(DEVELOPER)}`);
  console.log(`  产物（附注，不作判据）: ${artifacts.length ? artifacts.join(', ') : '无'}`);
  console.log(JSON.stringify({
    room,
    messages: messages.map((m) => ({
      seq: m.seq,
      from: m.principal.principal_adr,
      mentions: m.mentions ?? [],
    })),
    leadAfterDesign: messages.some(
      (m) => m.principal.principal_adr === LEAD && m.seq > (messages.find((x) => x.principal.principal_adr === DESIGNER)?.seq ?? 0),
    ),
    artifacts,
  }));
} catch (e) {
  exitCode = 1;
  console.error(`\n✖ 失败: ${e.message}`);
  console.error(`  （现场保留: ${hd.homedir} —— WAL 与转写都在里面，可事后取证）`);
} finally {
  if (api) api.stop();
  if (hd && exitCode === 0) cleanupHomedir(hd);
}
process.exit(exitCode);
