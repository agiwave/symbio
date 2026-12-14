import './_selfrun.mjs';
// T123 主控型协作：人把一件事交给主控，主控依次派给设计、开发；接手者做完直接发言，
// 结果作为「派活回执」自动回到主控，主控验收后再派下一步，最后收尾不再点名。
import { spawn } from 'node:child_process';
import {
  MockLlm, makeHomedir, cleanupHomedir, cliExe, waitFor, assert, assertEq,
  defineCase, nextPort, providerConfig, PROVIDER_ID, makeAgentDir, agentAdr, trimAddr,
} from '../helpers.mjs';

const LEAD = agentAdr('lead');
const DESIGNER = agentAdr('designer');
const DEVELOPER = agentAdr('developer');

const ASK = '帮我做一个产品落地页，你来安排：先设计，再开发。';

export default defineCase('T123 主控型协作：派活→回执→下一步→收尾', async () => {
  const llm = await new MockLlm([
    {
      id: 'lead-dispatch-design',
      matchSystem: 'agent/lead（主控，你',
      match: ASK,
      once: true,
      toolCalls: [{
        id: 'lead-to-designer',
        name: 'post_message',
        arguments: {
          text: '设计师先出页面结构和视觉稿，一句话说明。',
          mentions: [DESIGNER],
        },
      }],
    },
    {
      id: 'designer-report',
      matchSystem: 'agent/designer（设计师，你',
      match: '设计师先出页面结构和视觉稿',
      once: true,
      // 接手者不点名任何人：结果仍然回到主控（框架算的回执）。
      toolCalls: [{
        id: 'designer-done',
        name: 'post_message',
        arguments: { text: '设计稿：顶部标题、中间三栏特性、底部行动按钮。' },
      }],
    },
    {
      id: 'lead-dispatch-develop',
      matchSystem: 'agent/lead（主控，你',
      match: '设计稿：顶部标题',
      once: true,
      toolCalls: [{
        id: 'lead-to-developer',
        name: 'post_message',
        arguments: {
          text: '开发者按设计稿实现 index.html 与样式。',
          mentions: [DEVELOPER],
        },
      }],
    },
    {
      id: 'developer-report',
      matchSystem: 'agent/developer（开发者，你',
      match: '开发者按设计稿实现 index.html',
      once: true,
      toolCalls: [{
        id: 'developer-done',
        name: 'post_message',
        arguments: { text: '已生成 index.html 与 style.css，三栏布局。' },
      }],
    },
    {
      id: 'lead-summary',
      matchSystem: 'agent/lead（主控，你',
      match: '已生成 index.html 与 style.css',
      once: true,
      // 收尾不再点名：链路到此为止。
      toolCalls: [{
        id: 'lead-final',
        name: 'post_message',
        arguments: { text: '完成：设计稿与页面文件都已收到回执，落地页就绪。' },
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
  makeAgentDir(hd.homedir, { id: 'lead', name: '主控', persona: '负责拆解任务、派活与验收' });
  makeAgentDir(hd.homedir, { id: 'designer', name: '设计师', persona: '负责页面结构与视觉' });
  makeAgentDir(hd.homedir, { id: 'developer', name: '开发者', persona: '负责实现页面文件' });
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
  const groupRequests = async () => {
    const requests = await llm.requests();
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
      content: {
        text: JSON.stringify({ title: '落地页项目', members: [LEAD, DESIGNER, DEVELOPER] }),
      },
    });
    const room = trimAddr(created.adr);
    await action(room, 'message.post', { text: ASK, mentions: [LEAD] });

    let current;
    await waitFor(async () => {
      current = await snapshot(room);
      return current.messages.some((message) => message.text.startsWith('完成：'));
    }, { what: '主控派设计→开发并收尾', timeoutMs: 15_000 });

    // 房间只有一条人发言之后的一条完整流水：派设计 → 回执 → 派开发 → 回执 → 收尾。
    const texts = current.messages.map((message) => ({
      from: message.principal.principal_adr,
      text: message.text,
      mentions: message.mentions,
    }));
    assertEq(texts.length, 6, `房间应恰好六条消息（实际 ${JSON.stringify(texts)}）`);
    assertEq(texts[0].from, 'vap://person/local', '第一条应来自人');
    assertEq(texts[0].mentions, [LEAD], '人只点名主控');
    assertEq(texts[1].from, LEAD);
    assertEq(texts[1].mentions, [DESIGNER], '主控第一步派给设计师');
    assertEq(texts[2].from, DESIGNER, '设计师接手');
    assertEq(texts[2].mentions ?? [], [], '接手者不点名任何人');
    assertEq(texts[3].from, LEAD);
    assertEq(texts[3].mentions, [DEVELOPER], '主控第二步派给开发者');
    assertEq(texts[4].from, DEVELOPER);
    assertEq(texts[4].mentions ?? [], []);
    assertEq(texts[5].from, LEAD);
    assertEq(texts[5].mentions ?? [], [], '收尾不再点名');
    assert(texts[5].text.startsWith('完成：'), '最后一条应是主控的收尾说明');

    // 链路终止：静置窗口里不再长出新消息。
    await new Promise((resolve) => setTimeout(resolve, 1500));
    const settled = await snapshot(room);
    assertEq(settled.messages.length, 6, '收尾之后不应再有人被叫起来');

    // 回执真的送到了主控（不是设计师自己再点一次名），其他人没有被卷进来。
    const group = await groupRequests();
    const starts = (adr, title) => group
      .filter((request) => !request.isToolResult
        && request.system.includes(`${adr}（${title}，你`));
    assertEq(starts(LEAD, '主控').length, 3, '主控应被启动三轮：人的消息 + 两次回执');
    assertEq(starts(DESIGNER, '设计师').length, 1, '设计师只被主控的派活启动一轮');
    assertEq(starts(DEVELOPER, '开发者').length, 1, '开发者只被主控的派活启动一轮');
    const handbacks = starts(LEAD, '主控')
      .filter((request) => request.lastUser.includes('（派活回执）'));
    assertEq(handbacks.length, 2, '两次回执都应带「派活回执」标记送到主控');
    assertEq(
      starts(DESIGNER, '设计师').filter((request) => request.lastUser.includes(ASK)).length,
      0,
      '设计师的首轮输入不得是人的原始消息',
    );

    const lastSeq = settled.messages.at(-1).seq;
    for (const [name, principal] of [['lead', LEAD], ['designer', DESIGNER], ['developer', DEVELOPER]]) {
      const wm = await stateOf(room, principal);
      assert(wm.last_seq >= lastSeq, `${name} 水位应覆盖最后一条消息`);
    }
  } catch (error) {
    const diagnostic = await groupRequests().catch(() => []);
    const detail = diagnostic.map((request) => ({
      identities: request.system.match(/- vap:\/\/agent\/[^\n]+/g),
      lastUser: request.lastUser.slice(0, 400),
    }));
    throw new Error(`${error.message}\n--- LLM requests ---\n${JSON.stringify(detail, null, 2)}\n--- CLI stderr ---\n${stderr.join('').slice(-6000)}`);
  } finally {
    child.kill();
    llm.stop();
    cleanupHomedir(hd);
  }
});
