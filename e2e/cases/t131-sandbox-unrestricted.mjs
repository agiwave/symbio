import './_selfrun.mjs';
// T131 沙箱「不限制」（全放开）档：默认档拒工作区外访问，选全放开后本地命令与路径限制同步放开。
//
// ## 本用例钉的是什么
//
// 「智能体选沙箱选项」的两条真实边界：
// 1. 未选择（默认档）：`local`/`sh` 访问工作区外路径被拒，文件不被改写；
// 2. 显式选 `vap://sandbox/none`（内置「不限制」）：`unrestricted` 生效，本地命令白名单、
//    路径守卫与执行期文件系统限制全部放开，同一命令真的读到并改写工作区外文件；
// 3. 判据只取进程外证据（磁盘文件）与模型收到的工具结果，不看后端自述。
//
// 沙箱档位语义归 sandbox 插件；本地工具只读 `SandboxFace::unrestricted()` 这个通用布尔。
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  agentAdr,
  modelAdr,
  MockLlm,
  makeHomedir,
  dialogFaceOff,
  cleanupHomedir,
  runCli,
  nextPort,
  startLongLivedCli,
  createAgent,
  assert,
  assertEq,
  defineCase,
  providerConfig,
  PROVIDER_ID,
} from '../helpers.mjs';

const AID = 'e2e-t131';
/** 工具名按操作系统取（与 local 插件 `get_os_info` 一致）。 */
const SHELL_TOOL = process.platform === 'win32' ? 'cmd' : 'sh';

export default defineCase(
  'T131 沙箱全放开档：默认档拒工作区外访问，选「不限制」后本地限制同步放开',
  async () => {
    // 场景里的命令要带真实外部路径，故先建环境、后下发 plan。
    const llm = await new MockLlm([]).start();
    const GATEWAY_PORT = nextPort();
    const hd = makeHomedir({
      providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
      pluginConfigs: {
        gateway: {
          inbound_enabled: true,
          inbound_protocol: 'http',
          inbound_bind: '127.0.0.1',
          inbound_port: GATEWAY_PORT,
          inbound_token: '',
          inbound_readonly: false,
        },
        ...dialogFaceOff(),
      },
    });
    // 工作区外的目标文件：位于 homedir 根，不在 workdir 内。
    const outside = join(hd.homedir, 't131-outside.txt');
    writeFileSync(outside, 'seed\n');
    const outsideArg = outside.replace(/\\/g, '/');
    const defaultCommand = `cat "${outsideArg}"`;
    const noneCommand = `cat "${outsideArg}" && echo allowed > "${outsideArg}"`;

    await llm.setPlan([
      {
        id: 'default-sandbox',
        match: '读外部文件',
        once: true,
        toolCalls: [
          {
            id: 'call_default',
            name: SHELL_TOOL,
            arguments: { command: defaultCommand },
          },
        ],
      },
      {
        id: 'none-sandbox',
        match: '全放开读写外部文件',
        once: true,
        toolCalls: [
          {
            id: 'call_none',
            name: SHELL_TOOL,
            arguments: { command: noneCommand },
          },
        ],
      },
      { id: 'done', content: '本轮完成。' },
    ]);

    try {
      // ── ① 默认档：工作区外访问被拒，文件不被改写 ──────────────────────
      const first = await runCli({
        homedir: hd.homedir,
        workdir: hd.workdir,
        message: '读外部文件',
        modelAdr: modelAdr(PROVIDER_ID),
        agentAdr: agentAdr(AID),
      });
      assertEq(first.code, 0, `默认档 CLI 退出码（stderr: ${first.stderr.slice(0, 600)}）`);
      assertEq(readFileSync(outside, 'utf8'), 'seed\n', '默认档下工作区外文件不得被改写');
      const requests = await llm.requests();
      assert(requests.length >= 2, '应有工具结果回灌的第二次请求');
      const firstToolRound = JSON.stringify(requests[1] ?? {});
      assert(
        firstToolRound.includes('不在允许的工作区内') ||
          firstToolRound.includes('路径不允许') ||
          firstToolRound.includes('超出工作区'),
        `默认档工具结果应给出工作区拒绝理由：${firstToolRound.slice(0, 400)}`,
      );

      // ── ② 把智能体切到内置「不限制」档（全放开）──────────────────────
      const cli = startLongLivedCli({
        homedir: hd.homedir,
        workdir: hd.workdir,
        agentAdr: agentAdr(AID),
        gatewayPort: GATEWAY_PORT,
        headers: { 'sec-fetch-site': 'same-origin' },
      });
      try {
        await cli.waitGatewayReady();
        await createAgent(cli, AID, { sandbox_adr: 'vap://sandbox/none' });
      } finally {
        cli.stop();
      }

      // ── ③ 全放开档：同一类命令真的读到并改写工作区外文件 ──────────────
      const second = await runCli({
        homedir: hd.homedir,
        workdir: hd.workdir,
        message: '全放开读写外部文件',
        modelAdr: modelAdr(PROVIDER_ID),
        agentAdr: agentAdr(AID),
      });
      assertEq(second.code, 0, `全放开档 CLI 退出码（stderr: ${second.stderr.slice(0, 600)}）`);
      assert(existsSync(outside), '全放开档下工作区外文件应存在');
      assertEq(readFileSync(outside, 'utf8').trim(), 'allowed', '写入内容应为全放开档命令的内容');
      const afterRequests = await llm.requests();
      const secondToolRound = JSON.stringify(afterRequests[afterRequests.length - 1] ?? {});
      assert(
        secondToolRound.includes('seed'),
        `全放开档工具结果应读到工作区外文件内容：${secondToolRound.slice(0, 400)}`,
      );
    } finally {
      llm.stop();
      cleanupHomedir(hd);
    }
  },
);
