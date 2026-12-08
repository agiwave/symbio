import './_selfrun.mjs';
// T17 插件装配全链路：空 homedir → 装配（身份落位）→ 工具调用 → 对话收尾 → 停用生效。
//
// 与 T2/T3 的分工：那两个用例验的是「工具回路怎么走」，本用例验的是**插件从哪来**——
// 插件目录与 `PLUGIN.yml` 都不是夹具预置的，而是这一次跑起来才由容器装配出来的。
//
// 读法（用户如何看到就如何读）：工具回路经**会话实时面**起一轮（`cli.send` +
// `helpers.sendAndSettle`），转写经**生产读出口**（`vdfs.read`，与前端加载历史同一
// 出口）；插件 manifest / 工作目录文件是用户可见资产，照读。
import { join } from 'node:path';
import { readFileSync, writeFileSync, existsSync } from 'node:fs';
import {
  modelAdr, agentAdr, MockLlm,
  makeHomedir,
  cleanupHomedir,
  startRealtimeAgent,
  startLongLivedCli,
  readAgentMessages,
  sendAndSettle,
  waitFor,
  assert,
  assertEq,
  defineCase,
  nextPort,
  providerConfig,
  PROVIDER_ID,
  assertTranscriptInvariants,
  msgTypeOf,
} from '../helpers.mjs';

/** 构造者声明的必需插件（`home::SYSTEM_PLUGINS`）中的一组代表 */
const REQUIRED_PLUGINS = ['agent', 'local', 'mcp', 'model', 'skill', 'vdfs', 'memory'];

/** 第一轮（装配前）的会话 id；第二轮（停用 local 后）换一个，两轮各自从零开始 */
const SID_ON = 'e2e-t17';
const SID_OFF = 'e2e-t17-b';

/** 从 `PLUGIN.yml` 正文里取一个顶层标量（剥掉可选的 YAML 引号） */
function yamlValue(text, key) {
  const m = text.match(new RegExp(`^${key}:\\s*"?([^"\\n]*?)"?\\s*$`, 'm'));
  return m ? m[1] : null;
}

export default defineCase(
  'T17 插件装配全链路：空目录 → 装配（身份落位）→ 工具调用 → 收尾 → 停用生效',
  async () => {
    // 场景不标 `once`：第二轮（停用后）要复用同一份编排
    const llm = await new MockLlm([
      {
        id: 'call-write',
        match: '帮我写文件',
        toolCalls: [
          { id: 'call_w1', name: 'vdfs_write', arguments: { path: 'notes.md', text: '# T17\n由 mock 写入' } },
        ],
      },
      { id: 'after-write', afterTool: true, content: '文件已写入。' },
    ]).start();
    // 只给 model provider —— **不预置任何插件**：插件树由这一次运行装配出来。
    // gateway 入站开着：实时面订阅与转写读出口都要走它（与前端同构的那条边界）。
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
      },
    });
    const base = { homedir: hd.homedir, workdir: hd.workdir, modelAdr: modelAdr(PROVIDER_ID), gatewayPort: GATEWAY_PORT };
    try {
      // ── 第一轮：长活 CLI + 实时面（订阅先于发消息，不漏首帧）──────────────
      const { cli, sub } = await startRealtimeAgent({ ...base, agentAdr: agentAdr(SID_ON) });
      let cli2 = null;
      try {
        // ① 装配期的对话轮：工具调用真的执行、转写收到结果
        await sendAndSettle(cli, sub, '帮我写文件');

        // ① 装配：每个必需插件的目录与 manifest 都是这次补出来的（此前磁盘上什么都不存在）
        for (const p of REQUIRED_PLUGINS) {
          const yml = join(hd.homedir, p, 'PLUGIN.yml');
          assert(existsSync(yml), `插件 ${p} 应被装配出来（缺 ${yml}）`);
          const text = readFileSync(yml, 'utf8');
          assertEq(yamlValue(text, 'plugin_provider'), p, `${p} 的 plugin_provider`);
          assertEq(yamlValue(text, 'plugin_name'), p, `${p} 的 plugin_name`);
        }

        // ②：出厂身份在**装配期**投影进 manifest
        //    这是「停用插件也有身份」的唯一来路——它只在插件被构造的那一刻落盘一次。
        const localYml = readFileSync(join(hd.homedir, 'local', 'PLUGIN.yml'), 'utf8');
        assertEq(yamlValue(localYml, 'plugin_title'), '本地工具', 'local 的出厂标题应投影进 manifest');
        assertEq(yamlValue(localYml, 'plugin_version'), '0.1.0', 'local 的出厂版本应投影进 manifest');
        assert(yamlValue(localYml, 'plugin_description'), 'local 的出厂描述应投影进 manifest');

        // ③ 工具调用回路：文件真实落盘 + 转写不变量
        const written = readFileSync(join(hd.workdir, 'notes.md'), 'utf8');
        assert(written.includes('# T17'), `文件内容应写入工作目录（实际: ${JSON.stringify(written)}）`);

        const msgs = await readAgentMessages(cli, SID_ON);
        assertTranscriptInvariants(msgs, 'T17');
        const tc = msgs.find((m) => msgTypeOf(m) === 'tool_call');
        assert(tc, '应有 tool_call 节点');
        assertEq(tc.status, 'completed', 'tool_call 终态应为 completed');

        // ④ 停用：装配位写盘后，该插件**不再被构造** ⇒ 它提供的工具从清单里消失。
        //    工具名不硬编码（各 OS 的 shell 工具名不同），按「首轮有、次轮没有」的差集判。
        //
        //    取的是**带工具的那一次请求**，不是 `requests[0]`：对话面出厂开启，而它的
        //    判决请求（`classify/decide`）是**无工具**的内部请求——它排在 worker 之前。
        //    本用例的主题是装配（不能预置 `agent/PLUGIN.yml` 去关掉对话面，那会破坏
        //    「插件树全部由这次运行装配出来」的前提），因此按"有没有 tools"挑。
        const workerTools = (reqs) =>
          (reqs.find((r) => (r.body.tools ?? []).length > 0)?.body.tools ?? []).map(
            (t) => t.function?.name,
          );

        const reqs1 = await llm.requests();
        const tools1 = workerTools(reqs1);
        assert(tools1.includes('vdfs_write'), `首轮 tools 应含 vdfs_write（实际: ${tools1.join(',')}）`);

        const ymlPath = join(hd.homedir, 'local', 'PLUGIN.yml');
        writeFileSync(ymlPath, `${readFileSync(ymlPath, 'utf8')}plugin_enabled: false\n`);
        await llm.reset();

        // ⑤ 停用后重启进程（插件树在装配期定型，运行期改配置不生效 ⇒ 与 T20/T21 同一手法），
        //    换一个会话跑同一句话：工具清单里 local 提供的那些应消失。
        //    这一轮只断言 LLM 请求包（工具清单），不需要实时面——用普通长活 CLI 即可。
        sub.close();
        cli.stop();
        await waitFor(() => cli.out.code !== '', { what: 'CLI #1 退出' });

        cli2 = startLongLivedCli({ ...base, agentAdr: agentAdr(SID_OFF) });
        await cli2.waitGatewayReady(20_000, 'CLI #2（停用后）');
        cli2.send('帮我写文件');
        await waitFor(
          async () =>
            (await llm.requests()).some((r) => (r.body.tools ?? []).length > 0),
          { what: '停用后的 worker 请求（证明第二轮真的跑了）', timeoutMs: 40_000 },
        );
        assert(existsSync(join(hd.homedir, 'local')), '停用不删目录（那是卸载的语义）');

        const reqs2 = await llm.requests();
        const tools2 = workerTools(reqs2);
        const gone = tools1.filter((t) => !tools2.includes(t));
        assert(
          gone.length > 0,
          `停用 local 后它提供的工具应消失（首轮 ${tools1.length} 个 → 次轮 ${tools2.length} 个）`,
        );
      } finally {
        cli2?.stop();
        sub.close();
        cli.stop();
      }
    } finally {
      llm.stop();
      cleanupHomedir(hd);
      // 收尾必须等子进程真的退干净（Windows 上带活子进程退出会撞 libuv 断言，
      // 表现为「断言全过、退出码 0xC0000409」）。
      await waitFor(() => !process.getActiveResourcesInfo().includes('ProcessWrap'), {
        what: '长驻 CLI / mock-llm 子进程退出',
      });
    }
  },
);
