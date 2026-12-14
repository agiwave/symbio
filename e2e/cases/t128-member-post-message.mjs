import './_selfrun.mjs';
// T128 成员能力 post_message：发言不绑轮次、目标地址中性、容器由地址决定。
//
// ## 本用例钉的是「智能体成员模型」的四条判据（DE-067 §1、§2）
//
// | # | 用户应该看到 | 判据 |
// |---|---|---|
// | 1 | 不在群聊轮里的智能体也能往群里说话 | **对话轮**的工具面就有 `post_message`（且没有只在群里才有的 `chat_members`），消息真的落进房间 |
// | 2 | 智能体知道自己在哪些群 | 工具描述里带着派生的房间清单（房间标题 + 地址），不另开一个工具 |
// | 3 | 同一个工具既能群发也能私聊 | 打到智能体地址 ⇒ 落进对方智能体并开轮，回执标 `container: agent` |
// | 4 | 投错容器当场看得见，不是静默成功 | 私聊带 `mentions` ⇒ 工具结果是一句可读的拒绝，对方什么也没收到 |
//
// ## 为什么这四条要合成一个用例
//
// 它们是同一条结构要求的四面：发言是**成员能力**而不是轮次能力。早先发言工具只在
// 群聊轮注册，于是心跳轮与对话轮里的智能体没有发言能力；目标参数又叫 `room_adr`，
// 把「容器」写进了参数名，而容器本来就该由地址形状决定。判据 1 与 3 一起才说明
// 「一个地址、一个动作、两种容器」真的成立。
//
// ## 已知边界（不在本用例的判据里）
//
// 私聊**投得到、认不出**：收件箱消息的作者由宿主铸成本机用户，所以对方按「用户发来
// 一条消息」处理。补齐要先动 DE-063 §3.2 的身份注入表，故这里只判「落进了谁的智能体」，
// 不判「对方知道是谁发的」。
import {
  MockLlm,
  makeHomedir,
  dialogFaceOff,
  cleanupHomedir,
  agentAdr,
  modelAdr,
  nextPort,
  startLongLivedCli,
  readAgentMessages,
  vdfsRoot,
  trimAddr,
  waitFor,
  assert,
  assertEq,
  defineCase,
  providerConfig,
  PROVIDER_ID,
} from '../helpers.mjs';

/** 主控智能体：本用例的每一次发言都来自它的**对话轮**，不是群聊轮。 */
const AID = 'e2e-t128-member';
/** 私聊对象：有独立智能体的平级智能体。 */
const PEER = 'researcher';

const ROOM_TITLE = '成员能力验证群';
const ASK_SEED = '先自我介绍一下';
const ASK_ROOM = '在群里说一句';
const ASK_DM = '私聊研究员一句';
const ASK_DM_MENTION = '再私聊一次但带上点名';

const ROOM_TEXT = '我在群里主动说的一句。';
const DM_TEXT = '这是一条私聊，不进任何房间。';

/** 消息正文的读法：房间与智能体两侧的正文形状不同，判「在不在」就整条序列化。 */
const blob = (value) => JSON.stringify(value ?? null);

/**
 * 工具回执里的容器标记。回执是 `{"container":…,"id":…}`，它作为**工具消息的正文**
 * 嵌在模型请求体里，于是引号又被转义一层（`\"container\":\"room\"`）；判「回执标了
 * 哪个容器」之前先把转义拍平，空格与转写形状都不该成为判据的一部分。
 */
const flat = (body) => body.replace(/\\+"/g, '"');
const RECEIPT_ROOM = /"container"\s*:\s*"room"/;
const RECEIPT_AGENT = /"container"\s*:\s*"agent"/;

export default defineCase(
  'T128 成员能力 post_message：对话轮里主动群发 + 私聊另一个智能体 + 容器字段越界即拒',
  async () => {
    const llm = await new MockLlm([
      { id: 'peer-seed', match: ASK_SEED, once: true, content: '我是研究员，负责查资料。' },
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
        // 对话面三项关掉：本用例判的是投递面，分类/措辞请求会抢走 mock 场景。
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

    try {
      await cli.waitGatewayReady(30_000, 't128 gateway');
      const dataOf = (response, what) => {
        assertEq(response.status, 200, `${what}：${JSON.stringify(response.body).slice(0, 400)}`);
        return response.body?.data;
      };
      const readJson = async (path, what) =>
        JSON.parse(dataOf(await cli.actionInvoke(path, 'vdfs.read', { parts: ['body'] }), what).body?.content?.text);
      /** 建智能体：`vdfs.write` + `create`，与 t90 同一条创建路径。 */
      const createSession = async (aid) => {
        const addr = `${await vdfsRoot(cli)}/agent/${aid}`;
        const created = await cli.actionInvoke(addr, 'vdfs.write', {
          content: {
            create: true,
            text: JSON.stringify({
              metadata: { workdir: hd.workdir, mode: 'auto', risk_level: 'medium' },
            }),
          },
        });
        assertEq(created.status, 200, `创建智能体 ${aid}：${JSON.stringify(created.body).slice(0, 300)}`);
        return addr;
      };
      /** 开一轮：投递到智能体地址即开轮（与前端 / 通道同一条动作）。 */
      const say = async (addr, text) => {
        const sent = await cli.actionInvoke(addr, 'message.post', { text });
        assertEq(sent.status, 200, `投递「${text}」：${JSON.stringify(sent.body).slice(0, 300)}`);
      };
      /**
       * 等主控这一轮**收束**。
       *
       * 工具结果是在「投出去了」之后才回到模型面前的，而房间落库发生在工具调用**中途**；
       * 只等落库就取样，取到的那一批请求里还没有回执。等终答正文出现，回执那一发必然
       * 已经发出去了。
       */
      const waitFinal = (text) =>
        waitFor(
          async () => blob(await readAgentMessages(cli, AID)).includes(text),
          { what: `主控轮收束（等「${text}」）；stderr: ${cli.out.stderr.slice(-800)}`, timeoutMs: 90_000 },
        );

      const peerAdr = await createSession(PEER);
      await createSession(AID);
      // 私聊目标是**智能体地址**（`vap://agent/<id>`），不是 VDFS 路径：容器由地址
      // 形状决定，形状不对就会落到房间那一支去。
      const peerAgentAdr = agentAdr(PEER);

      // 种子：研究员先有自己的一轮（私聊的落点是一个已经活着的智能体）。
      await say(peerAdr, ASK_SEED);
      await waitFor(async () => (await readAgentMessages(cli, PEER))?.length > 0, {
        what: `研究员种子轮落库；stderr: ${cli.out.stderr.slice(-800)}`,
        timeoutMs: 90_000,
      });

      // 房间：成员只有主控。
      const root = await vdfsRoot(cli);
      const created = dataOf(
        await cli.actionInvoke(`${root}/chat`, 'vdfs.write', {
          content: { text: JSON.stringify({ title: ROOM_TITLE, members: [agentAdr(AID)] }) },
        }),
        '创建房间',
      );
      const roomAdr = created.adr;
      const roomPath = trimAddr(roomAdr);
      assert(roomAdr, `创建动作应给出完整 adr（实际: ${JSON.stringify(created)}）`);

      // 房间地址只有跑起来才知道，场景表在这一刻换成真地址。
      await llm.setPlan([
        {
          id: 'room-post',
          match: ASK_ROOM,
          once: true,
          toolCalls: [
            {
              id: 'post-to-room',
              name: 'post_message',
              arguments: { target_adr: roomAdr, text: ROOM_TEXT },
            },
          ],
        },
        { id: 'room-final', match: ASK_ROOM, afterTool: true, content: '已在群里发言。' },
        {
          id: 'dm-post',
          match: ASK_DM,
          once: true,
          toolCalls: [
            {
              id: 'post-to-peer',
              name: 'post_message',
              arguments: { target_adr: peerAgentAdr, text: DM_TEXT },
            },
          ],
        },
        // 私聊在工具调用里就地开对方的一轮，那一轮也要有应答。
        { id: 'peer-answer', match: DM_TEXT, once: true, content: '收到，不进房间。' },
        { id: 'dm-final', match: ASK_DM, afterTool: true, content: '已私聊研究员。' },
        {
          id: 'dm-mention',
          match: ASK_DM_MENTION,
          once: true,
          toolCalls: [
            {
              id: 'post-bad',
              name: 'post_message',
              arguments: {
                target_adr: peerAgentAdr,
                text: '私聊里带点名应当被拒。',
                mentions: [peerAgentAdr],
              },
            },
          ],
        },
        { id: 'dm-mention-final', match: ASK_DM_MENTION, afterTool: true, content: '点名被拒了。' },
      ]);

      // ── ① 对话轮里主动群发：发言能力不绑轮次 ────────────────────────────────
      const beforeRound1 = (await llm.requests()).length;
      await say(agentAdr(AID), ASK_ROOM);
      await waitFor(
        async () => {
          const snapshot = await readJson(roomPath, '读取房间').catch(() => null);
          return blob(snapshot?.messages).includes(ROOM_TEXT);
        },
        { what: `房间应收到对话轮里的发言；stderr: ${cli.out.stderr.slice(-800)}`, timeoutMs: 90_000 },
      );

      const snapshot = await readJson(roomPath, '回读房间');
      const posted = snapshot.messages.find((message) => blob(message).includes(ROOM_TEXT));
      assertEq(
        posted.principal?.principal_adr,
        agentAdr(AID),
        '发言者应是从智能体解析出来的那个智能体（模型参数里没有这一项）',
      );
      assert(
        typeof posted.seq === 'number' && posted.seq > 0,
        `房间发言应有 seq 锚（实际: ${JSON.stringify(posted.seq)}）`,
      );

      await waitFinal('已在群里发言。');
      const round1 = (await llm.requests()).slice(beforeRound1).map((r) => JSON.stringify(r.body));
      const tools = JSON.parse(round1[0]).tools ?? [];
      const surface = tools.map((tool) => tool.function?.name);
      assert(surface.includes('post_message'), `对话轮的工具面应有 post_message（实际: ${surface}）`);
      assert(
        !surface.includes('chat_members'),
        `成员管理是房间里的操作，对话轮不该有（实际: ${surface}）`,
      );
      // ── ② 在场是派生视图：清单随工具描述走，不另开一个工具 ──────────────────
      const description = tools.find((tool) => tool.function?.name === 'post_message')
        ?.function?.description ?? '';
      assert(
        description.includes('你加入的群聊') && description.includes(ROOM_TITLE) && description.includes(roomAdr),
        `工具描述应带派生的房间清单（实际: ${description.slice(-400)}）`,
      );
      assert(
        round1.some((body) => RECEIPT_ROOM.test(flat(body))),
        `群发回执应如实标容器（请求数 ${round1.length}｜${flat(round1.at(-1) ?? '').slice(-300)}）`,
      );

      // ── ③ 私聊：同一个工具打到智能体地址 ⇒ 落进对方智能体并开轮 ──────────────
      const beforeRound2 = (await llm.requests()).length;
      await say(agentAdr(AID), ASK_DM);
      await waitFor(
        async () => {
          const messages = (await readAgentMessages(cli, PEER)) ?? [];
          return blob(messages).includes(DM_TEXT);
        },
        { what: `研究员应收到私聊；stderr: ${cli.out.stderr.slice(-800)}`, timeoutMs: 90_000 },
      );
      await waitFinal('已私聊研究员。');

      const round2 = (await llm.requests()).slice(beforeRound2).map((r) => JSON.stringify(r.body));
      assert(
        round2.some((body) => RECEIPT_AGENT.test(flat(body))),
        `私聊回执应标 agent 容器（实际: ${flat(round2.at(-1) ?? '').slice(-400)}）`,
      );

      // ── ④ 容器字段越界即拒：私聊带 mentions 不是静默成功 ─────────────────────
      const beforeRound3 = (await llm.requests()).length;
      await say(agentAdr(AID), ASK_DM_MENTION);
      await waitFor(
        async () => {
          const bodies = (await llm.requests()).slice(beforeRound3).map((r) => JSON.stringify(r.body));
          return bodies.some((body) => body.includes('私聊不接受 mentions'));
        },
        { what: `越界点名应被当场拒绝；stderr: ${cli.out.stderr.slice(-800)}`, timeoutMs: 90_000 },
      );
      assert(
        !blob(await readAgentMessages(cli, PEER)).includes('私聊里带点名应当被拒。'),
        '被拒的私聊不应在对方那里留下任何消息',
      );
    } finally {
      cli.stop();
      await llm.stop();
      cleanupHomedir(hd);
    }
  },
);