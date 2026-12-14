import './_selfrun.mjs';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  agentAdr,
  makeHomedir,
  cleanupHomedir,
  nextPort,
  startLongLivedCli,
  assert,
  assertEq,
  defineCase,
} from '../helpers.mjs';

export default defineCase(
  'T118 默认安全姿态：物理层限定工作区，管理端读到监督模式配置',
  async () => {
    const gatewayPort = nextPort();
    const hd = makeHomedir({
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
    const inside = join(hd.workdir, 'inside.txt');
    const outside = join(hd.homedir, 'outside.txt');
    writeFileSync(inside, 'inside\n');
    writeFileSync(outside, 'outside\n');
    const cli = startLongLivedCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      agentAdr: agentAdr('unused-t118'),
      gatewayPort,
      headers: { 'sec-fetch-site': 'same-origin' },
    });
    const dataOf = (resp, what) => {
      assertEq(resp.status, 200, `${what} 应受理（${JSON.stringify(resp.body)?.slice(0, 300)}）`);
      assert(resp.body?.data != null, `${what} 应返回 Data 载荷`);
      return resp.body.data;
    };
    const deniedOutside = (resp, what) => {
      const message = JSON.stringify(resp.body ?? '');
      assert(resp.body?.data == null || resp.body?.ok === false, `${what} 不得返回成功数据：${message}`);
      assert(message.includes('路径不允许') || message.includes('超出工作区'), `${what} 应给出工作区拒绝理由：${message}`);
    };
    const physical = (addr, action, body) => cli.actionInvoke(addr, action, body, { workdir: hd.workdir });

    try {
      await cli.waitGatewayReady();
      const root = dataOf(await cli.actionInvoke('', 'vdfs.read', { parts: ['node'] }), 'vdfs/root').path;
      const rootAddr = root;

      const readInside = dataOf(await physical(inside, 'vdfs.read', { parts: ['body'] }), '读取工作区内文件');
      assertEq(readInside.body?.content?.text, 'inside\n', '工作区内绝对地址仍可读');
      await physical('relative.txt', 'vdfs.write', { content: { text: 'relative\n' } });
      assertEq(readFileSync(join(hd.workdir, 'relative.txt'), 'utf8'), 'relative\n');

      for (const [addr, action, body] of [
        // 读只有一个动作：三面各试一次，覆盖面与合并前的三个动作等价。
        [outside, 'vdfs.read'],
        [outside, 'vdfs.read', { parts: ['children'] }],
        [outside, 'vdfs.read', { parts: ['node'] }],
        [outside, 'vdfs.write', { content: { text: 'changed\n' } }],
        [outside, 'vdfs.delete', { recursive: false }],
        [join(hd.homedir, 'outside-dir'), 'vdfs.write', { content: { attrs: { kind: 'dir' } } }],
      ]) {
        deniedOutside(await physical(addr, action, body), `${action} 工作区外绝对地址`);
      }
      assertEq(readFileSync(outside, 'utf8'), 'outside\n', '被拒写入不得改动工作区外文件');
      assert(!existsSync(join(hd.homedir, 'outside-dir')), '被拒 mkdir 不得创建工作区外目录');

      const config = dataOf(
        await cli.actionInvoke(`${rootAddr}/local/PLUGIN.yml`, 'vdfs.read'),
        '管理端读取本地工具配置',
      );
      const local = JSON.parse(config.body?.content?.text);
      assertEq(local.autonomy, 'supervised', '缺省自主级别必须是监督模式');
      assertEq(local.workspace_only, true, '缺省必须限制工作区');
      assertEq(local.require_approval_for_medium_risk, true, '缺省中风险操作必须审批');
      assertEq(local.block_high_risk_commands, false, '缺省高风险操作保留一次性审批机会');

      const modelRead = await cli.invokeModel(
        `${rootAddr}/local/PLUGIN.yml`,
        {},
        // 读面收紧后必须声明智能体地址：给一个智能体域，让这条断言真正落在「域外地址
        // 被拒」上，而不是「没声明」。
        { action: 'vdfs.read', agent_adr: agentAdr('unused-t118') },
      );
      const modelBody = modelRead.body;
      const modelMessage = JSON.stringify(modelBody);
      assertEq(modelRead.status, 400, `外部 Model 配置读取应被入口拒绝：${modelMessage}`);
      assert(modelMessage.includes('智能体地址域'), `Model 配置拒绝须点名智能体域边界：${modelMessage}`);

      for (const [path, payload, action] of [
        ['agent/stats', {}],
        ['local/cmd', { command: 'echo nope' }],
        [`${rootAddr}/agent/unused-t118`, {}, 'vdfs.delete'],
        [`${rootAddr}/local/not-inbox.txt`, { content: { text: 'nope' } }, 'vdfs.write'],
        [`${rootAddr}/agent/unused-t118/inbox`, { content: { b64: 'bm9wZQ==' } }, 'vdfs.write'],
        [`${rootAddr}/agent/../local/PLUGIN.yml`, {}, 'vdfs.read'],
      ]) {
        const denied = await cli.invokeModel(path, payload, action ? { action } : {});
        assertEq(denied.status, 400, `${path} 对外部 Model 应被拒绝`);
      }
      assertEq((await cli.invokeModel('', {}, { action: 'vdfs.read' })).status, 200, '公开 Model 仍可获取地址根');
      const spoofed = await cli.invokeModel(
        `${rootAddr}/agent/unused-t118`,
        {},
        { action: 'vdfs.read', source_principal: agentAdr('spoofed'), workdir: hd.homedir, agent_adr: agentAdr('other') },
      );
      assertEq(spoofed.status, 400, '伪造 agent_adr 不得越过地址一致性校验');
    } finally {
      cli.stop();
      cleanupHomedir(hd);
    }
  },
);
