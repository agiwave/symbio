import './_selfrun.mjs';
// T120 VFS 方案地址：大小写与多余分隔符共用 kernel 词法归一化，虚拟根和物理路径不串线。
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  agentAdr, makeHomedir,
  cleanupHomedir,
  nextPort,
  startLongLivedCli,
  waitFor,
  assert,
  assertEq,
  defineCase,
} from '../helpers.mjs';

const AID = 'e2e-t120';
const PHYSICAL_REL = 'notes/t120.txt';
const PHYSICAL_TEXT = 'T120 物理文件\n';

export default defineCase(
  'T120 VFS 方案地址：大小写归一化、方案根分隔符与虚拟 / 物理分流一致',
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
    mkdirSync(join(hd.workdir, 'notes'), { recursive: true });
    writeFileSync(join(hd.workdir, PHYSICAL_REL), PHYSICAL_TEXT, 'utf8');
    mkdirSync(join(hd.workdir, 'vdfs'), { recursive: true });
    writeFileSync(join(hd.workdir, 'vdfs', 'physical.txt'), PHYSICAL_TEXT, 'utf8');

    const cli = startLongLivedCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      agentAdr: agentAdr(AID),
      gatewayPort,
    });
    try {
      await cli.waitGatewayReady(20_000, 'T120');

      // 启动后的首次插件树重建可能造成一个很短的路由切换窗口；用两次连续成功
      // 确认根路由稳定，避免把就绪探针与正式读取错开到窗口两侧。
      let rootResp = null;
      let stableRootReads = 0;
      await waitFor(async () => {
        rootResp = await cli.actionInvoke('', 'vdfs.read', { parts: ['node'] });
        stableRootReads = rootResp.status === 200 ? stableRootReads + 1 : 0;
        return stableRootReads >= 2;
      }, { what: 'vdfs/root 连续两次稳定可读', timeoutMs: 20_000 });
      assertEq(rootResp.status, 200, `vdfs/root 应成功（${JSON.stringify(rootResp.body)}）`);
      const root = rootResp.body?.data?.path;
      assertEq(root, 'vap://', '方案根应保留 `://`，不折成路径分隔符');

      // 方案名大小写与根后的多余斜杠必须归一化到同一虚拟根。
      const upperRoot = await cli.actionInvoke('VAP:///', 'vdfs.read', { parts: ['node'] });
      assertEq(upperRoot.status, 200, `大写方案根应可访问（${JSON.stringify(upperRoot.body)}）`);
      assertEq(upperRoot.body?.data?.path, root, '大写方案根回包应使用归一化根名');

      const upperAgent = await cli.actionInvoke(`VAP:///agent/${AID}`, 'vdfs.read', { parts: ['node'] });
      assertEq(upperAgent.status, 200, `大写方案地址应命中同一智能体（${JSON.stringify(upperAgent.body)}）`);
      assertEq(upperAgent.body?.data?.node?.name, AID, '虚拟地址归一化后应命中正确智能体');


      // 反斜杠是路径分隔符；物理文件仍落工作目录，不被方案根截获。
      const physical = await cli.actionInvoke('notes\\t120.txt', 'vdfs.read', { parts: ['body'] }, { workdir: hd.workdir });
      assertEq(physical.status, 200, `物理文件应可读（${JSON.stringify(physical.body)}）`);
      assertEq(physical.body?.data?.body?.content?.text, PHYSICAL_TEXT, '物理文件内容应逐字返回');

      // 非法方案名不获得方案锚点，必须走物理路径而不是虚拟根。
      const invalidScheme = await cli.actionInvoke('1://agent', 'vdfs.read', { parts: ['node'] });
      assert(invalidScheme.status !== 200, '非法方案名不得被当作虚拟根');
    } finally {
      cli.stop();
      cleanupHomedir(hd);
      await waitFor(() => !process.getActiveResourcesInfo().includes('ProcessWrap'), {
        what: 'T120 CLI 子进程退出',
      });
    }
  },
);
