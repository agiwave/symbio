import './_selfrun.mjs';
// T31 任务表（任务事实 → 就绪集 → 调度段）：
// 模型用 `vdfs_write` 写 `task/table` 资源声明一张**带依赖的任务图** ⇒ 收束时把声明落成任务事实 ⇒
// 读出口 `agent/stats` 的 `readyset` 列与请求视图的**调度段**都从同一份事实源算出来。
//
// ## 本用例钉的是什么
//
// | 要证的事 | 唯一能看见它的地方 |
// |---|---|
// | 模型给的名字后端认得回来 | 第一次请求体里的 `tools[]` 清单 + 工具真的执行了 |
// | 依赖关系真的穿到了读侧 | 就绪集 = 无依赖 / 依赖已满足的那两条（`[t1, t3]`，`t2` 被 `t1` 挡住） |
// | 调度段真的进了**下一次请求** | mock-llm `/_requests` 回读第二次对话的请求体 |
// | 读侧闸与各列共用同一次判定 | `principal: agent:ghost` ⇒ `{ready: []}` + `has_wal: true` |
// | 断言真的在跑 | `invariants` 为空（两轮都收束 ⇒ 没有可报的违规） |
//
// 单测各自只看得见一层：`symbio-plugin-task` 的 `task.test.rs` 用假事件验状态推进与返工，
// `stats.test.rs` 验列的复算，`view.test.rs` 验调度段的插入位置。
// 没有任何单测**同时**看得见「模型给的名字」「读侧就绪集」「进请求的段落」
// 「出口读的列」四者指向同一张任务图——那正是端到端的增量。
//
// ## 两轮各自干什么
//
// 1. **声明**（`请登记任务`）：模型一次吐三条——`t1` 进行中（无依赖）、
//    `t2` 未开始（依赖 `t1`）、`t3` 未开始（无依赖）。此刻就绪的只有 `t1`/`t3`。
// 2. **下一轮**（`继续推进任务`）：请求体里必须出现【任务调度】段且点名 `t1、t3`；
//    反向：声明之前那两发请求里一个字都没有（就绪集那时还是空的）。
//
// ## 为什么调度段要在**第二轮**才断言
//
// 调度段按 `request_round == 0` 取一次（`chat_loop::inputs`），而 `readyset` 要等
// 第一轮收束落完格才有数据。首轮请求发出去的那一刻，任务还只是模型嘴里
// 的一段 JSON——把断言放在那里等于断言「还没有发生的事没发生」。
import {
  modelAdr, agentAdr,
  MockLlm,
  makeHomedir,
  dialogFaceOff,
  cleanupHomedir,
  runCli,
  readAgentMessages,
  nextPort,
  startLongLivedCli,
  waitFor,
  assert,
  assertEq,
  defineCase,
  providerConfig,
  PROVIDER_ID,
  textOf,
  assertTranscriptInvariants,
} from '../helpers.mjs';

/** 本用例的智能体 id */
const AID = 'e2e-t31';

/** 声明这一轮的触发串（mock 场景 `match` 与用户正文共用同一个词） */
const DECLARE = '登记任务';

/** 任务图：`t2` 依赖 `t1`；`t1`/`t3` 无依赖 ⇒ 首轮就绪集 = `[t1, t3]`。 */
const TODOS = [
  { id: 't1', content: '分析架构', status: 'in_progress', priority: 'high' },
  { id: 't2', content: '落地实现', status: 'pending', priority: 'medium', depends_on: ['t1'] },
  { id: 't3', content: '写文档', status: 'pending', priority: 'low' },
];

export default defineCase(
  'T31 任务表：vdfs_write 声明入格 → readyset 列与请求调度段同源（[t1, t3]）',
  async () => {
    const llm = await new MockLlm([
      // 第一次请求：模型一次性声明整张任务图（`once` 保证只烧一次，
      // 否则每一轮非工具请求都会再来一次工具调用 ⇒ 无限工具循环）。
      {
        id: 'todo-declare',
        match: DECLARE,
        once: true,
        content: '我先把任务登记进清单。',
        toolCalls: [
          {
            id: 'call_1',
            name: 'vdfs_write',
            arguments: { path: 'vap://task/table', text: JSON.stringify({ todos: TODOS }) },
          },
        ],
      },
      // 工具结果回灌（结构化消息 ⇒ 最后一条 role = tool）。
      { id: 'after-todo', afterTool: true, content: '任务清单已登记。' },
    ]).start();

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
        // 任务表挂在轮末收束的 `derived_facts::record_derived` 上（与 t30 同款）。
        // `task_cap: 3`：本用例要看见**两个**候选（t1 与 t3）——平凡值 `1` 会把就绪集
        // 截成一笔（串行 FIFO），那条「依赖关系真的穿到读侧」的判据就看不见了。
        ...dialogFaceOff({ task: { readyset_cap: 3 } }),
      },
    });

    const base = { homedir: hd.homedir, workdir: hd.workdir, modelAdr: modelAdr(PROVIDER_ID) };

    try {
      // ── 第 1 轮：声明任务图（工具真的执行）────────────────────────────────
      const r1 = await runCli({ ...base, agentAdr: agentAdr(AID), message: `请${DECLARE}` });
      assertEq(r1.code, 0, `第 1 轮退出码（stderr: ${r1.stderr.slice(0, 600)}）`);
      assert(
        r1.stdout.includes('任务清单已登记'),
        `stdout 应为收尾正文（实际: ${JSON.stringify(r1.stdout)}）`,
      );

      // ── 第 2 轮：下一次对话的请求里要带上调度段 ───────────────────────────
      const r2 = await runCli({ ...base, agentAdr: agentAdr(AID), message: '继续推进任务' });
      assertEq(r2.code, 0, `第 2 轮退出码（stderr: ${r2.stderr.slice(0, 600)}）`);

      // ── 证据 ①：模型看到的名字后端认得回来 ────────────────────────────────
      const reqs = await llm.requests();
      assertEq(
        reqs.length,
        3,
        `三发请求（声明 + 结果回灌 + 下一轮）：实际 ${reqs.length}\n` +
          `各发最后一条 system（请求级三段）：${JSON.stringify(
            reqs.map((r) => {
              const ms = r.body.messages ?? [];
              const u = [...ms].reverse().find((m) => m.role === 'system');
              return typeof u?.content === 'string' ? u.content.slice(0, 40) : '(非字符串)';
            }),
          )}`,
      );
      const tools1 = (reqs[0].body.tools ?? []).map((t) => t.function?.name);
      assert(
        tools1.includes('vdfs_write'),
        `第一次请求的工具清单应含 \`vdfs_write\`（通用资源写入口）——实际: ${tools1.join(', ')}`,
      );

      // 调度段此刻**不该**出现：任务还没落格，且调度段是轮首取一次、本轮复用——那一刻取到的是空。
      for (const [i, r] of reqs.slice(0, 2).entries()) {
        assert(
          !JSON.stringify(r.body).includes('【任务调度】'),
          `第 ${i + 1} 发请求（声明阶段）不该有任务调度段——就绪集还没有数据`,
        );
      }

      // ── 证据 ③：下一次请求带调度段，且点名的是**真的就绪**的那两条 ────────
      //
      // 断言只看**调度段自己那条消息**：请求体里本来就带着工具调用的参数历史
      // （`落地实现` 在 `vdfs_write` 的入参里），拿整包当判据等于在断言「历史里
      // 有历史」。
      const nextMsgs = reqs[2].body.messages ?? [];
      // 请求级三段是**系统注入的读视图** ⇒ `role: system`（标成 `user`
      // 会让「最后一条 user = 本轮发言」这个判据失真——t36 就是这么红的）。
      const sections = nextMsgs.filter(
        (m) => m.role === 'system' && textOf(m).includes('【任务调度】'),
      );
      assertEq(
        sections.length,
        1,
        `声明之后的下一次请求应恰有一条调度段消息（实际 ${sections.length}；首条 = ${JSON.stringify(
          textOf(nextMsgs[0]).slice(0, 80),
        )}）`,
      );
      const sectionText = textOf(sections[0]);
      assert(
        sectionText.includes('t1、t3'),
        `就绪集应是 [t1, t3]（t2 还等着 t1）——实际段落: ${JSON.stringify(sectionText)}`,
      );
      assert(
        !sectionText.includes('落地实现') && !sectionText.includes('分析架构'),
        `调度段只给候选集的 id 与一句判据，不复述清单正文——实际段落: ${JSON.stringify(sectionText)}`,
      );

      // ── 证据 ④：出口读数与下一次请求**同源**（gateway `agent/stats`）────
      const api = startLongLivedCli({
        ...base,
        agentAdr: agentAdr(AID),
        gatewayPort: GATEWAY_PORT,
      });
      try {
        await api.waitGatewayReady();

        // 转写不变量（经生产读出口读回，与前端加载历史同一出口）
        const msgs = await readAgentMessages(api, AID);
        assertTranscriptInvariants(msgs, 'T31');

        const inv = await api.actionInvoke(agentAdr(AID), 'agent.stats', {}, { agent_adr: agentAdr(AID) });
        assertEq(inv.status, 200, `agent/stats 应成功（实际: ${JSON.stringify(inv.body)}）`);
        const stats = inv.body?.data;
        assert(stats, `响应应带 data 载荷（实际: ${JSON.stringify(inv.body)}）`);
        assertEq(
          stats.invariants.length,
          0,
          `声明那一轮已收束 ⇒ 断言全绿（实际: ${JSON.stringify(stats.invariants)}）`,
        );
        assertEq(
          stats.readyset.ready.map((t) => t.task_id),
          ['t1', 't3'],
          `出口读出的就绪集应与调度段点名的两条一致（实际: ${JSON.stringify(stats.readyset)}）`,
        );
        assertEq(
          stats.readyset.ready[1].depends_on,
          [],
          '就绪任务的依赖必然已全部终态（放进集合时就满足，不是断言时才校验）',
        );
        assertEq(stats.tasks?.total, 3, '完整任务概览不应被调度容量截断');
        assertEq(stats.tasks?.in_progress, 1, 't1 是进行中');
        assertEq(stats.tasks?.blocked, 1, 't2 等待 t1');
        assertEq(stats.tasks?.pending, 1, 't3 未开始');
        const overview = Object.fromEntries(stats.tasks.items.map((item) => [item.id, item]));
        assertEq(overview.t1.goal, '分析架构', '概览必须保留任务目标');
        assertEq(overview.t2.status, 'blocked', '概览必须解释阻塞');
        assertEq(overview.t2.waiting_on, ['t1'], '概览必须点名正在等待的依赖');
        const taskPanel = stats.panel.sections.find((section) => section.title === '任务');
        assert(taskPanel, 'owner 应通过通用面板扩展面交付任务分区');
        assert(
          taskPanel.rows.some((row) => row.label === 't2' && row.value === '阻塞'),
          '任务分区应把阻塞状态直接展示给用户',
        );

        // 读侧闸：矩阵外主体 ⇒ 就绪集走**四列形态**（空切片 = `{ready: []}`），
        // 不是声誉那列的整列 `{}`——「没有任务」与「不给你看」由 `has_wal` 分辨。
        const denied = await api.actionInvoke(
          agentAdr(AID),
          'agent.stats',
          { principal: agentAdr('ghost') },
          { agent_adr: agentAdr(AID) },
        );
        assertEq(
          denied.status,
          200,
          `被拒读也应是 200 + 空读数（实际: ${JSON.stringify(denied.body)}）`,
        );
        assert(denied.body?.data?.has_wal, '有源但不给你看——与「没有源」要能分辨');
        const deniedReady = denied.body?.data?.readyset ?? {};
        assertEq(
          deniedReady.ready,
          [],
          '无读权限 ⇒ 就绪集为空表（形态与「确实没有就绪任务」一致，值域由 has_wal 分）',
        );
        assertEq(
          deniedReady.cap,
          1,
          '未授权读数的切片里没有配置事实 ⇒ `cap` 交出厂值（`TASK_CAP = 1`' +
            '容量由 owner 从事实读，读不到配置与「这条史还没写过配置」同一处置）',
        );
        assertEq(denied.body?.data?.tasks, null, '无读权限 ⇒ 任务概览整列不披露');
        assert(
          !denied.body.data.panel.sections.some((section) => section.title === '任务'),
          '无读权限 ⇒ owner 任务分区必须缺席',
        );
      } finally {
        api.stop();
      }
    } finally {
      llm.stop();
      cleanupHomedir(hd);
      // 收尾必须等子进程真的退干净（与 t28/t30 同一约定：Windows 上带活子进程退出会撞
      // libuv 断言，表现为「断言全过、退出码 0xC0000409」）。
      await waitFor(() => !process.getActiveResourcesInfo().includes('ProcessWrap'), {
        what: '长驻 CLI / mock-llm 子进程退出',
      });
    }
  },
);
