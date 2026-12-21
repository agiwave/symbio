import './_selfrun.mjs';
// T130 重启恢复就绪闸：成员轮在途时进程被停（生产形态：serve 重启打断在途轮），
// 重启后恢复轮把未消费的派活重新接上。恢复任务在插件树装配窗口期就被 spawn——
// 模型插件挂载完成前跑轮会以「模型端口未装配」硬失败，把一次装配时序竞态记成
// 永久失败通报；就绪闸等端口可装配再排轮。判据：重启后恢复轮正常完成（成员应答
// 落房间）、全程不出现「【本轮失败】」假失败通报、恢复后房间静置稳定（无重试环）。
//
// 注意：成员进度资源只前进（标准写入取新旧较大值），无法用 API 回拨制造「未消费」；
// 本用例用「在途轮 + kill」还原生产形态——进度写在轮收口时，轮被打断水位自然落在
// 派活之后。
import { spawn } from 'node:child_process';
import {
  MockLlm, makeHomedir, cleanupHomedir, cliExe, waitFor, assert, assertEq,
  defineCase, nextPort, providerConfig, PROVIDER_ID, makeAgentDir, agentAdr, trimAddr,
} from '../helpers.mjs';

const ASSISTANT = agentAdr('assistant');
const DISPATCH = '把报表接口补完，做完说一句。';
const ANSWER = '恢复轮完成。';

export default defineCase('T130 重启恢复：在途轮被打断后，恢复轮重新接上派活且不与装配竞态出假失败通报', async () => {
  const llm = await new MockLlm([
    {
      // 4s 延迟把轮次撑开：测试在 mock 收到请求后、应答到达前停掉 serve，
      // 还原「在途轮被打断」的生产形态。恢复轮的请求同样命中这一条。
      id: 'worker-answer',
      match: DISPATCH,
      latencyMs: 4_000,
      toolCalls: [{
        id: 'done',
        name: 'post_message',
        arguments: { text: ANSWER },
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
  makeAgentDir(hd.homedir, { id: 'assistant', name: '助手', persona: '负责完成群聊里派到的活' });

  const startedAt = Date.now();
  const stderr = [];
  const spawnServe = () => {
    const child = spawn(cliExe(), [
      'serve', '--bind', '127.0.0.1', '--port', String(port), '--homedir', hd.homedir,
    ], { cwd: hd.workdir, stdio: ['ignore', 'pipe', 'pipe'] });
    child.stderr.on('data', (chunk) => {
      for (const line of chunk.toString().split('\n')) {
        if (line.trim()) stderr.push(`+${Date.now() - startedAt}ms ${line}`);
      }
    });
    return child;
  };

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
  const waitServeReady = (what) => waitFor(async () => {
    const response = await invoke('', {}, { action: 'vdfs.read', parts: ['node'] });
    return response.status === 200;
  }, { what, timeoutMs: 20_000 });

  let child = spawnServe();
  let room = '';
  let current;
  try {
    await waitServeReady(`serve 就绪；stderr: ${stderr.join('\n').slice(-1200)}`);
    const root = trimAddr((await action('', 'vdfs.read', { parts: ['node'] })).path);
    const created = await action(`${root}/chat`, 'vdfs.write', {
      content: { text: JSON.stringify({ title: '报表接口', members: [ASSISTANT] }) },
    });
    room = trimAddr(created.adr);
    await action(room, 'message.post', { text: DISPATCH, mentions: [ASSISTANT] });

    // 轮已在途（mock 已收到模型请求、应答还在 4s 延迟里）——此刻停进程：
    // 进度写在轮收口时，水位自然落在派活之前，重启后只剩恢复轮能接上。
    await waitFor(async () => {
      const requests = await llm.requests();
      return requests.some((request) => JSON.stringify(request.body).includes(DISPATCH));
    }, { what: '派活轮进入在途状态', timeoutMs: 20_000 });
    child.kill();
    await new Promise((resolve) => child.on('exit', resolve));
    await new Promise((resolve) => setTimeout(resolve, 300));

    child = spawnServe();
    await waitServeReady(`重启后 serve 就绪；stderr: ${stderr.join('\n').slice(-2000)}`);

    // 恢复轮把同一条派活重新接上：成员应答落房间。
    await waitFor(async () => {
      current = await snapshot(room);
      return current.messages.some((message) => message.text.startsWith(ANSWER));
    }, { what: '恢复轮应答复落房间', timeoutMs: 60_000 });

    // 全程没有假失败通报：恢复轮不与插件树装配竞态。
    assert(
      !current.messages.some((message) => message.text.includes('【本轮失败】')),
      `重启恢复不应产生假失败通报：${JSON.stringify(current.messages.map((m) => m.text))}`,
    );

    // 恢复收口后静置稳定：没有重试环，也没有额外成员被叫起来。
    await new Promise((resolve) => setTimeout(resolve, 1_500));
    const settled = await snapshot(room);
    assertEq(settled.messages.length, current.messages.length, '恢复收口后房间应静置稳定');
    const dispatchSeq = current.messages.find((message) => message.text === DISPATCH).seq;
    const watermark = await stateOf(room, ASSISTANT);
    assert(
      watermark.last_seq >= dispatchSeq,
      `恢复轮收口后水位应覆盖派活（last_seq=${watermark.last_seq}，派活 seq=${dispatchSeq}）`,
    );
  } catch (error) {
    const diagnostics = { room: null, watermark: null, llmRequests: -1 };
    if (room) {
      diagnostics.room = await snapshot(room).then(
        (snap) => snap.messages.map((message) => ({
          from: message.principal.principal_adr,
          seq: message.seq,
          text: message.text.slice(0, 60),
        })),
      ).catch((error) => `snapshot 读取失败：${error.message}`);
      diagnostics.watermark = await stateOf(room, ASSISTANT)
        .catch((error) => `state 读取失败：${error.message}`);
      diagnostics.llmRequests = await llm.requests().then((requests) => requests.length)
        .catch(() => -1);
    }
    throw new Error(
      `${error.message}\n--- 诊断 ---\n${JSON.stringify(diagnostics, null, 2)}\n--- CLI stderr ---\n${stderr.join('\n').slice(-8000)}`,
    );
  } finally {
    child.kill();
    llm.stop();
    cleanupHomedir(hd);
  }
});