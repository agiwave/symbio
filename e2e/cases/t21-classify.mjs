import './_selfrun.mjs';
// T21 轮首判决：规则短路 / 快速档分类 / 需要干活 / 开关与卸载的平凡值。
//
// ## 本用例钉的是什么
//
// `classify` 真的开始判决，`agent` 接上它。判决是**枚举**，编排层据此
// **执行**——因此本用例验的不是"插件返回了什么"，而是**会话行为随判决改变**：
//
// | 线 | 输入 | 判决 | 会话行为 |
// |---|---|---|---|
// | A 规则短路 | 「谢谢」 | `Answered{thanks}` | **零** LLM 请求，不进工具循环 |
// | B 快速档 | 「我们刚才聊了什么」 | `Answered{clarify}` | 有分类请求；**无**工具节点 |
// | C 需要干活 | 「读一下 README」 | `Escalate{needs_work}` | 有工具节点（工具真跑） |
// | D 开关平凡值 | 「谢谢」+ `classify_enabled=false` | 不判决 | 与今天逐字一致（有 LLM 请求） |
// | E 卸载平凡值 | 「谢谢」+ 不挂载 `classify` | 不判决 | 与今天逐字一致（有 LLM 请求） |
//
// ## 为什么断言落在"请求数"与"节点"上，而不是"判决值"
//
// 判决值是**中间产物**：`classify` 的返回只在进程内活一次，落库的是它的**后果**。
// 拿判决值当断言，等于测一个用户看不到也存不下来的东西；而"零 LLM 请求"
// 与"没有工具节点"是同一件事的**可观测形式**——它们才是判据。
// 判决值本身（规则表命中什么、四选一怎么映射）由单测穷举，见
// `crates/symbio-plugin-classify/src/rules.test.rs` 与 `classify.test.rs`。
//
// ## 为什么每一条线都要"先取请求基线"
//
// 一个 mock 实例服务全部五条线，`requests()` 是**累计**的。基线相减是唯一不会
// 随"再加一条线"而失效的写法（T19 已经踩过这个坑）。
//
// ## 为什么平凡值线要另起 homedir 与进程
//
// 两个开关都在**启动时**读进内存（`classify_enabled` 进 `AgentConfig`、停用进装配期），
// 运行期改配置不会生效。因此 D / E 两条平凡值线只能另起进程——它们验的正是
// "这条路径在关掉之后与今天逐字一致"。
//
// 端口来自 homedir 里的插件配置，而**同一个 homedir 的端口是固定的**：复用 `hd` 的
// 进程就得复用它的端口，而那个端口刚被 kill 掉，可能还在 TIME_WAIT 里。E 线因此
// 不复用 `hd`，而是另起一个 homedir 并把停用位**预置**进 manifest
// （`ensure_manifest` 不覆盖已存在的文件 ⇒ 第一次装配就不构造 `classify`）。
//
// 三组 homedir / 端口分配：
//   A·B·C 共享第一个 homedir 与端口（同进程，只换会话 id）
//   D 另起 homedir + 端口（要 `classify_enabled=false`）
//   E 另起 homedir + 端口（要它"从一开始就没有 classify"）
import {
  modelAdr, agentAdr,
  MockLlm,
  makeHomedir,
  cleanupHomedir,
  startLongLivedCli,
  readAgentMessages,
  nextPort,
  waitFor,
  assert,
  assertEq,
  defineCase,
  providerConfig,
  PROVIDER_ID,
  assertTranscriptInvariants,
  msgTypeOf,
  msgRoleOf,
} from '../helpers.mjs';

/** 本用例的会话 id（一条断言线一个：五条线各自从零开始，断言互不污染） */
const AIDS = {
  rule: 'e2e-t21-rule',
  classify: 'e2e-t21-classify',
  work: 'e2e-t21-work',
  off: 'e2e-t21-off',
  unmounted: 'e2e-t21-unmounted',
};

function gatewayConfig(port) {
  return {
    inbound_enabled: true,
    inbound_protocol: 'http',
    inbound_bind: '127.0.0.1',
    inbound_port: port,
    inbound_token: '',
    inbound_readonly: false,
  };
}

export default defineCase(
  'T21 轮首判决：规则短路零 LLM / 快速档不进工具循环 / 需要干活照旧 / 开关与卸载平凡值',
  async () => {
    // 场景表按**数组顺序**匹配，`match` 是对最后一条 user 消息的子串匹配。
    //
    // 分类请求与工具循环请求的"最后一条 user 消息"**是同一条**（都是用户这句话），
    // 因此区分两者的唯一手段是顺序 + `once`：分类请求先发生，用它消耗掉
    // `once` 的那一条；工具循环的请求于是落到下一条匹配上。
    const llm = await new MockLlm([
      // 分类请求（B 线）：模糊问题 ⇒ 判「能直接答」。
      //
      // mock 返回哪个词是**任意**的（判决由词决定，不由提示词的措辞决定）。这里刻意
      // 选 `clarify` 而不是 `direct`：两者都落 `Answered`，但 `direct`（`from_context`）
      // 会多走一条**生成**产线（`compose` 再发一次静默 LLM 请求）——那是 T22 的主题，
      // 本用例只钉 `classify` 的判决与编排后果，不该顺带把生成产线拖进来。
      { id: 'cls-answer', match: '我们刚才聊了什么', content: 'clarify', once: true },
      // 分类请求（C 线，once）⇒ 判「要干活」
      { id: 'cls-work', match: '读一下 README', content: 'work', once: true },
      // 工具循环（C 线）：读文件
      {
        id: 'read-readme',
        match: '读一下 README',
        toolCalls: [
          { id: 'call_r1', name: 'vdfs_read', arguments: { path: 'README.md' } },
        ],
      },
      { id: 'after-read', afterTool: true, content: 'README 已经读完了。' },
      // D / E 两条平凡值线：没有判决，输入直接进工具循环 ⇒ 必须有一次请求可回
      { id: 'plain', content: '（平凡值线：照旧进工具循环）' },
    ]).start();

    const GATEWAY_PORT = nextPort();
    const hd = makeHomedir({
      providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
      pluginConfigs: {
        gateway: gatewayConfig(GATEWAY_PORT),
        // 两个开关的出厂默认都已是 `true`（起，见 `AgentConfig` 的字段文档）。
        // 这里仍**显式**写出，是让本用例的前提自证——不依赖任何默认值，翻转默认值
        // 不会悄悄改变本用例验的是什么。
        classify: { classify_enabled: true },
      },
    });

    const cli = startLongLivedCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      agentAdr: agentAdr(AIDS.rule),
      modelAdr: modelAdr(PROVIDER_ID),
      gatewayPort: GATEWAY_PORT,
    });
    await cli.waitGatewayReady(20_000, 'A·B·C 线进程');

    /** mock 收到的请求数（**累计**——每条线开跑前取一次基线相减） */
    const reqCount = async () => (await llm.requests()).length;

    /** 建会话并把一条消息写进收件箱（**唯一输入入口**） */
    const send = async (aid, text) => {
      const root = (await cli.actionInvoke('', 'vdfs.root')).body?.data?.path;
      assert(typeof root === 'string' && root.length > 0, 'vdfs/root 应返回根地址');
      const agentAddr = `${root}/agent/${aid}`;

      const created = await cli.actionInvoke(
        agentAddr,
        'vdfs.write',
        { content: { create: true, text: JSON.stringify({ metadata: { workdir: hd.workdir, mode: 'auto', risk_level: 'medium' } }) } });
      assertEq(created.status, 200, `创建会话 ${aid}（${JSON.stringify(created.body)?.slice(0, 300)}）`);

      const w = await cli.actionInvoke(`${agentAddr}/inbox`, 'vdfs.write', { content: { text } });
      assertEq(w.status, 200, `写收件箱 ${aid}（${JSON.stringify(w.body)?.slice(0, 300)}）`);
    };

    /** 等该会话的消息数达到 n（读出口判据：`vdfs.read` 智能体叶子，与前端同一条路） */
    const waitMessages = (c, aid, n, what) =>
      waitFor(async () => ((await readAgentMessages(c, aid)) ?? []).length >= n, {
        what,
        timeoutMs: 40_000,
      });

    /**
     * 等一条**注定不产生任何 LLM 请求**的轮次收尾。
     *
     * 判据是"输入被消费"：收件箱条目被抽干后写入的 user 消息会落库
     * （读出口看得到它），而本轮没有后续节点。等它出现再断言请求数，
     * 断言才有意义——否则可能在会话还没开始跑的时候就读到一个空请求表。
     */
    const waitTurnConsumed = (c, aid) => waitMessages(c, aid, 1, `${aid} 的输入被消费并落库`);

    try {
      // ── A 规则短路：「谢谢」⇒ 判决在规则表里出结果，零 LLM 请求 ──
      let base = await reqCount();
      await send(AIDS.rule, '谢谢');
      await waitTurnConsumed(cli, AIDS.rule);
      // 轮次收尾与"请求已发出"之间没有顺序保证，因此这里必须**等一个确定的量**：
      // 等到该会话有输入落库之后，再给分类请求留出的窗口若真存在，它必然已经发出。
      await new Promise((r) => setTimeout(r, 800));
      assertEq(
        (await reqCount()) - base,
        0,
        '规则短路必须零 LLM 请求（问候 / 致谢这类输入不该付一次分类往返）',
      );
      const ruleMsgs = await readAgentMessages(cli, AIDS.rule);
      assertTranscriptInvariants(ruleMsgs, 'T21-A');
      assert(
        !ruleMsgs.some((m) => msgTypeOf(m) === 'tool_call'),
        'A 线不该出现工具调用节点（判决说不用干活）',
      );

      // ── B 快速档：「我们刚才聊了什么」⇒ 一次分类请求，但**不进工具循环** ──
      base = await reqCount();
      await send(AIDS.classify, '我们刚才聊了什么');
      await waitFor(async () => (await reqCount()) - base >= 1, {
        what: 'B 线出现分类请求',
        timeoutMs: 40_000,
      });
      await waitMessages(cli, AIDS.classify, 1, 'B 线的输入落库');
      // compose 的答话是**第二个**请求（分类之后）写下的；只等分类请求与输入落库
      // 就去读转写，读到的可能是「答话还没到」的中间态（并发 e2e 下实测偶发 0 条）。
      // 这里等它真的出现再断言：仍然是「恰一条」，泄漏的形态（多出第二条）照旧判红。
      await waitFor(async () => {
        const msgs = (await readAgentMessages(cli, AIDS.classify)) ?? [];
        return msgs.filter((m) => msgRoleOf(m) === 'assistant').length >= 1;
      }, { what: 'B 线的 compose 答话落库', timeoutMs: 40_000 });
      const clsMsgs = await readAgentMessages(cli, AIDS.classify);
      assertTranscriptInvariants(clsMsgs, 'T21-B');
      assert(
        !clsMsgs.some((m) => msgTypeOf(m) === 'tool_call'),
        'B 线判决是"能直接答" ⇒ 不该有工具调用节点',
      );
      assert(
        !clsMsgs.some((m) => msgTypeOf(m) === 'turn'),
        'B 线不进工具循环 ⇒ 不该有 Turn 组合节点',
      );

      // 分类请求是**内部请求**：它必须静默（不产生任何可见节点）。
      //
      // 断言取它**真正要拦的东西**：分类请求自己不得泄漏成可见节点。`compose` 为
      // `Answered` 写一句答话之后，"零助手节点"不再成立，因此判据落在"恰一条助手
      // 正文节点，且它是带对话面标记的那条"上。
      //
      // 判据取**父是轮根 + `meta.surface = "reply"`**：泄漏的形态是多出来
      // 的第二条正文（分类请求自己说了一句话），它与答话的差别只在标记，不在位置。
      const userMsg = clsMsgs.find((m) => msgRoleOf(m) === 'user');
      assert(userMsg, 'B 线应有用户消息节点（轮根）');
      const assistants = clsMsgs.filter((m) => msgRoleOf(m) === 'assistant');
      assertEq(
        assistants.length,
        1,
        `B 线只该有 compose 写的那一条答话（实得 ${assistants.length} 条助手节点）`,
      );
      assertEq(
        assistants[0].parent_id,
        userMsg.id,
        '答话挂在轮根下（与工具轮的正文子同级）',
      );
      assertEq(assistants[0].meta?.surface, 'reply', '答话必须带对话面标记（surface 是数据概念）');
      assertEq(assistants[0].meta?.reason, 'clarify', '答话必须带上游判决的理由码（原样透传）');

      // ── C 需要干活：「读一下 README」⇒ Escalate ⇒ 工具真的跑 ──
      base = await reqCount();
      await send(AIDS.work, '读一下 README');
      await waitFor(async () => ((await readAgentMessages(cli, AIDS.work)) ?? []).some((m) => msgTypeOf(m) === 'tool_call'), {
        what: 'C 线出现工具调用节点',
        timeoutMs: 40_000,
      });
      await waitFor(async () => ((await readAgentMessages(cli, AIDS.work)) ?? []).some((m) => msgRoleOf(m) === 'tool'), {
        what: 'C 线工具结果落库',
        timeoutMs: 40_000,
      });
      // 工具结果落库早于模型最终答话：并发 e2e 下两步之间可能隔一次调度，
      // 直接读转写会读到「工具已跑完、答话还没写下」的中间态。先等答话出现，
      // 下面的内容判据与「恰一条助手文本」判据才不会把调度延迟误报成产品缺陷。
      await waitFor(
        async () => ((await readAgentMessages(cli, AIDS.work)) ?? []).some(
          (m) =>
            msgRoleOf(m) === 'assistant' &&
            msgTypeOf(m) === 'text' &&
            (m.content ?? '').includes('README'),
        ),
        { what: 'C 线模型最终答话落库', timeoutMs: 40_000 },
      );
      const workMsgs = await readAgentMessages(cli, AIDS.work);
      assertTranscriptInvariants(workMsgs, 'T21-C');
      assert(
        (await reqCount()) - base >= 2,
        'C 线应有分类请求 + 工具循环请求（至少两次）',
      );
      assert(
        workMsgs.some((m) => msgRoleOf(m) === 'assistant' && msgTypeOf(m) === 'text' && (m.content ?? '').includes('README')),
        'C 线应有模型给出的正文（判决放行后工具循环照旧跑完）',
      );
      // 分类请求是**内部请求**，必须静默。但 C 线不能照抄 B 线那条"零助手节点"的
      // 判据：这里 agent 循环本身就在发节点。真正的判据是**分类请求不泄漏成可见
      // 对话面节点**——它的可观测形态就是"助手侧多出一条文本"。
      //
      // 轮次根已退场（turn 词根目标 0）：终答是**根级对话面节点**（与用户发言互为
      // 兄弟），不再合成 Turn 骨架。因此不按「恰一个 Turn 根」判，而按「本轮恰一条
      // 助手对话面文本」判；泄漏的分类请求会让这里读到 2。
      const cReqs = (await reqCount()) - base;
      const answerTexts = workMsgs.filter(
        (m) => msgRoleOf(m) === 'assistant' && msgTypeOf(m) === 'text',
      );
      assertEq(
        answerTexts.length,
        1,
        `一句用户输入应恰有一条助手答话（本轮共 ${cReqs} 次模型请求，含 1 次静默分类；工具循环的多次往返在同一轮内；分类请求若泄漏成可见文本，这里会读到 2）`,
      );

      // ── D 开关平凡值：`classify_enabled = false` ⇒ 行为与今天逐字一致 ──
      //    这个布尔在**启动时**读进 `AgentConfig`，运行期改它不生效；因此本线
      //    另起 homedir + 进程（只换会话 id 是没用的）。
      //    另注：本线写的是**显式** `false` 而不是靠缺省——缺省那条路由
      //    `agent/config.test.rs` 的 `classify_and_compose_are_on_by_default` 单测钉住，
      //    这里验的是"这个开关本身有效"。
      const offPort = nextPort();
      const hdOff = makeHomedir({
        providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
        pluginConfigs: {
          gateway: gatewayConfig(offPort),
          classify: { classify_enabled: false },
        },
      });
      const cliOff = startLongLivedCli({
        homedir: hdOff.homedir,
        workdir: hdOff.workdir,
        agentAdr: agentAdr(AIDS.off),
        modelAdr: modelAdr(PROVIDER_ID),
        gatewayPort: offPort,
      });
      await cliOff.waitGatewayReady(20_000, 'D 线进程（另一个 homedir）');
      try {
        const offBase = await reqCount();
        const root = (await cliOff.actionInvoke('', 'vdfs.root')).body?.data?.path;
        const agentAddr = `${root}/agent/${AIDS.off}`;
        await cliOff.actionInvoke(
          agentAddr,
          'vdfs.write',
          { content: { create: true, text: JSON.stringify({ metadata: { workdir: hdOff.workdir, mode: 'auto', risk_level: 'medium' } }) } });
        await cliOff.actionInvoke(`${agentAddr}/inbox`, 'vdfs.write', { content: { text: '谢谢' } });
        // 关掉判决 ⇒ 「谢谢」照旧进工具循环 ⇒ 必然有一次 LLM 请求
        await waitFor(async () => (await reqCount()) - offBase >= 1, {
          what: 'D 线（判决关闭）出现 LLM 请求',
          timeoutMs: 40_000,
        });
      } finally {
        cliOff.stop();
        cleanupHomedir(hdOff);
      }

      // ── E 卸载平凡值：不挂载 `classify` ⇒ 行为与今天逐字一致 ──
      //    「没有这个插件也能正确运行」的可执行形式不是配置开关，而是**装配期**的
      //    不挂载：停用即"根本不构造"，路由随之 `NotFound`，`agent` 按"缺插件"放行。
      //
      //    实现上是**预置**停用位（而不是像 T17/T20 那样先跑一遍再改 manifest）：
      //    `ensure_manifest` 对已存在的文件直接返回，`mount_all` 扫到 `plugin_enabled:
      //    false` 就跳过 ⇒ 第一次装配就不构造它。这样 E 线不必重启 `hd` 的进程，
      //    也就不必复用 `hd` 的网关端口（复用刚被 kill 的端口会撞上 TIME_WAIT）。
      const unmountedPort = nextPort();
      const hdUn = makeHomedir({
        providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
        pluginConfigs: {
          gateway: gatewayConfig(unmountedPort),
          // 与 A/B/C 线**同一个完整值**：差别只有"挂不挂 classify"这一项，
          // 否则验的就不是"卸载"而是"两个变量一起变"。
          classify: { classify_enabled: true },
          classify: { plugin_enabled: false },
        },
      });
      const cli2 = startLongLivedCli({
        homedir: hdUn.homedir,
        workdir: hdUn.workdir,
        agentAdr: agentAdr(AIDS.unmounted),
        modelAdr: modelAdr(PROVIDER_ID),
        gatewayPort: unmountedPort,
      });
      await cli2.waitGatewayReady(20_000, 'E 线进程（classify 未挂载）');
      try {
        // 停用后路由必须消失（卸载的判据是"路由 NotFound"，不是"读了 enabled 字段"）
        const gone = await cli2.invoke('classify/decide', { principal: agentAdr(AIDS.unmounted), utterance: '你好' });
        assert(gone.status >= 400, `停用后 classify/decide 应不可达（实得 ${gone.status}）`);

        const unmBase = await reqCount();
        const root = (await cli2.actionInvoke('', 'vdfs.root')).body?.data?.path;
        const agentAddr = `${root}/agent/${AIDS.unmounted}`;
        await cli2.actionInvoke(
          agentAddr,
          'vdfs.write',
          { content: { create: true, text: JSON.stringify({ metadata: { workdir: hdUn.workdir, mode: 'auto', risk_level: 'medium' } }) } });
        await cli2.actionInvoke(`${agentAddr}/inbox`, 'vdfs.write', { content: { text: '谢谢' } });
        await waitFor(async () => (await reqCount()) - unmBase >= 1, {
          what: 'E 线（卸载判决插件）出现 LLM 请求',
          timeoutMs: 40_000,
        });
        const unmMsgs = (await readAgentMessages(cli2, AIDS.unmounted)) ?? [];
        assertTranscriptInvariants(unmMsgs, 'T21-E');
      } finally {
        cli2.stop();
        cleanupHomedir(hdUn);
      }
    } finally {
      cli.stop();
      llm.stop();
      cleanupHomedir(hd);
    }
  },
);
