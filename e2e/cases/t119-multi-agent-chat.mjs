import './_selfrun.mjs';
import {
  MockLlm,
  makeHomedir,
  cleanupHomedir,
  startLongLivedCli,
  waitFor,
  assert,
  assertEq,
  defineCase,
  nextPort,
  providerConfig,
  PROVIDER_ID,
} from '../helpers.mjs';

export default defineCase('T119 多智能体群聊：资料、动态成员、默认智能体回复与房间级清理', async () => {
  const llm = await new MockLlm([
    { id: 'chat-reply', match: '大家好', content: '你好，我是协同助手。' },
  ]).start();
  const gatewayPort = nextPort();
  const hd = makeHomedir({
    providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
    pluginConfigs: {
      gateway: {
        inbound_enabled: true,
        inbound_protocol: 'http',
        inbound_bind: '127.0.0.1',
        inbound_port: gatewayPort,
        inbound_token: '',
        inbound_readonly: false,
      },
    },
  });
  const cli = startLongLivedCli({
    homedir: hd.homedir,
    workdir: hd.workdir,
    session: 'e2e-t119',
    provider: PROVIDER_ID,
    gatewayPort,
  });
  const dataOf = (response, what) => {
    assertEq(response.status, 200, `${what}：${JSON.stringify(response.body).slice(0, 400)}`);
    return response.body?.data;
  };
  const readJson = async (path, what) => JSON.parse(dataOf(await cli.invoke('vdfs/read', { path }), what).text);
  const action = async (path, name, payload = {}) => dataOf(
    await cli.invoke('vdfs/action', { path, action: name, payload }),
    `${name} ${path}`,
  ).data;

  try {
    await cli.waitGatewayReady();
    const root = dataOf(await cli.invoke('vdfs/root', {}), '读取 VDFS 根').path.replace(/\/+$/, '');
    const agents = await readJson(`${root}/agent/agents.json`, '读取默认智能体');
    assertEq(agents.length, 1, '首次启动只创建默认智能体');
    assertEq(agents[0].id, 'assistant');
    assertEq(agents[0].auto_reply, true);

    const index = await readJson(`${root}/chat/room.json`, '读取动态参与方');
    const me = index.participants.find((item) => item.principal.id === 'me');
    const assistant = index.participants.find((item) => item.principal.id === 'agent:assistant');
    assert(me && assistant, `参与方应包含 me 与 assistant：${JSON.stringify(index.participants)}`);
    assertEq([me.membership.auto_join, me.membership.required, me.membership.removable], [true, true, false]);
    assert(!('kind' in assistant.principal), 'chat principal 不得包含成员类型');

    const profilePath = `${root}/profile/me/profile.json`;
    dataOf(await cli.invoke('vdfs/write', {
      path: profilePath,
      text: JSON.stringify({ name: '测试用户', bio: '群聊资料' }),
    }), '更新个人资料');
    assertEq((await readJson(profilePath, '回读个人资料')).name, '测试用户');
    const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAusB9Wl2nH8AAAAASUVORK5CYII=';
    const upload = await action(`${root}/profile/me/avatar`, 'upload', { b64: png, mime: 'image/png' });
    assertEq(upload, undefined, '头像上传应成功且无返回数据');
    const avatar = dataOf(await cli.invoke('vdfs/read', { path: `${root}/profile/me/avatar` }), '读取头像');
    assertEq(avatar.mime, 'image/png');
    assert(avatar.b64.length > 0, '头像应返回 base64');

    const created = await action(`${root}/chat`, 'create', { title: '协同验证', members: ['agent:assistant'] });
    const roomId = created.id;
    assert(roomId, '创建动作应给出房间 id');
    const roomPath = `${root}/chat/${roomId}`;
    const initial = await readJson(`${roomPath}/room.json`, '读取新房间');
    assertEq(initial.members.map((item) => item.principal.id).sort(), ['agent:assistant', 'me']);

    await action(roomPath, 'send', { text: '大家好，请回复一句。' });
    let snapshot;
    try {
      await waitFor(async () => {
        snapshot = await readJson(`${roomPath}/room.json`, '等待智能体回复');
        return snapshot.messages.some((message) => message.principal.id === 'agent:assistant');
      }, { what: '默认智能体读取群聊并回复', timeoutMs: 40_000 });
    } catch (error) {
      throw new Error(`${error.message}\n--- CLI stderr ---\n${cli.out.stderr.slice(-6000)}`);
    }
    const reply = snapshot.messages.find((message) => message.principal.id === 'agent:assistant');
    assertEq(reply.text, '你好，我是协同助手。');
    assert(snapshot.messages[0].seq < reply.seq, '消息序号应单调递增');
    const progress = snapshot.members.find((item) => item.principal.id === 'agent:assistant').progress;
    assert(progress?.detail_ref?.includes('/session/chat-'), '成员进展应指向命名会话');
    const sessionPath = progress.detail_ref;
    const statePath = `${roomPath}/participant_data/${Buffer.from('agent:assistant').toString('hex')}/agent-state.json`;
    let watermark;
    await waitFor(async () => {
      watermark = (await readJson(statePath, '等待回复水位')).last_seq;
      return watermark >= snapshot.messages[0].seq;
    }, { what: '智能体回复后持久化水位', timeoutMs: 10_000 });
    assert(watermark >= snapshot.messages[0].seq, '回复水位必须覆盖触发本轮的用户消息');

    const requests = await llm.requests();
    assert(requests.some((request) => JSON.stringify(request.body).includes('协同验证')), '智能体提示词应包含房间历史');

    const removed = await cli.invoke('vdfs/action', {
      path: roomPath,
      action: 'leave',
      payload: { principal_id: 'me' },
    });
    assert(removed.body?.error?.includes('不可移除'), '当前用户不可移除');
    await cli.invoke('vdfs/delete', { path: roomPath, recursive: true });
    assert((await cli.invoke('vdfs/stat', { path: roomPath })).status !== 200, '房间删除后不可读');
    await waitFor(async () => (await cli.invoke('vdfs/stat', { path: sessionPath })).status !== 200, {
      what: '房间删除后清理命名会话', timeoutMs: 10_000,
    });
    assert((await cli.invoke('vdfs/stat', { path: statePath })).status !== 200, '扩展水位随房间删除');
  } finally {
    cli.stop();
    llm.stop();
    cleanupHomedir(hd);
  }
});
