import './_selfrun.mjs';
// T124 群聊自主扩编：主控先 vdfs_read 读房间（成员 + 候选）、vdfs_write 邀请已有
// developer、再 vdfs_write 具名地址（create=true）创建 tester 并邀请入群；
// 人再发第二条需求后，主控按运行时地址分别派活。新成员不回放加入前历史。
import { spawn } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  MockLlm, makeHomedir, cleanupHomedir, cliExe, waitFor, assert, assertEq,
  defineCase, nextPort, providerConfig, PROVIDER_ID, makeAgentDir, agentAdr, trimAddr,
} from '../helpers.mjs';

const LEAD = agentAdr('lead');
const DEVELOPER = agentAdr('developer');
// 新角色由模型自己起名（路径末段即智能体 id），地址静态可知。
const TESTER = agentAdr('tester');
const SETUP = '先扩编：查看候选，邀请开发者，再创建一名测试员。';
const DELIVERY = '现在让开发者实现，再让测试员验证，最后收尾。';

// 房间地址在用例运行时才产生：场景里先用占位，建好房间后整份替换。
const ROOM = '__ROOM__';

export default defineCase('T124 群聊成员发现、邀请与创建', async () => {
  const llm = await new MockLlm([
    {
      id: 'lead-list', matchSystem: 'agent/lead（主控，你', match: SETUP, once: true,
      toolCalls: [{ id: 'list-1', name: 'vdfs_read', arguments: { path: ROOM } }],
    },
    {
      id: 'lead-invite-existing', matchSystem: 'agent/lead（主控，你',
      once: true, afterTool: true,
      toolCalls: [{
        id: 'invite-1', name: 'vdfs_write',
        arguments: {
          path: `${ROOM}/members`,
          text: JSON.stringify({ principal_adr: DEVELOPER }),
        },
      }],
    },
    {
      id: 'lead-create-tester', matchSystem: 'agent/lead（主控，你',
      once: true, afterTool: true,
      toolCalls: [{
        id: 'create-1', name: 'vdfs_write',
        arguments: {
          path: TESTER,
          create: true,
          text: JSON.stringify({
            title: '测试员',
            metadata: {
              description: '负责验证页面并报告问题',
              instructions: '你是测试员。只做被点名的验证工作，完成后用 post_message 汇报，不点名任何人。',
            },
          }),
        },
      }],
    },
    {
      id: 'lead-invite-tester', matchSystem: 'agent/lead（主控，你',
      once: true, afterTool: true,
      toolCalls: [{
        id: 'invite-2', name: 'vdfs_write',
        arguments: {
          path: `${ROOM}/members`,
          text: JSON.stringify({ principal_adr: TESTER }),
        },
      }],
    },
    { id: 'setup-done', matchSystem: 'agent/lead（主控，你', once: true, afterTool: true,
      toolCalls: [{ id: 'setup-summary', name: 'post_message', arguments: { text: '团队已组建。' } }] },
    {
      id: 'lead-dispatch-developer', matchSystem: 'agent/lead（主控，你', match: DELIVERY, once: true,
      toolCalls: [{
        id: 'dispatch-dev', name: 'post_message',
        arguments: { text: '开发者准备页面文件。', mentions: [DEVELOPER] },
      }],
    },
    {
      id: 'developer-report', matchSystem: 'agent/developer（开发者，你',
      match: '开发者准备页面文件', once: true,
      toolCalls: [{ id: 'dev-done', name: 'post_message', arguments: { text: '页面文件已完成。' } }],
    },
    {
      id: 'lead-dispatch-tester', matchSystem: 'agent/lead（主控，你',
      match: '页面文件已完成', once: true,
      // 第二阶段前通过 setPlan 注入真实 tester 地址。
      toolCalls: [{ id: 'dispatch-test', name: 'post_message', arguments: { text: '测试员检查页面。', mentions: ['__TESTER__'] } }],
    },
    {
      id: 'tester-report', matchSystem: '测试员', match: '测试员检查页面', once: true,
      toolCalls: [{ id: 'test-done', name: 'post_message', arguments: { text: '测试通过，没有发现问题。' } }],
    },
    {
      id: 'lead-summary', matchSystem: 'agent/lead（主控，你', match: '测试通过', once: true,
      toolCalls: [{ id: 'lead-done', name: 'post_message', arguments: { text: '团队已完成开发与测试。' } }],
    },
    { id: 'rounds-done', afterTool: true, content: '（本轮结束）' },
  ]).start();

  const port = nextPort();
  const hd = makeHomedir({
    providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
    pluginConfigs: {
      sandbox: {},
      gateway: {
        inbound_enabled: true, inbound_protocol: 'http', inbound_bind: '127.0.0.1',
        inbound_port: port, inbound_token: '', inbound_readonly: false,
      },
    },
  });
  makeAgentDir(hd.homedir, { id: 'lead', name: '主控', persona: '负责组建团队并派活' });
  makeAgentDir(hd.homedir, { id: 'developer', name: '开发者', persona: '负责实现页面' });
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
    assertEq(response.status, 200, `${what}：${JSON.stringify(response.body).slice(0, 600)}`);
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

  try {
    await waitFor(async () => (await invoke('', {}, { action: 'vdfs.read', parts: ['node'] })).status === 200, {
      what: `serve 就绪；stderr: ${stderr.join('').slice(-1200)}`, timeoutMs: 20_000,
    });
    const root = trimAddr((await action('', 'vdfs.read', { parts: ['node'] })).path);
    const created = await action(`${root}/chat`, 'vdfs.write', {
      content: { text: JSON.stringify({ title: '自主扩群', members: [LEAD] }) },
    });
    const room = trimAddr(created.adr);
    const withRoom = (scenarios) => scenarios.map((scenario) => ({
      ...scenario,
      toolCalls: scenario.toolCalls?.map((call) => ({
        ...call,
        arguments: JSON.parse(JSON.stringify(call.arguments).replaceAll(ROOM, room)),
      })),
    }));
    await llm.setPlan(withRoom(llm.plan.scenarios), llm.plan.fallback ?? null);
    await action(room, 'message.post', { text: SETUP, mentions: [LEAD] });

    let current;
    await waitFor(async () => {
      current = await snapshot(room);
      return current.messages.some((message) => message.text === '团队已组建。');
    }, { what: '读房间→邀请开发者→创建并邀请测试员→组建完成', timeoutMs: 20_000 });

    let members = current.members.map((member) => member.principal.principal_adr).sort();
    console.error(`[t124] 扩编后成员：${members.join(', ')}`);
    assert(members.includes(DEVELOPER), `开发者应已入群：${members.join(',')}`);
    let tester = members.find((address) => address.startsWith('vap://agent/')
      && ![LEAD, DEVELOPER].includes(address));
    assert(tester, `应存在第三个新建 agent：${members.join(',')}`);
    assertEq(tester, TESTER, '模型用路径末段命名新智能体');

    const testerId = tester.split('/').pop();
    const definitionPath = join(hd.homedir, 'agent', testerId, 'agent.json');
    assert(existsSync(definitionPath), `新智能体应落盘：${definitionPath}`);
    const definition = JSON.parse(readFileSync(definitionPath, 'utf8'));
    assertEq(definition.metadata.title, '测试员');
    assertEq(definition.metadata.enabled, true);
    assertEq(definition.metadata.auto_reply, true);
    assertEq(definition.metadata.workdir, hd.workdir, '必须继承主控工作目录');
    assert(!('principal_adr' in definition.metadata), '模型不能指定主体地址');

    // 把运行时生成的 tester 地址注入第二阶段场景；不要求 mock 理解工具返回值。
    const nextScenarios = llm.plan.scenarios.map((scenario) => scenario.id === 'lead-dispatch-tester'
      ? {
        ...scenario,
        toolCalls: scenario.toolCalls.map((call) => ({
          ...call,
          arguments: { ...call.arguments, mentions: [tester] },
        })),
      }
      : scenario);
    await llm.setPlan(nextScenarios, llm.plan.fallback ?? null);

    await action(room, 'message.post', { text: DELIVERY, mentions: [LEAD] });
    await waitFor(async () => {
      current = await snapshot(room);
      return current.messages.some((message) => message.text === '团队已完成开发与测试。');
    }, { what: '邀请成员与新建成员分别完成工作并回执', timeoutMs: 25_000 });

    const texts = current.messages.map((message) => ({
      from: message.principal.principal_adr,
      text: message.text,
      mentions: message.mentions ?? [],
    }));
    assert(texts.some((message) => message.from === DEVELOPER && message.text.includes('页面文件已完成')));
    assert(texts.some((message) => message.from === tester && message.text.includes('测试通过')));
    assertEq(texts.filter((message) => message.text === '开发者准备页面文件。').length, 1);
    assertEq(texts.filter((message) => message.text === '测试员检查页面。').length, 1);

    const lastSeq = current.messages.at(-1).seq;
    const testerWm = await stateOf(room, tester);
    assert(testerWm.last_seq >= lastSeq, `tester 水位应覆盖末条：${JSON.stringify(testerWm)}`);

    const requests = await llm.requests();
    const testerStarts = requests.filter((request) => {
      const system = request.body.messages?.find((m) => m.role === 'system')?.content ?? '';
      const last = request.body.messages?.at(-1);
      return system.includes(`${tester}（测试员，你`) && last?.role !== 'tool';
    });
    assertEq(testerStarts.length, 1, '测试员只应被加入后的点名启动一轮');
    const testerInput = testerStarts[0]?.body.messages?.filter((m) => m.role === 'user').at(-1)?.content ?? '';
    assert(!String(testerInput).includes(SETUP), '新成员不得回放加入前的组建需求');

    const before = await stateOf(room, DEVELOPER);
    // 重复邀请 = 再向成员集合写一次同一主体：水位不得被拉低或重置。
    await action(`${room}/members`, 'vdfs.write', {
      content: { text: JSON.stringify({ principal_adr: DEVELOPER }) },
    });
    const after = await stateOf(room, DEVELOPER);
    assert(after.last_seq >= before.last_seq, '重复邀请不得拉低或重置水位');
  } catch (error) {
    const requests = await llm.requests().catch(() => []);
    const recent = requests.slice(-12).map((request) => ({
      system: String(request.body.messages?.find((m) => m.role === 'system')?.content ?? '').slice(-500),
      tools: (request.body.tools ?? []).map((tool) => tool.function?.name),
      messages: (request.body.messages ?? []).slice(-3).map((m) => ({
        role: m.role, content: String(m.content ?? '').slice(0, 500), calls: m.tool_calls,
      })),
    }));
    throw new Error(`${error.message}\n--- recent LLM ---\n${JSON.stringify(recent, null, 2)}\n--- CLI stderr ---\n${stderr.join('').slice(-6000)}`);
  } finally {
    child.kill();
    llm.stop();
    cleanupHomedir(hd);
  }
});
