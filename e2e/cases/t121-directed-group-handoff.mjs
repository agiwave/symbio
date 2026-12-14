import './_selfrun.mjs';
// T121 群聊定向调度：只 @研究员时写手不启动；研究员显式 @写手完成交接。
import { spawn } from 'node:child_process';
import {
  MockLlm, makeHomedir, cleanupHomedir, cliExe, waitFor, assert, assertEq,
  defineCase, nextPort, providerConfig, PROVIDER_ID, makeAgentDir, agentAdr, trimAddr,
} from '../helpers.mjs';

const RESEARCHER = agentAdr('researcher');
const WRITER = agentAdr('writer');

export default defineCase('T121 群聊定向调度：显式 @阻止抢答，智能体经 mentions 交接', async () => {
  const llm = await new MockLlm([
    {
      id: 'researcher-handoff',
      matchSystem: 'agent/researcher（研究员，你',
      match: '只请研究员调查',
      once: true,
      toolCalls: [{
        id: 'researcher-to-writer',
        name: 'post_message',
        arguments: {
          text: '请写手根据调查结果完成文稿。',
          mentions: [WRITER],
        },
      }],
    },
    {
      id: 'writer-reply',
      matchSystem: 'agent/writer（写手，你',
      match: '请写手根据调查结果完成文稿',
      once: true,
      toolCalls: [{
        id: 'writer-final',
        name: 'post_message',
        arguments: { text: '文稿已完成。' },
      }],
    },
    { id: 'rounds-done', afterTool: true, content: '（本轮结束）' },
  ]).start();
  const port = nextPort();
  const hd = makeHomedir({
    providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
    pluginConfigs: {
      sandbox: {},
      gateway: {
        inbound_enabled: true,
        inbound_protocol: 'http',
        inbound_bind: '127.0.0.1',
        inbound_port: port,
        inbound_token: '',
        inbound_readonly: false,
      },
    },
  });
  makeAgentDir(hd.homedir, { id: 'researcher', name: '研究员', persona: '负责调查' });
  makeAgentDir(hd.homedir, { id: 'writer', name: '写手', persona: '负责写作' });
  const child = spawn(cliExe(), [
    'serve', '--bind', '127.0.0.1', '--port', String(port), '--homedir', hd.homedir,
  ], { cwd: hd.workdir, stdio: ['ignore', 'pipe', 'pipe'] });
  const stderr = [];
  child.stderr.on('data', (chunk) => stderr.push(chunk.toString()));

  const invoke = async (path, payload, metadata = {}) => {
    const response = await fetch(`http://127.0.0.1:${port}/api/v1/invoke`, {
      method: 'POST',
      headers: { 'content-type': 'application/json', 'sec-fetch-site': 'same-origin' },
      body: JSON.stringify({ metadata: { path, ...metadata }, payload }),
    });
    return { status: response.status, body: await response.json().catch(() => null) };
  };
  const dataOf = (response, what) => {
    assertEq(response.status, 200, `${what}：${JSON.stringify(response.body).slice(0, 500)}`);
    return response.body?.data;
  };
  const action = async (path, key, payload = {}) => dataOf(
    await invoke(path || '', payload, { action: key }), `${key} ${path}`,
  );
  const snapshot = async (room) => JSON.parse(
    (await action(room, 'vdfs.read', { parts: ['body'] })).body?.content?.text,
  );
  /** 成员的读游标是状态资源：地址由快照给出，按地址读一份 JSON。 */
  const stateOf = async (room, principalAdr) => {
    const member = (await snapshot(room)).members
      .find((item) => item.principal.principal_adr === principalAdr);
    assert(member?.state_ref, `${principalAdr} 应有状态资源地址`);
    return JSON.parse((await action(member.state_ref, 'vdfs.read', { parts: ['body'] })).body?.content?.text);
  };
  let requests = [];
  const groupRequests = async () => {
    requests = await llm.requests();
    return requests
      .map((request) => {
        const system = request.body.messages?.find((m) => m.role === 'system')?.content ?? '';
        const lastUser = [...(request.body.messages ?? [])]
          .reverse().find((m) => m.role === 'user' && typeof m.content === 'string')?.content ?? '';
        return {
          system,
          lastUser,
          isToolResult: request.body.messages?.at(-1)?.role === 'tool',
        };
      })
      .filter((request) => request.system.includes('你正在参与群聊'));
  };

  try {
    await waitFor(async () => (await invoke('', {}, { action: 'vdfs.read', parts: ['node'] })).status === 200, {
      what: `serve 就绪；stderr: ${stderr.join('').slice(-1200)}`, timeoutMs: 20_000,
    });
    const root = trimAddr((await action('', 'vdfs.read', { parts: ['node'] })).path);
    const created = await action(`${root}/chat`, 'vdfs.write', {
      content: { text: JSON.stringify({ title: '定向交接', members: [RESEARCHER, WRITER] }) },
    });
    const room = trimAddr(created.adr);
    await action(room, 'message.post', {
      text: '只请研究员调查，写手先不要回答。',
      mentions: [RESEARCHER],
    });

    let current;
    await waitFor(async () => {
      current = await snapshot(room);
      return current.messages.some((message) => message.text === '文稿已完成。');
    }, { what: '研究员点名写手并由写手完成交接回复', timeoutMs: 10_000 });

    assertEq(current.messages.length, 3, '房间应恰好保留用户、研究员交接、写手回复三条消息');
    const [userMessage, handoff, reply] = current.messages;
    assertEq(userMessage.mentions, [RESEARCHER]);
    assertEq(handoff.principal.principal_adr, RESEARCHER);
    assertEq(handoff.mentions, [WRITER], '研究员交接必须落结构化 @');
    assertEq(reply.principal.principal_adr, WRITER);
    assertEq(reply.text, '文稿已完成。');

    // 等两轮收尾和轮末水位写完，再核对没有额外唤醒。
    await waitFor(async () => {
      const watermarks = await Promise.all([RESEARCHER, WRITER].map(async (principal) => (
        await stateOf(room, principal)
      ).last_seq));
      return watermarks.every((seq) => seq >= reply.seq);
    }, { what: '双方水位覆盖交接链最后一条消息', timeoutMs: 10_000 });

    const allGroup = await groupRequests();
    const rawGroupRequests = (await llm.requests())
      .filter((request) => request.body.messages?.some((m) => m.role === 'system'
        && String(m.content).includes('你正在参与群聊')));
    for (const request of rawGroupRequests) {
      const tools = (request.body.tools ?? []).map((tool) => tool.function?.name).filter(Boolean);
      assert(tools.includes('post_message'), `群聊工具面必须有 post_message（实际 ${tools.join(',')}）`);
      assert(!tools.includes('agent_run'), `群聊工具面不得有 agent_run（实际 ${tools.join(',')}）`);
    }
    const researcherTurns = allGroup.filter((request) => request.system.includes(`${RESEARCHER}（研究员，你`));
    const writerTurns = allGroup.filter((request) => request.system.includes(`${WRITER}（写手，你`));
    const researcherStarts = researcherTurns.filter((request) => !request.isToolResult);
    const writerStarts = writerTurns.filter((request) => !request.isToolResult);
    // 研究员的第二轮不是「被再次点名」：写手做完后没有点名任何人，它的第一条发言
    // 作为「派活回执」回到派活人（框架算的），派活人据此验收。
    assertEq(researcherStarts.length, 2, '研究员应被启动两轮：用户的 @ + 写手的回执');
    assertEq(writerStarts.length, 1, '写手只应被研究员的 @交接启动一轮');
    assertEq(writerTurns.filter((request) => request.lastUser.includes('只请研究员调查')).length, 0,
      '写手的本次投递不得包含明确 @研究员的用户消息');
    assertEq(writerStarts.filter((request) => request.lastUser.includes('请写手根据调查结果完成文稿')).length, 1,
      '写手的首轮输入必须来自 @交接');
    const handback = researcherStarts.filter((request) => request.lastUser.includes('文稿已完成'));
    assertEq(handback.length, 1, '写手未点名的完成回复应作为派活回执送到研究员');
    assert(handback[0].lastUser.includes('（派活回执）'), '回执必须在投递里标出来源');

    const watermarks = {};
    for (const [name, principal] of [['researcher', RESEARCHER], ['writer', WRITER]]) {
      watermarks[name] = (await stateOf(room, principal)).last_seq;
      assert(watermarks[name] >= reply.seq, `${name} 水位应覆盖最后房间序号`);
    }
    // 回执只叫醒派活人一次，之后不再有新消息：房间仍恰好三条。
    assertEq((await snapshot(room)).messages.length, 3, '回执不得引出新的房间发言');
    console.log(JSON.stringify({
      groupModelRequests: allGroup.length,
      handbacks: handback.length,
      researcherRequests: researcherTurns.length,
      writerRequests: writerTurns.length,
      messages: current.messages.map((m) => ({ seq: m.seq, from: m.principal.principal_adr, mentions: m.mentions })),
      watermarks,
    }));
  } catch (error) {
    const diagnostic = await groupRequests().catch(() => []);
    const detail = diagnostic.map((request) => ({
      identities: request.system.match(/- vap:\/\/agent\/[^\n]+/g),
      lastUser: request.lastUser.slice(0, 500),
    }));
    throw new Error(`${error.message}\n--- LLM requests ---\n${JSON.stringify(detail, null, 2)}\n--- CLI stderr ---\n${stderr.join('').slice(-6000)}`);
  } finally {
    child.kill();
    llm.stop();
    cleanupHomedir(hd);
  }
});
