import './_selfrun.mjs';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import {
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
      session: 'unused-t118',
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
    const physical = (op, payload) => cli.invoke(op, payload, { workdir: hd.workdir });

    try {
      await cli.waitGatewayReady();
      const root = dataOf(await cli.invoke('vdfs/root', {}), 'vdfs/root').path;
      const rootAddr = root.replace(/\/+$/, '');

      const readInside = dataOf(await physical('vdfs/read', { path: inside }), '读取工作区内文件');
      assertEq(readInside.text, 'inside\n', '工作区内绝对地址仍可读');
      await physical('vdfs/write', { path: 'relative.txt', text: 'relative\n' });
      assertEq(readFileSync(join(hd.workdir, 'relative.txt'), 'utf8'), 'relative\n');

      for (const [op, payload] of [
        ['vdfs/read', { path: outside }],
        ['vdfs/list', { path: outside }],
        ['vdfs/stat', { path: outside }],
        ['vdfs/write', { path: outside, text: 'changed\n' }],
        ['vdfs/delete', { path: outside, recursive: false }],
        ['vdfs/mkdir', { path: join(hd.homedir, 'outside-dir') }],
      ]) {
        deniedOutside(await physical(op, payload), `${op} 工作区外绝对地址`);
      }
      assertEq(readFileSync(outside, 'utf8'), 'outside\n', '被拒写入不得改动工作区外文件');
      assert(!existsSync(join(hd.homedir, 'outside-dir')), '被拒 mkdir 不得创建工作区外目录');

      const config = dataOf(
        await cli.invoke('vdfs/read', { path: `${rootAddr}/local/PLUGIN.yml` }),
        '管理端读取本地工具配置',
      );
      const local = JSON.parse(config.text);
      assertEq(local.autonomy, 'supervised', '缺省自主级别必须是监督模式');
      assertEq(local.workspace_only, true, '缺省必须限制工作区');
      assertEq(local.require_approval_for_medium_risk, true, '缺省中风险操作必须审批');
      assertEq(local.block_high_risk_commands, false, '缺省高风险操作保留一次性审批机会');

      const modelRead = await cli.invokeModel('vdfs/read', { path: `${rootAddr}/local/PLUGIN.yml` });
      const modelBody = modelRead.body;
      const modelMessage = JSON.stringify(modelBody);
      assertEq(modelRead.status, 400, `外部 Model 配置读取应被入口拒绝：${modelMessage}`);
      assert(modelMessage.includes('会话地址域'), `Model 配置拒绝须点名会话域边界：${modelMessage}`);

      for (const [path, payload] of [
        ['session/stats', {}],
        ['hook/list', {}],
        ['local/cmd', { command: 'echo nope' }],
        ['vdfs/delete', { path: `${rootAddr}/session/unused-t118` }],
        ['vdfs/write', { path: `${rootAddr}/local/not-inbox.txt`, text: 'nope' }],
        ['vdfs/write', { path: `${rootAddr}/session/unused-t118/inbox`, b64: 'bm9wZQ==' }],
        ['vdfs/read', { path: `${rootAddr}/session/../local/PLUGIN.yml` }],
      ]) {
        const denied = await cli.invokeModel(path, payload);
        assertEq(denied.status, 400, `${path} 对外部 Model 应被拒绝`);
      }
      assertEq((await cli.invokeModel('vdfs/root', {})).status, 200, '公开 Model 仍可获取地址根');
      const spoofed = await cli.invokeModel(
        'vdfs/read',
        { path: `${rootAddr}/session/unused-t118` },
        { source_principal: 'agent:spoofed', workdir: hd.homedir, session_id: 'other' },
      );
      assertEq(spoofed.status, 400, '伪造 session_id 不得越过地址一致性校验');
    } finally {
      cli.stop();
      cleanupHomedir(hd);
    }
  },
);
