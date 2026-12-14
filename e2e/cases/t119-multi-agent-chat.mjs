import './_selfrun.mjs';
import { spawn } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  MockLlm,
  makeHomedir,
  cleanupHomedir,
  cliExe,
  waitFor,
  assert,
  assertEq,
  defineCase,
  nextPort,
  providerConfig,
  PROVIDER_ID,
} from '../helpers.mjs';
import { trimAddr } from '../helpers.mjs';

export default defineCase('T119 多智能体群聊：资料、动态成员、默认智能体回复与房间级清理', async () => {
  const meAdr = 'vap://person/local';
  const assistantAdr = 'vap://agent/assistant';
  const llm = await new MockLlm([
    {
      id: 'chat-tool', matchSystem: '协同验证', toolCalls: [
        { id: 'chat-read', name: 'vdfs_read', arguments: { path: 'agent-note.md' } },
      ],
    },
    {
      id: 'chat-send', afterTool: true, once: true, toolCalls: [
        {
          id: 'chat-send-call',
          name: 'post_message',
          arguments: { text: '你好，我是协同助手。', quote: '00000000000000000001', mentions: [meAdr] },
        },
      ],
    },
    // 第二轮（用户说「再补充一句」）：再发一次消息，然后收尾。
    {
      // 群消息作为用户输入投递，第二轮的用户消息里带着「再补充一句」。
      id: 'chat-send-round2', match: '再补充一句', afterTool: true, times: 1, toolCalls: [
        { id: 'chat-send-call-2', name: 'post_message', arguments: { text: '第二轮回复' } },
      ],
    },
    // 群里已经通过 post_message 发过言了；这段正文不应再被发到房间（模型不能把
    // 最后一段文本当成第二次发言）。非空是为了避开上游空流的重试判据。
    { id: 'chat-done', afterTool: true, content: '（本轮结束）' },
  ]).start();
  const gatewayPort = nextPort();
  const hd = makeHomedir({
    providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
    pluginConfigs: {
      sandbox: {},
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
  writeFileSync(join(hd.workdir, 'agent-note.md'), '独立智能体读取', 'utf8');
  const child = spawn(cliExe(), [
    'serve', '--bind', '127.0.0.1', '--port', String(gatewayPort), '--homedir', hd.homedir,
  ], { cwd: hd.workdir, stdio: ['ignore', 'pipe', 'pipe'] });
  const out = { stdout: '', stderr: '' };
  child.stdout.on('data', (d) => { out.stdout += d.toString(); });
  child.stderr.on('data', (d) => { out.stderr += d.toString(); });
  const cli = {
    out,
    async invoke(path, payload, metadata = {}) {
      const response = await fetch(`http://127.0.0.1:${gatewayPort}/api/v1/invoke`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', 'sec-fetch-site': 'same-origin' },
        body: JSON.stringify({ metadata: { path, ...metadata }, payload }),
      });
      return { status: response.status, body: await response.json().catch(() => null) };
    },
    /** VDFS「地址 + 动作」信封：地址进 route 路径（空 = 裸 `vdfs`），动作进 metadata.action */
    async actionInvoke(addr, action, body = {}, metadata = {}) {
      return this.invoke(addr || '', body, { action, ...metadata });
    },
    stop() { child.kill(); },
  };
  const dataOf = (response, what) => {
    assertEq(response.status, 200, `${what}：${JSON.stringify(response.body).slice(0, 400)}`);
    return response.body?.data;
  };
  // 正文面住在 `body.content` 里：读只有一个动作，正文不再平铺在回包顶层。
  const readJson = async (path, what) => JSON.parse(dataOf(await cli.actionInvoke(path, 'vdfs.read', { parts: ['body'] }), what).body?.content?.text);
  const action = async (path, key, payload = {}) => dataOf(
    await cli.actionInvoke(path, key, payload),
    `${key} ${path}`,
  );

  try {
    await waitFor(async () => {
      const response = await cli.actionInvoke('', 'vdfs.read', { parts: ['node'] });
      return response.status === 200 && typeof response.body?.data?.path === 'string';
    }, { what: `无 agent serve 就绪；stderr: ${out.stderr.slice(-1200)}`, timeoutMs: 20_000 });
    const root = trimAddr(
      dataOf(await cli.actionInvoke('', 'vdfs.read', { parts: ['node'] }), '读取 VDFS 根').path,
    );
    const rootItems = dataOf(await cli.actionInvoke(root, 'vdfs.read', { parts: ['children'] }), '读取根挂载').children?.items ?? [];
    assert(rootItems.some((item) => trimAddr(item.path).endsWith('/sandbox')), `沙箱应挂载：${JSON.stringify(rootItems)}`);
    const assistantDefinition = await readJson(`${root}/agent/assistant`, '读取默认智能体');
    assertEq(assistantDefinition.id, 'assistant');
    assertEq(assistantDefinition.metadata.auto_reply, true);
    assertEq(assistantDefinition.metadata.title, '助手');

    const index = await readJson(`${root}/chat/room.json`, '读取动态参与方');
    const me = index.participants.find((item) => item.principal.principal_adr === meAdr);
    const assistant = index.participants.find((item) => item.principal.principal_adr === assistantAdr);
    assert(me && assistant, `参与方应包含 local person 与 assistant：${JSON.stringify(index.participants)}`);
    assertEq([me.membership.auto_join, me.membership.required, me.membership.removable], [true, true, false]);
    assert(!('kind' in assistant.principal), 'chat principal 不得包含成员类型');

    const profilePath = `${root}/profile/me/profile.json`;
    dataOf(await cli.actionInvoke(
      profilePath,
      'vdfs.write',
      { content: { text: JSON.stringify({ name: '测试用户', bio: '群聊资料' }) } }), '更新个人资料');
    assertEq((await readJson(profilePath, '回读个人资料')).name, '测试用户');
    const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAusB9Wl2nH8AAAAASUVORK5CYII=';
    // 头像是二进制资源：一次标准写（b64 + mime），没有专用上传动作。
    const upload = await action(`${root}/profile/me/avatar`, 'vdfs.write', {
      content: { b64: png, mime: 'image/png' },
    });
    assertEq(upload.created, false, '头像写入是在既有资源上覆盖');
    const avatar = dataOf(await cli.actionInvoke(`${root}/profile/me/avatar`, 'vdfs.read', { parts: ['body'] }), '读取头像').body?.content;
    assertEq(avatar.mime, 'image/png');
    assert(avatar.b64.length > 0, '头像应返回 base64');

    const created = await action(`${root}/chat`, 'vdfs.write', {
      content: { text: JSON.stringify({ title: '协同验证', members: [assistantAdr] }) },
    });
    const roomAdr = created.adr;
    assert(roomAdr, '创建动作应给出完整 adr');
    const roomPath = trimAddr(roomAdr);
    const initial = await readJson(roomPath, '读取新房间');
    assertEq(initial.members.map((item) => item.principal.principal_adr).sort(), [assistantAdr, meAdr]);

    await action(roomPath, 'message.post', { text: '大家好，请回复一句。' });
    let snapshot;
    try {
      await waitFor(async () => {
        snapshot = await readJson(roomPath, '等待智能体回复');
        return snapshot.messages.some((message) => message.principal.principal_adr === assistantAdr);
      }, { what: '默认智能体读取群聊并回复', timeoutMs: 30_000 });
    } catch (error) {
      throw new Error(`${error.message}\n--- CLI stderr ---\n${cli.out.stderr.slice(-6000)}`);
    }
    const reply = snapshot.messages.find((message) => message.principal.principal_adr === assistantAdr);
    const requests = await llm.requests();
    assertEq(reply.text, '你好，我是协同助手。');
    assertEq(reply.principal.principal_adr, assistantAdr, '发言者应是调用工具的那个智能体');
    assertEq(reply.quote, '00000000000000000001', '引用目标消息 id 应落库');
    assertEq(reply.mentions, [meAdr], '@ 名单应落库');
    assert(requests.length === 2, `成功 post_message 后本轮应收口，不再请求模型（实际 ${requests.length} 次）`);
    const toolSurface = JSON.stringify(requests[0].body);
    assert(toolSurface.includes('post_message'), '群聊轮的工具面应包含 post_message');
    assert(toolSurface.includes('quote') && toolSurface.includes('mentions'), '工具应声明引用目标与提及参数');
    assert(JSON.stringify(requests[1].body).includes('独立智能体读取'), '工具结果应进入模型事实');
    assert(snapshot.messages[0].seq < reply.seq, '消息序号应单调递增');
    const assistantMember = snapshot.members.find(
      (member) => member.principal.principal_adr === assistantAdr,
    );
    const detailRef = assistantMember?.work_ref;
    assert(detailRef?.endsWith('/work.stream'), '成员工作流应指向群聊扩展数据');
    assert(!detailRef.includes('/agent/'), '工作流不得依赖旧智能体地址');
    const streamItems = dataOf(await cli.actionInvoke(detailRef, 'vdfs.read', { parts: ['children'] }), '读取工作消息流').children?.items ?? [];
    assert(streamItems.some((item) => item.ext === 'message'), '工作流应暴露消息节点');
    const workMessages = streamItems.filter((entry) => entry.ext === 'message');
    assert(workMessages.some((message) => message.tool_call_id === 'chat-read' && message.principal?.principal_adr === assistantAdr), '工具请求应归智能体主体');
    assert(workMessages.some((message) => message.tool_call_id === 'chat-read' && message.principal?.principal_adr === 'vap://vdfs/read'), '工具响应应归工具主体');
    const sendFacts = workMessages.filter((message) => message.tool_call_id === 'chat-send-call');
    assert(sendFacts.length >= 2, `post_message 的调用与结果应进入工作流事实（实际 ${sendFacts.length} 条）`);
    // 读游标是成员状态资源：地址由快照给出，按地址读一份 JSON。
    const assistantState = snapshot.members.find(
      (member) => member.principal.principal_adr === assistantAdr,
    )?.state_ref;
    assert(assistantState, '成员快照应给出状态资源地址');
    let watermark;
    try {
      await waitFor(async () => {
        watermark = (await readJson(assistantState, '等待回复水位')).last_seq;
        return watermark >= snapshot.messages[0].seq;
      }, { what: '智能体回复后持久化水位', timeoutMs: 10_000 });
    } catch (error) {
      throw new Error(`${error.message}\n--- CLI stderr ---\n${cli.out.stderr.slice(-6000)}`);
    }
    assert(watermark >= snapshot.messages[0].seq, '回复水位必须覆盖触发本轮的用户消息');

    assert(requests.some((request) => JSON.stringify(request.body).includes('协同验证')), '智能体提示词应包含房间历史');

    const firstRoundMessages = workMessages.map((message) => ({ path: message.path, id: message.id }));
    await action(roomPath, 'message.post', { text: '再补充一句。' });
    await waitFor(async () => {
      snapshot = await readJson(roomPath, '等待智能体第二次回复');
      return snapshot.messages.filter((message) => message.principal.principal_adr === assistantAdr).length >= 2;
    }, { what: '同一房间可触发第二轮回复', timeoutMs: 30_000 });
    assert(
      !snapshot.messages.some((message) => message.principal.principal_adr === assistantAdr && message.text === '（本轮结束）'),
      '模型最后一段正文不得被当成发言',
    );
    const secondRound = (dataOf(
      await cli.actionInvoke(detailRef, 'vdfs.read', { parts: ['children'] }),
      '读取第二轮工作消息流',
    ).children?.items ?? []).filter((entry) => entry.ext === 'message');
    assert(
      firstRoundMessages.every(({ path, id }) =>
        secondRound.some((entry) => entry.path === path && entry.id === id)),
      '新一轮工作消息不得覆盖既有轮次',
    );
    assert(
      new Set(secondRound.map((entry) => entry.path)).size === secondRound.length,
      '工作消息文件按创建顺序编号且互不重复',
    );
    assert(secondRound.length > firstRoundMessages.length, '第二轮应追加新的工作消息文件');

    // 退出 = 删除成员资源地址（成员地址由快照给出，调用方不自己拼）。
    const meMember = snapshot.members.find(
      (member) => member.principal.principal_adr === meAdr,
    );
    assert(meMember?.adr, '成员快照应给出成员资源地址');
    const removed = await cli.actionInvoke(meMember.adr, 'vdfs.delete', { recursive: false });
    assert(removed.body?.error?.includes('不可移除'), '当前用户不可移除');
    await cli.actionInvoke(roomPath, 'vdfs.delete', { recursive: true });
    assert((await cli.actionInvoke(roomPath, 'vdfs.read', { parts: ['node'] })).status !== 200, '房间删除后不可读');
    assert((await cli.actionInvoke(detailRef, 'vdfs.read', { parts: ['node'] })).status !== 200, '工作消息流随房间删除');
  } finally {
    cli.stop();
    llm.stop();
    cleanupHomedir(hd);
  }
});
