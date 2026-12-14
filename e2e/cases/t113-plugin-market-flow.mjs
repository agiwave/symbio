import './_selfrun.mjs';
// T113 插件市场完整闭环：候选由后端现场计算，安装 → 停用 → 启用 → 卸载都经同一棵 VDFS。
//
// 这是「模拟市场」而不是远程下载：候选来自本构建已链接的可选插件工厂。
// 它钉的是已实现的市场契约，不把外部插件包/更新偷渡进本批。
import {
  agentAdr, makeHomedir,
  cleanupHomedir,
  nextPort,
  startLongLivedCli,
  assert,
  assertEq,
  defineCase,
} from '../helpers.mjs';

const PLUGIN = 'slo';

export default defineCase(
  'T113 插件市场：模拟候选发现、安装、停用、启用与卸载全链路',
  async () => {
    const port = nextPort();
    const hd = makeHomedir({
      pluginConfigs: {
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
    const cli = startLongLivedCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      agentAdr: agentAdr('unused-t113'),
      gatewayPort: port,
      headers: { 'sec-fetch-site': 'same-origin' },
    });
    const dataOf = (resp, what) => {
      assertEq(resp.status, 200, `${what} 应受理（${JSON.stringify(resp.body)?.slice(0, 300)}）`);
      assert(resp.body?.data != null, `${what} 应返回 Data 载荷`);
      return resp.body.data;
    };
    // 子项面住在 `children` 槽里：读只有一个动作，清单不再平铺在回包顶层。
    const names = (resp) => (resp.children?.items ?? []).map((item) => item.path?.split('/').pop());
    const stateOf = (resp) => {
      const text = typeof resp.body?.content?.text === 'string' ? resp.body.content.text : JSON.stringify(resp);
      try { return JSON.parse(text); } catch { return {}; }
    };

    try {
      await cli.waitGatewayReady();
      const root = dataOf(await cli.actionInvoke('', 'vdfs.read', { parts: ['node'] }), 'vdfs/root').path;
      const market = `${root}/plugin_manager`;
      const entry = `${market}/${PLUGIN}`;

      const node = dataOf(await cli.actionInvoke(market, 'vdfs.read', { parts: ['node'] }), 'market stat').node;
      assertEq(node.new_type?.ext, 'market', '根节点应声明市场渲染器');
      const schema = node.new_type?.schema ?? {};
      assert(Array.isArray(schema.candidates), '候选随 schema 下发，不是第二份清单');
      assertEq(schema.provider_field, 'provider', '安装载荷键名由后端定义');
      assert(
        schema.candidates.some((c) => c.name === PLUGIN && c.source === 'builtin'),
        `模拟市场候选应含 ${PLUGIN}（实际: ${JSON.stringify(schema.candidates)}）`,
      );

      const before = names(dataOf(await cli.actionInvoke(market, 'vdfs.read', { parts: ['children'] }), 'list before'));
      assert(!before.includes(PLUGIN), `安装前不应已有 ${PLUGIN}（实际: ${before}）`);

      const installed = dataOf(
        await cli.actionInvoke(
          market,
          'vdfs.write',
          { content: { create: true, text: JSON.stringify({ provider: PLUGIN }) } }),
        'market install',
      );
      assert(installed.name === PLUGIN || installed.provider === PLUGIN, '安装回执应指名插件');
      const afterInstall = names(dataOf(await cli.actionInvoke(market, 'vdfs.read', { parts: ['children'] }), 'list after install'));
      assert(afterInstall.includes(PLUGIN), `安装后列表应出现 ${PLUGIN}（实际: ${afterInstall}）`);

      const enabled = stateOf(dataOf(await cli.actionInvoke(entry, 'vdfs.read', { parts: ['body'] }), 'read enabled'));
      assertEq(enabled.plugin_enabled, true, '安装后插件应处于启用态');

      const disabled = dataOf(
        await cli.actionInvoke(entry, 'plugin.disable', { name: PLUGIN }),
        'disable',
      );
      assert(disabled !== null, '停用应受理');
      const afterDisable = dataOf(await cli.actionInvoke(market, 'vdfs.read', { parts: ['children'] }), 'list after disable');
      const disabledItem = (afterDisable.children?.items ?? []).find((i) => i.path?.endsWith(`/${PLUGIN}`));
      assert(disabledItem, '停用后条目仍可见');
      assert(disabledItem.meta_tags?.includes('已停用'), '列表应如实显示已停用');
      assertEq(
        stateOf(dataOf(await cli.actionInvoke(entry, 'vdfs.read', { parts: ['body'] }), 'read disabled')).plugin_enabled,
        false,
        '停用后读回装配态应为 false',
      );

      const reenabled = dataOf(
        await cli.actionInvoke(entry, 'plugin.enable', { name: PLUGIN }),
        'enable',
      );
      assert(reenabled !== null, '启用应受理');
      const afterEnable = dataOf(await cli.actionInvoke(market, 'vdfs.read', { parts: ['children'] }), 'list after enable');
      const enabledItem = (afterEnable.children?.items ?? []).find((i) => i.path?.endsWith(`/${PLUGIN}`));
      assert(!enabledItem?.meta_tags?.includes('已停用'), '启用后列表不应仍标已停用');
      assertEq(
        stateOf(dataOf(await cli.actionInvoke(entry, 'vdfs.read', { parts: ['body'] }), 'read enabled again')).plugin_enabled,
        true,
        '启用后读回装配态应为 true',
      );

      dataOf(await cli.actionInvoke(entry, 'vdfs.delete', { recursive: false }), 'uninstall');
      const afterUninstall = names(dataOf(await cli.actionInvoke(market, 'vdfs.read', { parts: ['children'] }), 'list after uninstall'));
      assert(!afterUninstall.includes(PLUGIN), `卸载后列表不应再有 ${PLUGIN}（实际: ${afterUninstall}）`);

      const again = dataOf(await cli.actionInvoke(market, 'vdfs.read', { parts: ['node'] }), 'market stat after uninstall').node;
      assert(
        (again.new_type?.schema?.candidates ?? []).some((c) => c.name === PLUGIN),
        '卸载后插件应重新出现在市场候选',
      );
    } finally {
      cli.stop();
      cleanupHomedir(hd);
    }
  },
);
