import './_selfrun.mjs';
// T122 群聊重复发言：同一轮里模型重复发送完全相同的消息，只落一条，第二次以显式错误回灌。
// 判据是「自己最近发过的消息」而不是「紧邻的上一条」：真实模型会隔着几条把同一段再发一次。
import { spawn } from 'node:child_process';
import {
  MockLlm, makeHomedir, cleanupHomedir, cliExe, waitFor, assert, assertEq,
  defineCase, nextPort, providerConfig, PROVIDER_ID, makeAgentDir, agentAdr, trimAddr,
} from '../helpers.mjs';

const ASSISTANT = agentAdr('assistant');

export default defineCase('T122 群聊重复发言：同一成员重复的消息只落一条并显式拒绝', async () => {
  const llm = await new MockLlm([
    {
      id: 'duplicate-send',
      match: '请回复一次',
      once: true,
      // 同一批工具调用模拟模型复读：第一条成功，第二条被去重拒绝并随结果落盘。
      toolCalls: [
        { id: 'send-a', name: 'post_message', arguments: { text: '同一句回复' } },
        { id: 'send-b', name: 'post_message', arguments: { text: '同一句回复' } },
      ],
    },
    { id: 'rounds-done', afterTool: true, content: '（已知悉重复发送被拒绝，本轮结束）' },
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
  makeAgentDir(hd.homedir, { id: 'assistant', name: '助手', persona: '负责回复群聊' });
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

  try {
    await waitFor(async () => (await invoke('', {}, { action: 'vdfs.read', parts: ['node'] })).status === 200, {
      what: `serve 就绪；stderr: ${stderr.join('').slice(-1200)}`, timeoutMs: 20_000,
    });
    const root = trimAddr((await action('', 'vdfs.read', { parts: ['node'] })).path);
    const created = await action(`${root}/chat`, 'vdfs.write', {
      content: { text: JSON.stringify({ title: '重复发言', members: [ASSISTANT] }) },
    });
    const room = trimAddr(created.adr);
    await action(room, 'message.post', { text: '请回复一次。', mentions: [ASSISTANT] });

    await waitFor(async () => {
      const snapshot = JSON.parse((await action(room, 'vdfs.read', { parts: ['body'] })).body?.content?.text);
      return snapshot.messages.length >= 2;
    }, { what: '助手回复落入房间', timeoutMs: 10_000 });

    // 成功发言后本轮即收口，不再有下一次模型请求；直接重放同一发送，
    // 验证调用方会收到显式校验错误（同批第二个工具调用也走同一规则）。
    const duplicate = await invoke(room, { text: '同一句回复', author_adr: ASSISTANT }, { action: 'message.post' });
    assertEq(duplicate.status, 400, `重复发送应被拒绝：${JSON.stringify(duplicate.body)}`);
    assert(JSON.stringify(duplicate.body).includes('重复'), '错误应明确说明重复');

    const snapshot = JSON.parse((await action(room, 'vdfs.read', { parts: ['body'] })).body?.content?.text);
    const assistantMessages = snapshot.messages.filter(
      (message) => message.principal.principal_adr === ASSISTANT,
    );
    assertEq(snapshot.messages.length, 2, '房间应只有用户消息与一条助手回复');
    assertEq(assistantMessages.length, 1, '同一成员重复的消息不得落成第二条');
    assertEq(assistantMessages[0].text, '同一句回复');

    const assistantRequestsOf = async () => (await llm.requests()).filter((request) => String(
      request.body.messages?.find((message) => message.role === 'system')?.content ?? '',
    ).includes(`${ASSISTANT}（助手，你`));
    // 纠正请求在工具结果回灌后才发出：snapshot 先落库不等于这一趟往返已经到达 mock。
    // 并发 e2e 下两步之间会被调度拉开，先等到它出现再取请求表。
    await waitFor(
      async () => (await assistantRequestsOf()).some(
        (request) => request.body.messages?.at(-1)?.role === 'tool',
      ),
      { what: '重复发送被拒后的纠正请求到达 mock', timeoutMs: 20_000 },
    );
    const assistantRequests = await assistantRequestsOf();
    const correction = assistantRequests.find((request) => request.body.messages?.at(-1)?.role === 'tool');
    assert(correction, '同批发送一成功一失败后，必须再次请求模型处理失败结果');
    const toolText = JSON.stringify(correction.body.messages.filter((message) => message.role === 'tool'));
    assert(toolText.includes('重复'), `回灌的工具结果应包含重复错误：${toolText.slice(0, 800)}`);

    const rejection = [JSON.stringify(duplicate.body)];

    console.log(JSON.stringify({
      messages: snapshot.messages.map((message) => ({
        seq: message.seq,
        from: message.principal.principal_adr,
        text: message.text,
      })),
      rejection: rejection[0].slice(0, 200),
    }));
  } catch (error) {
    throw new Error(`${error.message}\n--- CLI stderr ---\n${stderr.join('').slice(-4000)}`);
  } finally {
    child.kill();
    llm.stop();
    cleanupHomedir(hd);
  }
});
