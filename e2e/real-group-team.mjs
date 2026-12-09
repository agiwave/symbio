#!/usr/bin/env node
/**
 * 群聊定向调度真实环境验证（真实 provider）。
 *
 * ## 为什么不在 `e2e/cases/`
 *
 * 与 `real-team-mode.mjs` / `real-agent-load.mjs` 同一条约定：这条入口打**真实 provider**
 * （本机 LMStudio），不进默认 CI、不进门禁，只能显式运行。缺真实服务时**拒绝启动**
 * （退出码 2）——悄悄回退 MockLLM 会把「真实环境的验证」偷换成「mock 又绿了一遍」。
 *
 * ## 用法
 *
 * ```bash
 * node e2e/real-group-team.mjs
 * node e2e/real-group-team.mjs --budget-ms=900000 --quiet-ms=30000
 * ```
 *
 * provider 默认取仓内 `.symbio/model/LMStudio/provider.json`；覆盖方式见
 * `real-provider.mjs`（`SYMBIO_GROUP_PROVIDER_JSON` / `SYMBIO_GROUP_API_BASE` /
 * `SYMBIO_GROUP_MODEL` / `SYMBIO_GROUP_API_KEY`）。
 *
 * ## 预算是这条入口自己管的
 *
 * `helpers.waitFor` 的整例上限 120s 是 **mock 用例的快速失败闸门**，不是真实模型的速度
 * 上界：本机实测一次请求可达 150s（含数千字符推理），一轮群聊几十秒到几分钟。所以
 * 这里不复用 `waitFor`，用 `--budget-ms`（默认 20 分钟）声明自己的预算，与
 * `real-agent-load.mjs` 的 `sendAndSettleLong` 同一条理由。轮询间隔 `--poll-ms`。
 *
 * ## 判据（全部读生产出口：群聊快照 / 水位 / `agent/stats`）
 *
 * - **点名是唯一入口**：房间第一条消息来自人（非 agent 主体）且结构化 @ 研究员；
 *   写手在交接发生前一条消息都没有——没被点名的成员不抢答。
 * - **交接是结构化的**：研究员的交接消息 `mentions` 恰好是写手的完整主体地址；
 *   正文非空（不是只在正文里写 @名字）。
 * - **交接确实唤醒写手**：写手在交接序号之后给出正文回复。
 * - **链路终止**：双方进度离开 working 后静置 `--quiet-ms`，房间里不再长出新消息。
 *   写手的回复不点名任何人 ⇒ 它作为「派活回执」回到研究员，研究员会再跑一轮（可能
 *   再派活、也可能就此收尾）。真实模型上见到过两个 agent 互相 @「确认」十几轮；
 *   派活封顶（`MAX_AGENT_DISPATCHES`）与提示词的「收到就结束本轮」共同保证它会停。
 * - **水位**：双方成员水位都覆盖房间最后一条消息。
 * - **不变量**：两个会话的 `agent/stats.invariants` 为空。
 *
 * 模型侧的复读（同一轮里重复发交接）**不算失败**：那是模型质量而不是框架判据，
 * 只在摘要里记一条 `handoffCount`，便于发现「框架正确但模型啰嗦」。
 *
 * 失败时保留现场 homedir 并打印路径（WAL / 转写都在里面，可事后取证）。
 */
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
import { settlementIssues } from './real-group-observe.mjs';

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
const BUDGET_MS = numArg('budget-ms', 20 * 60 * 1000);
const QUIET_MS = numArg('quiet-ms', 20_000);
const POLL_MS = numArg('poll-ms', 5_000);

const RESEARCHER = agentAdr('researcher');
const WRITER = agentAdr('writer');
const ROOM_TITLE = '真实群聊定向调度';
// 任务只靠模型自己的知识就能答，不邀请联网/委托工具：这条入口判的是**群聊调度**，
// 不是工具使用。第一版用「查一下」时，模型真的去 `web_search`（本机无外网 ⇒ DNS 失败）、
// 再 `agent_run` 绕了一圈，最后结束了一轮却没发给房间——那条失败屋里是属于提示词
// 的任务选择，不是调度缺陷，不应该当作调度用例的红。
const USER_Q =
  '只请研究员把这段结论交给写手：冒泡排序的核心思想是反复比较相邻元素，逆序就交换，' +
  '较大的元素逐步右移，直到整个序列有序。请用 chat_send 在 mentions 里填写 ' +
  'vap://agent/writer 交接给写手，让写手把它改写成一句话。写手先不要回答这条消息。';

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * 轮询直到 `probe` 返回真值。**不用 helpers.waitFor**：那条路径的整例上限是
 * mock 用例的 120s 快速失败闸门，真实模型一轮就可能超过它（见文件头）。
 */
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

/** 群聊回执里的房间地址可能相对根路径；补成绝对地址后再当 route 用。 */
function absoluteAddress(root, adr) {
  if (adr.includes('://')) return adr;
  const rel = adr.replace(/^\/+/, '');
  if (root.endsWith('//')) return `${root}${rel}`;
  return `${root.replace(/\/+$/, '')}/${rel}`;
}

const cfg = loadRealProvider({ envPrefix: 'SYMBIO_GROUP' });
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
    agentAdr: agentAdr('group-host'),
    gatewayPort: GATEWAY_PORT,
  });
  await api.waitGatewayReady(20_000, ' real-group');

  // ── 建两个真实会话：成员 = 会话，简介进群聊成员清单 ─────────────────────────
  await createAgent(api, 'researcher', {
    title: '研究员',
    description: '负责调查与核实事实，必要时把成稿交给写手',
    instructions:
      '你是研究员，负责调查与核实事实。先给出结论；需要写手成稿时，调用 chat_send，' +
      '在 mentions 中填写 vap://agent/writer 交接。',
    enabled: true,
    auto_reply: true,
    workdir: hd.workdir,
  });
  await createAgent(api, 'writer', {
    title: '写手',
    description: '负责把结论改写成简洁文稿',
    instructions: '你是写手，负责把结论改写成简洁文稿。只在被点名时回复，回复保持一句话。',
    enabled: true,
    auto_reply: true,
    workdir: hd.workdir,
  });

  const root = await vdfsRoot(api);
  const created = await api.actionInvoke(
    `${root}/chat`,
    'chat.create',
    { title: ROOM_TITLE, members: [RESEARCHER, WRITER] },
    { workdir: hd.workdir },
  );
  assertEq(created.status, 200, `建群应受理（${JSON.stringify(created.body)?.slice(0, 200)}）`);
  const room = absoluteAddress(root, created.body.data.room_adr);
  console.error(`[real-group] 房间 ${room}`);

  const snapshot = async () => {
    const r = await api.actionInvoke(room, 'chat.snapshot');
    assertEq(r.status, 200, `chat.snapshot 应受理（${JSON.stringify(r.body)?.slice(0, 200)}）`);
    return r.body.data;
  };

  const sent = await api.actionInvoke(
    room,
    'message.post',
    { text: USER_Q, mentions: [RESEARCHER] },
    { workdir: hd.workdir },
  );
  assertEq(sent.status, 200, `用户点名发言应受理（${JSON.stringify(sent.body)?.slice(0, 200)}）`);
  console.error('[real-group] 已发出「只 @研究员」的消息，等真实模型跑交接链 …');

  // ── 研究员的结构化交接 ─────────────────────────────────────────────────────
  // 失败快路：被点名的成员**跑完一轮却没有交接**（进度离开 working）时立即判红，
  // 不把 20 分钟花在等一条永远不会来的消息上。
  let researcherRan = false;
  const handoff = await waitUntil('研究员给出结构化交接', async () => {
    const snap = await snapshot();
    const message = snap.messages.find(
      (m) => m.principal.principal_adr === RESEARCHER && (m.mentions?.length ?? 0) > 0,
    );
    if (message) return message;
    const status = snap.members.find((m) => m.principal.principal_adr === RESEARCHER)?.progress?.status;
    if (status === 'working') researcherRan = true;
    else if (researcherRan) {
      throw new Error(
        `研究员这一轮已结束（进度=${status ?? '无'}）但没有带结构化 mentions 的交接发言；` +
          `房间现状：${JSON.stringify(snap.messages.map((m) => ({ seq: m.seq, from: m.principal.principal_adr, text: m.text.slice(0, 40) })))}`,
      );
    }
    return false;
  });
  assertEq(handoff.mentions, [WRITER], '交接必须用结构化 mentions 点名写手');
  assert(handoff.text.trim().length > 0, '交接消息不应为空');
  console.error(`[real-group] 研究员交接 seq=${handoff.seq} → ${WRITER}`);

  // ── 交接前写手不得抢答 ─────────────────────────────────────────────────────
  const beforeHandoff = (await snapshot()).messages.filter(
    (m) => m.principal.principal_adr === WRITER && m.seq < handoff.seq,
  );
  assertEq(beforeHandoff.length, 0, '没被点名的写手在交接前不应发言');

  // ── 写手被唤醒并回复 ───────────────────────────────────────────────────────
  let writerRan = false;
  const reply = await waitUntil('写手在交接之后回复', async () => {
    const snap = await snapshot();
    const message = snap.messages.find(
      (m) => m.principal.principal_adr === WRITER && m.seq > handoff.seq,
    );
    if (message) return message;
    const status = snap.members.find((m) => m.principal.principal_adr === WRITER)?.progress?.status;
    if (status === 'working') writerRan = true;
    else if (writerRan) {
      throw new Error(`写手被点名后跑完了一轮（进度=${status ?? '无'}）却没有回复房间`);
    }
    return false;
  });
  assert(reply.text.trim().length > 0, '写手回复不应为空');
  console.error(`[real-group] 写手回复 seq=${reply.seq}：${reply.text.slice(0, 80)}`);

  // ── 收束：双方明确终态且水位覆盖末条后再静置一个窗口 ────────────────────────
  const observed = new Map();
  const watermarks = {};
  let quietSeq = -1;
  const quiet = await waitUntil('两名成员明确终态且水位覆盖末条', async () => {
    const snap = await snapshot();
    const lastSeq = snap.messages.at(-1)?.seq ?? 0;
    for (const principal of [RESEARCHER, WRITER]) {
      const response = await api.actionInvoke(room, 'chat.watermark.read', { principal_adr: principal });
      if (response.status === 200) watermarks[principal] = response.body.data.last_seq;
    }
    const issues = settlementIssues(
      snap, observed, [RESEARCHER, WRITER], watermarks, lastSeq,
    );
    if (issues.length > 0) return false;
    if (quietSeq < 0) quietSeq = lastSeq;
    return lastSeq === quietSeq ? snap : false;
  });
  quietSeq = quiet.messages.at(-1)?.seq ?? 0;
  await sleep(QUIET_MS);
  const settled = await snapshot();
  // 静置窗口里不得再长出新消息：智能体之间的接力有一次就停（框架侧的接力封顶
  // 与提示词的「收到就结束本轮」共同保证），而不是互相 @ 地无限确认下去。
  assertEq(settled.messages.at(-1)?.seq ?? 0, quietSeq, '静置窗口内房间不应再长出新消息');

  // ── 最终判据 ───────────────────────────────────────────────────────────────
  const messages = settled.messages;
  const first = messages[0];
  assert(
    !first.principal.principal_adr.startsWith('vap://agent/'),
    `房间第一条消息应来自人而不是智能体（实际 ${first.principal.principal_adr}）`,
  );
  assertEq(first.mentions, [RESEARCHER], '用户消息必须结构化 @研究员');
  const researcherMessages = messages.filter((m) => m.principal.principal_adr === RESEARCHER);
  const writerMessages = messages.filter((m) => m.principal.principal_adr === WRITER);
  assert(writerMessages.length >= 1, '写手被点名后必须给出正文回复');
  assert(
    messages.filter((m) => m.principal.principal_adr === WRITER).every((m) => m.seq > handoff.seq),
    '写手的发言必须全部发生在交接之后',
  );
  const lastSeq = messages.at(-1).seq;
  for (const [name, principal] of [['researcher', RESEARCHER], ['writer', WRITER]]) {
    const wm = await api.actionInvoke(room, 'chat.watermark.read', { principal_adr: principal });
    assertEq(wm.status, 200, `${name} 水位应可读`);
    assert(
      wm.body.data.last_seq >= lastSeq,
      `${name} 水位应覆盖最后一条消息（${wm.body.data.last_seq} < ${lastSeq}）`,
    );
  }
  for (const aid of ['researcher', 'writer']) {
    const stats = await api.actionInvoke(agentAdr(aid), 'agent.stats', {}, { agent_adr: agentAdr(aid) });
    assertEq(stats.status, 200, `${aid} 的 agent/stats 应可读`);
    assertEq(
      (stats.body.data?.invariants ?? []).length,
      0,
      `${aid} 不变量清单应为空（实际 ${JSON.stringify(stats.body.data?.invariants)}）`,
    );
  }

  console.log('\n══ 群聊定向调度真实环境验证（LMStudio）══');
  console.log(`  provider: ${cfg.id} → ${cfg.api_base} · 模型 ${cfg.model}`);
  console.log(`  点名调度: ✓ 用户只 @研究员，写手在交接前未发言`);
  console.log(`  结构化交接: ✓ 研究员 mentions=${JSON.stringify(handoff.mentions)}`);
  console.log(`  链路终止: ✓ 静置 ${Math.round(QUIET_MS / 1000)}s 内房间不再增长`);
  console.log(JSON.stringify({
    room,
    handoffCount: researcherMessages.length,
    writerReplies: writerMessages.length,
    messages: messages.map((m) => ({
      seq: m.seq,
      from: m.principal.principal_adr,
      mentions: m.mentions ?? [],
    })),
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
