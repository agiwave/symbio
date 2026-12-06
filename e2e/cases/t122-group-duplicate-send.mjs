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
      id: 'first-send',
      match: '请回复一次',
      once: true,
      toolCalls: [{ id: 'send-a', name: 'chat_send', arguments: { text: '同一句回复' } }],
    },
    {
      // 收到成功回执后模型又发了一遍完全相同的消息（真实模型上观察到的复读）。
      id: 'repeat-send',
      afterTool: true,
      once: true,
      toolCalls: [{ id: 'send-b', name: 'chat_send', arguments: { text: '同一句回复' } }],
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
    await invoke(path ? `vdfs/${path}` : 'vdfs', payload, { action: key }), `${key} ${path}`,
  );

  try {
    await waitFor(async () => (await invoke('vdfs', {}, { action: 'vdfs.root' })).status === 200, {
      what: `serve 就绪；stderr: ${stderr.join('').slice(-1200)}`, timeoutMs: 20_000,
    });
    const root = trimAddr((await action('', 'vdfs.root')).path);
    const created = await action(`${root}/chat`, 'chat.create', {
      title: '重复发言', members: [ASSISTANT],
    });
    const room = trimAddr(created.room_adr);
    await action(room, 'chat.send', { text: '请回复一次。', mentions: [ASSISTANT] });

    await waitFor(async () => {
      const snapshot = await action(room, 'chat.snapshot');
      return snapshot.messages.length >= 2;
    }, { what: '助手回复落入房间', timeoutMs: 10_000 });

    // 再等一轮收尾，确保第二次 chat_send 已经被处理（无论成功还是被拒绝）。
    await waitFor(async () => {
      const requests = await llm.requests();
      return requests.some((request) => (request.body.messages ?? []).some(
        (message) => message.role === 'tool' && String(message.content).includes('重复'),
      ));
    }, { what: '重复发送以显式错误回灌给模型', timeoutMs: 10_000 });

    const snapshot = await action(room, 'chat.snapshot');
    const assistantMessages = snapshot.messages.filter(
      (message) => message.principal.principal_adr === ASSISTANT,
    );
    assertEq(snapshot.messages.length, 2, '房间应只有用户消息与一条助手回复');
    assertEq(assistantMessages.length, 1, '同一成员重复的消息不得落成第二条');
    assertEq(assistantMessages[0].text, '同一句回复');

    const requests = await llm.requests();
    const rejection = requests
      .flatMap((request) => request.body.messages ?? [])
      .filter((message) => message.role === 'tool')
      .map((message) => String(message.content))
      .filter((content) => content.includes('重复'));
    assert(rejection.length >= 1, '模型必须看到「重复，未重复发送」的显式错误');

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
