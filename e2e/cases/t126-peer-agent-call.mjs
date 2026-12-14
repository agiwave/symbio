import './_selfrun.mjs';
// T126 平级调用与层级封口：`agent_run` 向**已存在的**智能体投递（不是新建子智能体），
// 收件方看到来源行；子智能体再创建子智能体被拒。
//
// ## 本用例钉的是「多智能体协作」的三条判据
//
// | # | 用户应该看到 | 判据 |
// |---|---|---|
// | 1 | 主控能直接问另一个智能体，拿回它的答复 | 主智能体 `agent_run` 的产物格正文 = 平级智能体这一轮的终答 |
// | 2 | 被问的那个智能体知道「谁在问、答复去哪」 | 它的转写里那条 user 消息带来源行（智能体标题 + 地址 + 返回说明） |
// | 3 | 层级只有一层 | 子智能体再调 `agent_run` 的新建形态 ⇒ 工具结果是一句可读的拒绝 |
//
// ## 为什么「平级」要单独有用例
//
// `agent_run` 过去只有一种形态：**新建**子智能体（拿别家的人格另开一个只有自己知道的
// 智能体）。于是「让 A 去问 B 一句」只能借群聊——而群聊是给所有人看的。
// 平级调用是同一个工具落在**已存在的地址**上：关系不变（B 仍是独立智能体）、
// 上下文延续、结果同步返回。判据 1 与 2 合起来才是这件事成立的样子。
import {
  MockLlm,
  makeHomedir,
  makeAgentDir,
  dialogFaceOff,
  cleanupHomedir,
  agentAdr,
  modelAdr,
  nextPort,
  runCli,
  readFileSyncSafe,
  waitFor,
  assert,
  assertEq,
  defineCase,
  providerConfig,
  PROVIDER_ID,
} from '../helpers.mjs';
import { join } from 'node:path';

/** 主控智能体。 */
const AID = 'e2e-t126-peer';
/** 平级智能体（有独立历史，不是谁的子智能体）。 */
const PEER = 'researcher';
/** 用来验证层级封口的角色（由主控新建，因此是子智能体）。 */
const HELPER = 'helper';

/** 轮 1：让主控去问研究员。 */
const ASK_PEER = '问一下研究员入口在哪';
/** 轮 2：让主控派一个帮手，帮手会试图再派一层。 */
const ASK_HELPER = '让帮手整理目录';

/** v2 事实源文件名（与 `crates/symbio-plugin-agent/src/paths.rs::V2_WAL_FILE` 同口径）。 */
const V2_WAL = 'v2-events.wal';

function walLines(path) {
  return readFileSyncSafe(path)
    .split('\n')
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

/** 某个智能体里最后一条 `artifact.added` 的正文（工具结果的读出口，与生产同一条）。 */
function lastArtifact(lines, tool) {
  return [...lines]
    .reverse()
    .find((event) => event.kind === 'artifact.added' && event.payload?.tool === tool);
}

export default defineCase(
  'T126 平级调用：向已存在的智能体投递并拿回答复 + 子智能体不能再创建子智能体',
  async () => {
    const llm = await new MockLlm([
      // ── 种子轮：研究员先有自己的历史（平级智能体的常态）──────────────────
      { id: 'peer-seed', match: '你是谁', once: true, content: '我是研究员，负责查资料。' },
      // ── 主控轮 1：向**已存在的**研究员投递 ────────────────────────────────
      {
        id: 'lead-call-peer',
        match: ASK_PEER,
        once: true,
        toolCalls: [
          {
            id: 'call_peer',
            name: 'agent_run',
            arguments: { child_agent_adr: agentAdr(PEER), prompt: '入口在哪个文件？' },
          },
        ],
      },
      // 研究员这一轮收到的用户消息 = 来源行 + 提问（判据 2 的输入侧）。
      {
        id: 'peer-answer',
        match: '入口在哪个文件',
        once: true,
        content: '入口在 CLI 的 main.rs。',
      },
      // 主控拿到返回值后收尾。
      { id: 'lead-final', match: ASK_PEER, afterTool: true, content: '研究员说入口在 main.rs。' },
      // ── 主控轮 2：新建一个子智能体（帮手）────────────────────────────────
      {
        id: 'lead-call-helper',
        match: ASK_HELPER,
        once: true,
        toolCalls: [
          {
            id: 'call_helper',
            name: 'agent_run',
            arguments: { persona_id: HELPER, prompt: '整理目录结构' },
          },
        ],
      },
      // 帮手试图再派一层：应当拿到一句可读的拒绝（判据 3）。
      {
        id: 'helper-nested',
        match: '整理目录结构',
        once: true,
        toolCalls: [
          {
            id: 'call_nested',
            name: 'agent_run',
            arguments: { persona_id: PEER, prompt: '再问一次' },
          },
        ],
      },
      { id: 'helper-final', match: '整理一下目录结构', afterTool: true, content: '整理好了。' },
      { id: 'lead-final-2', match: ASK_HELPER, afterTool: true, content: '帮手说整理好了。' },
    ]).start();

    const GATEWAY_PORT = nextPort();
    const hd = makeHomedir({
      providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
      pluginConfigs: {
        gateway: {
          inbound_enabled: true,
          inbound_protocol: 'http',
          inbound_bind: '127.0.0.1',
          inbound_port: GATEWAY_PORT,
          inbound_token: '',
          inbound_readonly: false,
        },
        // 对话面三项关掉：本用例判的是协作面，分类/措辞请求会抢走 mock 场景。
        ...dialogFaceOff(),
      },
    });
    makeAgentDir(hd.homedir, {
      id: PEER,
      name: '研究员',
      persona: '你负责查资料，回答简短。',
    });
    makeAgentDir(hd.homedir, { id: HELPER, name: '帮手', persona: '你负责整理，不做别的。' });

    const base = { homedir: hd.homedir, workdir: hd.workdir, modelAdr: modelAdr(PROVIDER_ID) };
    const leadWal = join(hd.homedir, 'agent', AID, V2_WAL);
    const peerWal = join(hd.homedir, 'agent', PEER, V2_WAL);

    try {
      // ── ① 种子：研究员有自己的历史 ────────────────────────────────────────
      const seed = await runCli({ ...base, agentAdr: agentAdr(PEER), message: '你是谁' });
      assertEq(seed.code, 0, `研究员种子轮退出码（stderr: ${seed.stderr.slice(0, 600)}）`);
      assert(
        seed.stdout.includes('我是研究员'),
        `研究员种子轮应有答复（实际: ${JSON.stringify(seed.stdout)}）`,
      );

      // ── ② 主控向平级投递：拿回它这一轮的终答 ──────────────────────────────
      const r1 = await runCli({
        ...base,
        agentAdr: agentAdr(AID),
        message: ASK_PEER,
        timeoutMs: 180_000,
      });
      assertEq(r1.code, 0, `主控轮 1 退出码（stderr: ${r1.stderr.slice(0, 600)}）`);
      assert(
        r1.stdout.includes('研究员说入口在 main.rs'),
        `主控轮 1 收尾正文（实际: ${JSON.stringify(r1.stdout)}）`,
      );

      await waitFor(() => readFileSyncSafe(leadWal).includes('artifact.added'), {
        what: '主控的 agent_run 产物格入格',
        timeoutMs: 30_000,
      });
      const call = lastArtifact(walLines(leadWal), 'agent_run');
      assert(call, '主控轮 1 应有 agent_run 的产物格');
      const text = call.payload?.text ?? '';
      assert(
        text.includes('入口在 CLI 的 main.rs'),
        `平级调用的返回值应是研究员这一轮的终答（实际: ${text.slice(0, 300)}）`,
      );
      assert(
        text.includes(`[subagent_agent_adr: ${agentAdr(PEER)}]`),
        `结果应带回目标地址（实际: ${text.slice(-120)}）`,
      );

      // ── ③ 收件方看得见来源：谁在问、答复去哪 ──────────────────────────────
      const peerUser = walLines(peerWal)
        .filter((event) => event.kind === 'user.message')
        .map((event) => event.payload?.text ?? '')
        .find((body) => body.includes('入口在哪个文件'));
      assert(peerUser, '研究员应收到这次投递');
      assert(
        peerUser.includes('来自智能体「') && peerUser.includes(agentAdr(AID)),
        `投递正文应带来源行（实际: ${JSON.stringify(peerUser?.slice(0, 200))}）`,
      );
      assert(
        peerUser.includes('你的本轮答复会作为结果返回给它'),
        `来源行应交代答复去哪（实际: ${JSON.stringify(peerUser?.slice(0, 200))}）`,
      );

      // ── ④ 层级封口：子智能体不能再创建子智能体 ────────────────────────────
      const r2 = await runCli({
        ...base,
        agentAdr: agentAdr(AID),
        message: ASK_HELPER,
        timeoutMs: 180_000,
      });
      assertEq(r2.code, 0, `主控轮 2 退出码（stderr: ${r2.stderr.slice(0, 600)}）`);
      assert(
        r2.stdout.includes('帮手说整理好了'),
        `主控轮 2 收尾正文（实际: ${JSON.stringify(r2.stdout)}）`,
      );

      const helperSid = /\[subagent_agent_adr: vap:\/\/agent\/([^\]]+)\]/.exec(
        lastArtifact(walLines(leadWal), 'agent_run')?.payload?.text ?? '',
      )?.[1];
      assert(helperSid, '主控轮 2 的 agent_run 结果应带回子智能体地址');
      const helperWal = join(hd.homedir, 'agent', AID, 'agents', helperSid, V2_WAL);
      await waitFor(() => readFileSyncSafe(helperWal).includes('artifact.added'), {
        what: '帮手子智能体的产物格入格',
        timeoutMs: 30_000,
      });
      const nested = lastArtifact(walLines(helperWal), 'agent_run');
      assert(nested, '帮手应尝试过一次 agent_run（用例才判得到层级封口）');
      assert(
        (nested.payload?.text ?? '').includes('不能再创建子智能体'),
        `子智能体的新建形态应被拒（实际: ${(nested.payload?.text ?? '').slice(0, 300)}）`,
      );
    } finally {
      await llm.stop();
      cleanupHomedir(hd);
    }
  },
);
