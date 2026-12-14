import './_selfrun.mjs';
// T74 淘汰回路（相应批次，DE-043 §6 断言 3）：
// 声誉低于阈值 ⇒ 一条**可审计**的 `verdict.asserted` 收回 `assign.work` ⇒ `agent_run`
// 被闸拒（同智能体与**别的智能体**都拒——部署级口径）。
//
// ## 本用例钉的是什么
//
// §2 的「淘汰」行在生产里的完整链路，四格各只有 e2e 能看见**接在一起**：
//
// | 格 | 单测钉在哪 | 这里钉什么 |
// |---|---|---|
// | 裁决可读 | `derived_facts.test.rs` / `actors/mod.test.rs` | 拒因文案点名 `verdict.asserted` 与被收回的能力 |
// | 闸拒 `agent_run` | owner 插件的 `DelegationGate` 判据 + `loop` 的 `dispatch/gates.test.rs`（映射） | 工具结果真的是 `Refused: …` 且回灌进了模型下一发请求 |
// | 跨智能体生效 | 同上（部署级扫描） | **另一个智能体**的同一次 `agent_run` 同样被拒 |
//
// ## 场景（三个轮次）
//
// - **A 轮 1**（正对照）：`vap://agent/main` 委托一个**不存在**的智能体 ⇒ 工具失败 ⇒
//   立约 + 违约 ⇒ 声誉 −1 ⇒ 轮末落裁决。这一轮的 `agent_run` **放行**（闸只在
//   裁决之后才可能拒）——正对照与淘汰同批，缺了它「闸恒拒」也能全绿。
// - **A 轮 2**：再委托 ⇒ 闸拒（同智能体，覆盖层里已有那条撤销）；轮末不再落第二条
//   裁决（幂等），但如实再记一笔违约——可见判据是拒因不变、声誉列再记一笔。
// - **B 智能体**：另一个智能体、同一主体 ⇒ 同样被拒。裁决在 A 的 WAL 里，B 开面时
//   由智能体把**已裁决**的 `verdict.asserted` 播种进 B 的事实流，于是闸在
//   B 的**本地切片**里就能拒——「换个智能体绕开淘汰」这条静默面由这一格钉住。
//
// ## 为什么 B 的 WAL 里也有那条裁决（开面播种，不是本地重算）
//
// 淘汰**驱动**是智能体级的（读本智能体 WAL 算声誉、判既有裁决），闸的**读侧**只看
// 智能体本地切片。B 是新智能体、本地不可能自己长出一条「别人智能体的」裁决，因此由既有的
// 开面调用方在 `head() == 0` 时把部署级 last-wins 后的裁决**复制**进来。
// B 轮末的派生事实看到本地已有裁决 ⇒ 不再落第二条（幂等）。本用例从 B 的拒因与
// 声誉列判这条复制事实已生效，不再直读 `source_seq` / `produced_by`。
import {
  modelAdr, agentAdr,
  MockLlm,
  makeHomedir,
  dialogFaceOff,
  cleanupHomedir,
  nextPort,
  runCli,
  startLongLivedCli,
  readAgentMessages,
  waitFor,
  assert,
  assertEq,
  defineCase,
  providerConfig,
  PROVIDER_ID,
  assertTranscriptInvariants,
  msgRoleOf,
} from '../helpers.mjs';

/** 智能体 A：两轮（轮 1 违约 ⇒ 裁决；轮 2 被拒）。 */
const A_SID = 'e2e-t74-elim';
/** 智能体 B：淘汰之后另起一个智能体（部署级判据）。 */
const B_SID = 'e2e-t74-cross';

const A_Q1 = '第一问：把这件事委托给子智能体。';
const A_Q2 = '第二问：再委托一次。';
const B_Q = '换个智能体再委托一次。';

/** 请求体里最后一条 user 消息的正文（mock 匹配同口径）。 */
function lastUserText(r) {
  const msgs = r.body?.messages ?? [];
  const last = [...msgs].reverse().find((m) => msgRoleOf(m) === 'user');
  if (typeof last?.content === 'string') return last.content;
  if (Array.isArray(last?.content)) return last.content.map((p) => p.text ?? '').join('');
  return '';
}

export default defineCase(
  'T74 淘汰回路：违约 ⇒ verdict.asserted 收回 assign.work ⇒ agent_run 被拒（同智能体与跨智能体）',
  async () => {
    const llm = await new MockLlm([
      // A 轮 1：真跑一次 agent_run，委托一个不存在的智能体 ⇒ 工具失败 ⇒ 违约
      {
        id: 'a1-tool',
        match: A_Q1,
        once: true,
        toolCalls: [
          {
            id: 'call_a1',
            name: 'agent_run',
            arguments: { persona_id: 'ghost-agent', prompt: '把第一件事办了' },
          },
        ],
      },
      { id: 'a1-final', once: true, content: '第一轮的答复。' },
      // A 轮 2：再委托 ⇒ 闸拒（工具结果回灌后照常收束）
      {
        id: 'a2-tool',
        match: A_Q2,
        once: true,
        toolCalls: [
          {
            id: 'call_a2',
            name: 'agent_run',
            arguments: { persona_id: 'ghost-agent', prompt: '再委托一次' },
          },
        ],
      },
      { id: 'a2-final', once: true, content: '第二轮的答复。' },
      // B 智能体：另一个智能体、同一主体 ⇒ 同样被拒
      {
        id: 'b-tool',
        match: B_Q,
        once: true,
        toolCalls: [
          {
            id: 'call_b',
            name: 'agent_run',
            arguments: { persona_id: 'ghost-agent', prompt: '把另一件事办了' },
          },
        ],
      },
      { id: 'b-final', once: true, content: 'B 智能体的答复。' },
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
        ...dialogFaceOff(),
      },
    });

    const base = { homedir: hd.homedir, workdir: hd.workdir, modelAdr: modelAdr(PROVIDER_ID) };

    try {
      // ── ① A 轮 1：委托失败 ⇒ 违约 ⇒ 轮末落裁决 ──────────────────────────
      const a1 = await runCli({ ...base, agentAdr: agentAdr(A_SID), message: A_Q1 });
      assertEq(a1.code, 0, `A 轮 1 退出码（stderr: ${a1.stderr.slice(0, 400)}）`);

      // ── ② A 轮 2：再委托 ⇒ 闸拒（裁决可审计性由 ④ 的拒因与 ⑤ 的声誉列判）──
      const a2 = await runCli({ ...base, agentAdr: agentAdr(A_SID), message: A_Q2 });
      assertEq(a2.code, 0, `A 轮 2 退出码（stderr: ${a2.stderr.slice(0, 400)}）`);

      // ── ③ B 智能体：部署级口径——别处的裁决在这里照样拒 ────────────────────
      const b = await runCli({ ...base, agentAdr: agentAdr(B_SID), message: B_Q });
      assertEq(b.code, 0, `B 智能体退出码（stderr: ${b.stderr.slice(0, 400)}）`);

      // ── ④ 请求留痕：拒因真的回灌进了模型（用户与模型都看得见）────────────
      const reqs = await llm.requests();
      /** 某一轮用户问题的**第二发**请求（工具结果回灌那发）里的工具结果正文。 */
      const toolResultOf = (q) => {
        const rs = reqs.filter((r) => lastUserText(r) === q);
        assertEq(rs.length, 2, `${q} 应恰好两发请求（工具轮 + 回灌；实际 ${rs.length}）`);
        const tools = (rs[1].body?.messages ?? []).filter((m) => m.role === 'tool');
        assert(tools.length > 0, `第二发应带回灌的工具结果（实际 roles: ${JSON.stringify((rs[1].body?.messages ?? []).map((m) => m.role))}）`);
        return JSON.stringify(tools);
      };

      // 正对照：轮 1 的 agent_run **放行**过——失败来自「子智能体不存在」，不是闸。
      const a1Tool = toolResultOf(A_Q1);
      assert(!a1Tool.includes('Refused'), `轮 1 的委派应真的执行过（实际: ${a1Tool.slice(0, 300)}）`);
      // 轮 2 与 B：闸拒，且拒因点名能力与原因。
      const a2Tool = toolResultOf(A_Q2);
      assert(a2Tool.includes('Refused'), `轮 2 应被闸拒（实际: ${a2Tool.slice(0, 300)}）`);
      assert(a2Tool.includes('assign.work'), `拒因应点名被收回的能力（实际: ${a2Tool.slice(0, 300)}）`);
      assert(a2Tool.includes('verdict.asserted'), '拒因应点名裁决事件（可审计）');
      const bTool = toolResultOf(B_Q);
      assert(bTool.includes('Refused'), `B 智能体应被闸拒（实际: ${bTool.slice(0, 300)}）`);
      assert(bTool.includes('assign.work'), `B 的拒因同样点名能力（实际: ${bTool.slice(0, 300)}）`);

      // ── ⑤ 生产读出口：转写不变量 + 读数 ─────────────────────────────────
      const api = startLongLivedCli({
        ...base,
        agentAdr: agentAdr(A_SID),
        gatewayPort: GATEWAY_PORT,
      });
      try {
        await api.waitGatewayReady();

        const aMsgs = await readAgentMessages(api, A_SID);
        assertTranscriptInvariants(aMsgs, 'T74 智能体 A');
        const aToolNodes = aMsgs.filter((m) => msgRoleOf(m) === 'tool');
        assertEq(aToolNodes.length, 2, '智能体 A 两个工具结果节点（轮 1 真跑 + 轮 2 被拒）');
        assert(
          JSON.stringify(aToolNodes[1]).includes('Refused'),
          `轮 2 的工具节点应带拒因（实际: ${JSON.stringify(aToolNodes[1]).slice(0, 300)}）`,
        );

        const bMsgs = await readAgentMessages(api, B_SID);
        assertTranscriptInvariants(bMsgs, 'T74 智能体 B');
        assert(
          bMsgs.some((m) => msgRoleOf(m) === 'tool' && JSON.stringify(m).includes('Refused')),
          'B 智能体转写里应有一条被拒的工具结果',
        );

        // 读数：A 的声誉（−2：两笔违约）与不变量为空。
        const stats = await api.actionInvoke(agentAdr(A_SID), 'agent.stats', {}, { agent_adr: agentAdr(A_SID) });
        assertEq(stats.status, 200, `agent/stats 应成功（实际: ${JSON.stringify(stats.body)}）`);
        const data = stats.body?.data;
        assert(data, `响应应带 data 载荷（实际: ${JSON.stringify(stats.body)}）`);
        assertEq(
          data.reputation.by_principal['vap://agent/main']?.score,
          -2,
          '两轮各一笔违约 ⇒ 声誉 −2（闸拒的那笔也如实记账）',
        );
        assertEq(
          data.reputation.by_principal['vap://agent/main']?.broken,
          2,
          '违约两笔',
        );
        assertEq(
          data.invariants.length,
          0,
          `裁决也是普通事件，不变量清单应为空（实际: ${JSON.stringify(data.invariants)}）`,
        );
      } finally {
        api.stop();
      }
    } finally {
      llm.stop();
      cleanupHomedir(hd);
      // 收尾必须等子进程真的退干净：Windows 上带着活子进程 `process.exit()` 会撞
      // libuv 的 `uv_async_send` 断言，表现是**断言全过、退出码却是 0xC0000409**
      // ——判据过了却判失败。
      await waitFor(() => !process.getActiveResourcesInfo().includes('ProcessWrap'), {
        what: '长驻 CLI / mock-llm 子进程退出',
      });
    }
  },
);
