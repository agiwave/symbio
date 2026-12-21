import './_selfrun.mjs';
// 成员轮失败必须产生事实（DE-067 §3）：成员轮模型故障 ⇒ 框架以失败成员为作者向房间发
// 一条无点名失败通报；它按回执规则自动回到派活人（带「派活回执」标记）；失败成员不被
// 自己的通报唤醒，处理进度推进到尝试点（同一条旧派活不会再被投成未读）——再处理只走
// 派活人的新消息。
import { spawn } from 'node:child_process';
import {
  MockLlm, makeHomedir, cleanupHomedir, cliExe, waitFor, assert, assertEq,
  defineCase, nextPort, providerConfig, PROVIDER_ID, makeAgentDir, agentAdr, trimAddr,
} from '../helpers.mjs';

const LEAD = agentAdr('lead');
const WORKER = agentAdr('worker');

const ASK = '把报表模块的后端接口补上，你来安排。';
const DISPATCH = '后端接口由你来补，做完直接说一句。';

export default defineCase('T129 成员轮失败通报：回执回到派活人 · 无自重试环', async () => {
  const llm = await new MockLlm([
    {
      id: 'lead-dispatch',
      matchSystem: 'agent/lead（主控，你',
      match: ASK,
      once: true,
      toolCalls: [{
        id: 'lead-to-worker',
        name: 'post_message',
        arguments: {
          text: DISPATCH,
          mentions: [WORKER],
        },
      }],
    },
    {
      // 成员轮的模型故障：400 不可重试，一轮恰一个请求——启动轮数的计数不被
      // 客户端退避重试放大（500 会重试 4 次，mock 记下 5 个相同请求）。
      id: 'worker-failure',
      matchSystem: 'agent/worker（成员，你',
      match: DISPATCH,
      status: 400,
      error: 'mock 注入的客户端错误',
    },
    {
      id: 'lead-failure-handling',
      matchSystem: 'agent/lead（主控，你',
      match: '【本轮失败】',
      once: true,
      // 收到失败通报后的处置：不再点名，链路到此为止。
      toolCalls: [{
        id: 'lead-final',
        name: 'post_message',
        arguments: { text: '收到失败通报：成员本轮没有产出，接口任务保持未处理，等待改派。' },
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
  makeAgentDir(hd.homedir, { id: 'worker', name: '成员', persona: '负责实现后端接口' });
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
        text: JSON.stringify({ title: '报表模块接口', members: [LEAD, WORKER] }),
      },
    });
    const room = trimAddr(created.adr);
    await action(room, 'message.post', { text: ASK, mentions: [LEAD] });

    let current;
    await waitFor(async () => {
      current = await snapshot(room);
      return current.messages.some((message) => message.text.startsWith('收到失败通报'));
    }, { what: '失败通报回到派活人并由主控处置', timeoutMs: 30_000 });

    // 房间恰好四条：人点名派活 → 主控点名成员 → 成员的失败通报（框架代发）→ 主控处置。
    const texts = current.messages.map((message) => ({
      from: message.principal.principal_adr,
      text: message.text,
      mentions: message.mentions,
    }));
    assertEq(texts.length, 4, `房间应恰好四条消息（实际 ${JSON.stringify(texts)}）`);
    assertEq(texts[0].from, 'vap://person/local', '第一条应来自人');
    assertEq(texts[0].mentions, [LEAD], '人只点名主控');
    assertEq(texts[1].from, LEAD);
    assertEq(texts[1].mentions, [WORKER], '主控把活派给成员');
    assertEq(texts[2].from, WORKER, '失败通报以失败成员为作者');
    assertEq(texts[2].mentions ?? [], [], '失败通报无点名——靠回执规则回到派活人');
    assert(texts[2].text.startsWith('【本轮失败】'), `通报正文应标明本轮失败：${texts[2].text}`);
    assertEq(texts[3].from, LEAD);
    assertEq(texts[3].mentions ?? [], [], '主控处置后不再点名，链路终止');

    // 链路终止：静置窗口里不再长出新消息。
    await new Promise((resolve) => setTimeout(resolve, 1500));
    const settled = await snapshot(room);
    assertEq(settled.messages.length, 4, '处置之后不应再有人被叫起来');

    // 失败成员不被自己的通报唤醒：成员只被派活启动过一轮，没有自重试环。
    const group = await groupRequests();
    const starts = (adr, title) => group
      .filter((request) => !request.isToolResult
        && request.system.includes(`${adr}（${title}，你`));
    assertEq(starts(WORKER, '成员').length, 1, '成员只应被派活启动一轮（无自重试环）');
    assertEq(starts(LEAD, '主控').length, 2, '主控应被启动两轮：人的消息 + 失败回执');
    const handback = starts(LEAD, '主控').find((request) => request.lastUser.includes('【本轮失败】'));
    assert(handback, '失败通报应作为一轮输入送到主控');
    assert(handback.lastUser.includes('（派活回执）'), '失败通回报执应带「派活回执」标记');

    // 处理进度推进到本次尝试点：派活消息已被消费，不会再被投成未读——这是
    // 「无自重试环」在进度面上的落点（通报本身与房间里任何新消息都会触发调度）。
    const dispatchSeq = current.messages[1].seq;
    const workerWm = await stateOf(room, WORKER);
    assert(
      workerWm.last_seq >= dispatchSeq,
      `成员进度应覆盖已尝试的派活消息（last_seq=${workerWm.last_seq}，派活 seq=${dispatchSeq}）`,
    );
    const leadWm = await stateOf(room, LEAD);
    assert(
      leadWm.last_seq >= current.messages.at(-1).seq,
      '主控成功两轮，水位应覆盖最后一条消息',
    );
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