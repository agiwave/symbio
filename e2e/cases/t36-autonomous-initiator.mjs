import './_selfrun.mjs';
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
// T36 自主层接线（`AutonomousInitiator` + `IntentGate`）：
// 智能体空闲到点 ⇒ 心跳触发一轮 ⇒ 「欲」过闸门 ⇒ 过了才真的发出那一轮。
//
// ## 本用例钉的是什么
//
// 接线判据：
// 「每件接线一条 e2e（**接线前后行为可见地不同**，否则等于没接）」，且两者必须
// 成对——无门即写 = 自主层直写对话/任务，破「自主写入对话 0」。本用例钉的是**这一对**：
//
// | 要证的事 | 唯一能看见它的地方 |
// |---|---|
// | 心跳**真的被定时器驱动**（不是只在测试里被调用） | 真进程里跑够一个 tick，转写里长出心跳提示词那一轮 |
// | 闸门**真的在链上**（不是摆设） | 就绪集（`agent/stats.readyset`）：过闸 ⇒ 那条长任务在其中；拒收 ⇒ 就绪集里没有它 |
// | 「它有多主动」**读得出来**（SC-012 判据 3） | 主动性列（`agent/stats.conation`）：过闸 ⇒ 一条带 `task_id` 的意图；拒收 ⇒ 那条目标不在列里 |
//
// ## 为什么必须端到端（单测证不了的两件事）
//
// 单测（`transcript/autonomous.test.rs`）直接调 `record_autonomous_trigger`，把三种「不触发」
// 与四个事实的形状钉死了，但它证不了：
//
// 1. **定时器真的接上了**：`run_heartbeat_loop` 是常驻后台循环（15s tick），
//    单测里没有 ticker、没有 `list_agents`、没有 `updated_at` 空闲基线——
//    「到点真的会触发」只有真进程 + 真等一个 tick 才看得见；
// 2. **闸门真的在链上**：`IntentGate::approve` 的调用点在
//    `record_autonomous_trigger` 里，紧跟在「欲入格」之后——单测可以自己拿令牌
//    调 `approve`，但证不了**生产路径**有没有绕过它。本用例用「同一条链路、
//    只换闸门的判决」来钉：两个智能体走完全相同的代码，只有提示词长度不同，
//    一个真的跑出心跳轮、一个什么都没有。
//
// ## 闸门的两个判决怎么在一条用例里都跑到
//
// `IntentGate::evaluate` 的三条（DE-042 §4）：
// - `!policy.enabled` ⇒ 拒（**关停开关**，`conation_enabled` 默认 false）；
// - `goal.len() > max_goal_len`（默认 **200 字节**）⇒ 拒「目标过宽」；
// - 否则 ⇒ 放行。
//
// 本用例把 `conation_enabled` 打开（走第三条路，验「能放行」），再用**两个智能体**
// 分别喂一条短提示词与一条 >200 字节的提示词：前者放行、后者被「目标过宽」拒。
// 两个智能体的心跳都到点（`HEARTBEAT_MAX_PER_TICK = 2`，一趟扫描正好各触发一次），
// 于是**同一个 tick、同一条链路**同时给出闸门的两侧判决——「行为可见地不同」的
// 唯一变量就是闸门，不是别的。
//
// ## 心跳怎么装：经 **heartbeat 资源**（用户可见入口），不碰内部存储
//
// 装心跳的正路是模型在智能体里用通用 `vdfs_write` 写 `heartbeat/config` 资源
// （`action=set`，配置校验与落盘在心跳插件内聚）——它与触发、调度走同一条生产机制。
// `interval_seconds` 取下限 10s（调度器 15s 一 tick + 0–30s 抖动），触发轮以心跳提示词
// 作为用户发言落进转写，于是「有没有过闸」在**转写读出口**上直接可读（`vdfs.read`
// 智能体叶子，前端加载历史同一出口）。
//
// 长驻 CLI 用**中立智能体 id**：REPL 启动时会把自己那个智能体的 `updated_at` 推到 now，
// 拿被测智能体当 REPL 智能体就会把被测智能体的空闲基线抹掉（SID_OK 于是比 SID_BROAD
// 晚触发）。
import {
  modelAdr, agentAdr,
  MockLlm,
  makeHomedir,
  dialogFaceOff,
  cleanupHomedir,
  startLongLivedCli,
  nextPort,
  waitFor,
  assert,
  assertEq,
  defineCase,
  providerConfig,
  PROVIDER_ID,
  readAgentMessages,
  msgRoleOf,
} from '../helpers.mjs';

/**
 * 两个智能体：同一份代码、同一条链路，只有心跳提示词长度不同 ⇒ 闸门判决不同。
 *
 * ## 名字是**按相位挑过**的，不是随手起的
 *
 * `heartbeat/scheduler.rs` 的到点时刻 = `interval_seconds` + `phase_ms(id)` 第一次被
 * 15s tick 扫到的那个格点，而 `phase_ms` 是 id 的**确定性哈希**（0–30s）。用例的判据
 * 是「两个智能体在**同一个 tick** 里各触发一次」（`HEARTBEAT_MAX_PER_TICK = 2`），所以
 * 两条 id 的相位都必须小到让首个 tick 就成立：实测 `e2e-t36-gate-pass` = 1s、
 * `e2e-t36-deny` = 4s（旧名 `e2e-t36-ok` 是 21s ⇒ 要等第二个 tick，整例白白多 15s）。
 *
 * 代价：换工具链后 `DefaultHasher` 的实现若变，相位跟着变，落回两个 tick——用例
 * **仍然绿**，只是慢 15s（两条 waitFor 各有 100s 兜底）。换名字前先算一遍相位。
 *
 * ## 为什么最后还要**主动等第二个 tick**
 *
 * 「同一条长目标只开一次」的去重判据归能力包 `conation`（ 站位表），智能体的单测二进制
 * 里没有 owner ⇒ 那一条在原处**不可能**成立（详见用例里那段的注释）。判据挪到这里：
 * 第一次表达与第二次表达之间隔着一次调度，只有真跑两轮才看得见「没重开」。
 * 它给本用例加约 15s（一个 tick），这是判据搬家的价格，不是可以省的余量。
 */
const SID_OK = 'e2e-t36-gate-pass';
const SID_BROAD = 'e2e-t36-deny';

/**
 * 装心跳那一轮的用户发言：**两智能体各一条、互不为子串**。
 *
 * 曾经的写法是两条同文（`MSG`），靠 `once` + 场景数组顺序「各自消耗各自那条」——
 * 那把判据绑在了 **mock 场景的消耗顺序**上，而消耗顺序由「哪个智能体的轮先到 LLM」决定，
 * 后者取自智能体目录的 `read_dir` 顺序（`crates/symbio-plugin-agent/src/store/mod.rs::agent_dirs_under`
 * 未钉排序）：NTFS 上恰是名字序、ext4 上是哈希序。于是同一份用例在 CI（Linux）上
 * 让 `e2e-t36-broad` 拿到短提示词场景、`e2e-t36-ok` 拿到长提示词场景，两条判据双双
 * 落空。**判据不能住在平台顺序里**：这里改成按内容配对，
 * 与到达顺序无关。
 *
 * 「只有心跳提示词长度不同」这条不变：分岔发生在**心跳提示词**上（闸门读的是它），
 * 装心跳那条发言只是入口，两条文本走完全相同的代码。
 */
const MSG_OK = '开始工作（目标一）';
const MSG_BROAD = '开始工作（目标二）';

/** 闸门**放行**的提示词：短（远低于 200 字节上界）⇒ 应开出心跳轮。 */
const PROMPT_OK = '推进待办';

/**
 * 闸门**拒收**的提示词：> 200 字节 ⇒ `goal too broad`。
 *
 * 上界是**字节**不是字符（`ConationCandidate.goal.len()` = `String::len()`），
 * 中文一个字 3 字节 ⇒ 约 66 字之后就被拒（`config.rs::conation_enabled` 的注记）。
 */
const PROMPT_BROAD =
  '把当前所有尚未完成的工作项、它们各自的上下文、可能影响这些工作项推进的外部因素、' +
  '以及此前每一次尝试留下的结论都仔细检查一遍，然后持续不断地推进直到全部完成';

/**
 * 心跳间隔。**注入后取 1s**：`due()` 的到点门槛是 `interval_seconds + 相位`，
 * 出厂下限 10s 会让「等一个 tick」变成「等 10s 空闲」——tick 注入的收益全被间隔
 * 门槛吃掉。本用例已注入 `SYMBIO_HEARTBEAT_MIN_INTERVAL_SECS=1`（下限随 tick 收紧），
 * 间隔因此能压到 1s，与 tick 同粒度。判据不变：到点触发、闸门分岔、只开一次。
 *
 * 不注入时（出厂下限 10s）本用例**不能**用 1s——写不进配置。`INTERVAL` 与注入
 * 配套改，见 `scheduler.rs` 的 `MIN_INTERVAL_OVERRIDE_SECS` 注记。
 */
const INTERVAL = 1;

export default defineCase(
  'T36 自主层接线：心跳到点成轮，闸门放行的智能体真的跑出来 / 拒收的什么都没有',
  async () => {
    // 上界是字节：先把这个前置条件本身钉住（否则「拒收」可能只是提示词太短没触发）。
    assert(
      Buffer.byteLength(PROMPT_BROAD, 'utf8') > 200,
      `拒收侧提示词必须超过闸门的 200 字节上界（实际 ${Buffer.byteLength(PROMPT_BROAD, 'utf8')} 字节）`,
    );
    assert(
      Buffer.byteLength(PROMPT_OK, 'utf8') <= 200,
      '放行侧提示词必须在上界之内',
    );

    const llm = await new MockLlm([
      // 装心跳：两条场景各由**自己智能体那条发言**命中（`match` 按内容配对），
      // 与两个智能体谁先跑轮无关——顺序进判据就是平台相关（见 `MSG_OK` 的注记）。
      {
        id: 'hb-ok',
        match: MSG_OK,
        once: true,
        content: '我先把心跳设置好。',
        toolCalls: [
          {
            id: 'call_hb_ok',
            name: 'vdfs_write',
            arguments: {
              path: 'vap://heartbeat/config',
              text: JSON.stringify({ action: 'set', interval_seconds: INTERVAL, prompt: PROMPT_OK }),
            },
          },
        ],
      },
      {
        id: 'hb-broad',
        match: MSG_BROAD,
        once: true,
        content: '我先把心跳设置好。',
        toolCalls: [
          {
            id: 'call_hb_broad',
            name: 'vdfs_write',
            arguments: {
              path: 'vap://heartbeat/config',
              text: JSON.stringify({ action: 'set', interval_seconds: INTERVAL, prompt: PROMPT_BROAD }),
            },
          },
        ],
      },
      // 工具结果轮（末条 role=tool）：两条线共用。
      { id: 'hb-after', afterTool: true, content: '心跳已设置。' },
      // 心跳触发轮：提示词没有专属场景 ⇒ 落末条兜底。
      { id: 'rest', content: '收到。' },
    ]).start();

    const GATEWAY_PORT = nextPort();
    const hd = makeHomedir({
      providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
      pluginConfigs: {
        // 读回走读出口（gateway `invoke` → `vdfs.read`），入站口必须开着
        // （与 T28/T31 同一约定）。
        gateway: {
          inbound_enabled: true,
          inbound_protocol: 'http',
          inbound_bind: '127.0.0.1',
          inbound_port: GATEWAY_PORT,
          inbound_token: '',
          inbound_readonly: false,
        },
        // heartbeat / conation 都是可选插件（不再默认装配），本用例验的正是它们
        // 装上之后「心跳到点 → 欲过闸门 → 那一轮真跑」这条链，故显式装上。
        heartbeat: {},
        // `conation_enabled` **显式打开**：它默认 false（DE-042 §4 平凡值「关掉后系统
        // 退化为纯响应式」），本用例验的是打开之后闸门**能放行**的那条路。
        // 拒收那条路不靠这个开关，靠提示词长度——两个判决因此可以并存。
        ...dialogFaceOff({ conation: { conation_enabled: true } }),
      },
    });

    // 长驻进程：调度器随插件树构建启动，第一个 tick 在 15s 后。用**中立智能体 id**
    // （不是被测的两个）：REPL 启动时会把自己智能体的 updated_at 推到 now，拿被测
    // 智能体当 REPL 智能体会把回拨的空闲基线抹掉。
    const cli = startLongLivedCli({
      homedir: hd.homedir,
      workdir: hd.workdir,
      agentAdr: agentAdr('e2e-t36-live'),
      modelAdr: modelAdr(PROVIDER_ID),
      gatewayPort: GATEWAY_PORT,
      // 调度节奏注入：tick 15s→1s、抖动 30s→2s、间隔下限 10s→1s。判据一条不变
      // （定时器真的接上、到点真的触发、第二次表达只开一次），变的只是「等一个 tick」
      // 与「等一个间隔」的尺度——本用例原先白等 30s（两个 tick），现在 ≤3s。见
      // `scheduler.rs` 的 `TICK_OVERRIDE_SECS` / `MIN_INTERVAL_OVERRIDE_SECS` 注记。
      env: {
        SYMBIO_HEARTBEAT_TICK_SECS: '1',
        SYMBIO_HEARTBEAT_JITTER_SECS: '2',
        SYMBIO_HEARTBEAT_MIN_INTERVAL_SECS: '1',
      },
    });

    /** 建智能体并把一条消息写进收件箱（唯一输入入口：与 T16/T20 同一手法） */
    const send = async (aid, text) => {
      const root = (await cli.actionInvoke('', 'vdfs.read', { parts: ['node'] })).body?.data?.path;
      assert(typeof root === 'string' && root.length > 0, 'vdfs/root 应返回根地址');
      const agentAddr = `${root}/agent/${aid}`;
      // 每个智能体各占一个工作区：清单即工作区清单（一个工作区只列一个活跃智能体），
      // 两个智能体若共用同一目录，第二个会在清单里被折叠掉——本用例需要同时看到两者。
      const workdir = join(hd.workdir, aid);
      mkdirSync(workdir, { recursive: true });
      const created = await cli.actionInvoke(
        agentAddr,
        'vdfs.write',
        { content: { create: true, text: JSON.stringify({ metadata: { workdir, mode: 'auto', risk_level: 'medium' } }) } });
      assertEq(created.status, 200, `创建智能体 ${aid}（${JSON.stringify(created.body)?.slice(0, 300)}）`);
      const w = await cli.actionInvoke(agentAddr, 'message.post', { text });
      assertEq(w.status, 200, `写收件箱 ${aid}（${JSON.stringify(w.body)?.slice(0, 300)}）`);
    };

    /** 智能体节点：调度器看到的同一份 status / updated_at / metadata（公开 list 出口）。 */
    const agentNodeOf = async (aid) => {
      const root = (await cli.actionInvoke('', 'vdfs.read', { parts: ['node'] })).body?.data?.path;
      assert(typeof root === 'string' && root.length > 0, 'vdfs/root 应返回根地址');
      const listed = await cli.actionInvoke(`${root}/agent`, 'vdfs.read', { parts: ['children'] });
      assertEq(listed.status, 200, `列智能体清单（${JSON.stringify(listed.body)?.slice(0, 300)}）`);
      return (listed.body?.data?.children?.items ?? []).find((node) => node.name === aid) ?? null;
    };

    /** 该智能体转写里的用户发言正文（经读出口读回 = 前端加载历史同一出口） */
    const userTexts = async (aid) => {
      const msgs = (await readAgentMessages(cli, aid)) ?? [];
      return msgs
        .filter((m) => msgRoleOf(m) === 'user')
        .map((m) => (typeof m.content === 'string' ? m.content : ''));
    };

    const statsOf = async (aid) =>
      (await cli.actionInvoke(agentAdr(aid), 'agent.stats', {}, { agent_adr: agentAdr(aid) })).body?.data;

    /**
     * 某个智能体「装心跳那一轮」发出去的 `vdfs_write`（写 `heartbeat/config`）调用参数。
     *
     * 筛法是「最后一条 user 消息含该智能体的发言」——与 mock 的 `match` 同口径，读的是
     * **这条智能体自己的**调用。原先只在全量请求上 `.some(includes(PROMPT_OK))`：两条
     * 判据在配对错位时**同时满足**（`ok` 拿到长提示词、`broad`
     * 拿到短的，这两句照样绿，红的只是后面的心跳轮与就绪集——症状离真因隔了两层）。
     * 工具结果轮的历史里带着上一轮的 `tool_calls`，同属这一智能体，重复计入无碍
     * （判据是「含 / 不含」，不是次数）。
     */
    const hbCallsOf = async (marker) =>
      (await llm.requests())
        .filter((r) => {
          const users = (r.body.messages ?? []).filter((m) => m.role === 'user');
          return String(users.at(-1)?.content ?? '').includes(marker);
        })
        .flatMap((r) => (r.body.messages ?? []).flatMap((m) => m.tool_calls ?? []))
        .filter((c) => c.function?.name === 'vdfs_write')
        .map((c) => c.function?.arguments ?? '')
        .filter((a) => a.includes('heartbeat/config'));

    /**
     * 超时时的现场快照。
     *
     * 「心跳没到点」在这条用例里有三种长得一样的失败：调度器没扫到（LLM 请求数停在
     * 4）、扫到但闸门/事实源把触发挡下（请求数停在 4，stderr 里有 `[Heartbeat]` 的
     * 拒发理由）、跑了轮但提示词没落进转写（请求数在涨）。只带 stderr 尾部区分不了
     * 它们——而 CI（Linux）与本机（Windows）的分歧正落在这三种之一上。
     *
     * 这份快照确实取到了东西：CI 上读到的是「两个智能体的心跳轮都跑了，但
     * 提示词互换了」——分歧不在这三类里，而在**装心跳那一轮的配对**（同文发言 +
     * `once` 场景 = 按到达顺序配对，到达顺序取自未钉排序的智能体目录遍历）。见 `MSG_OK`
     * 的注记。
     *
     * **快照里的顺序就是它的可见性**：门禁只印失败日志的**末 40 行**，而 CLI stderr
     * 一轮就几十行。判据读数必须排在 stderr 之后，否则被推出窗口：把「读出口现状」放在
     * 8000 字符 stderr 之前，日志里只剩「轮确实
     * 跑了」那一半信息，三种病因还是分不开。
     */
    const diagnose = async () => {
      const rows = [];
      for (const aid of [SID_OK, SID_BROAD]) {
        const texts = await userTexts(aid).catch((e) => `读取失败: ${e?.message ?? e}`);
        const msgs = (await readAgentMessages(cli, aid).catch((e) => `读取失败: ${e?.message ?? e}`)) ?? [];
        const toolResults = Array.isArray(msgs)
          ? msgs
              .filter((m) => msgRoleOf(m) === 'tool')
              .map((m) => ({ parent_id: m.parent_id, status: m.status, content: m.content, meta: m.meta }))
          : msgs;
        const ready = await statsOf(aid)
          .then((d) => d?.readyset ?? null)
          .catch((e) => `读取失败: ${e?.message ?? e}`);
        const node = await agentNodeOf(aid).catch((e) => `读取失败: ${e?.message ?? e}`);
        const timing = node && typeof node === 'object'
          ? { status: node.status, updated_at: node.updated_at, heartbeat: node.metadata?.heartbeat ?? null }
          : node;
        rows.push(
          `  ${aid}｜转写用户发言=${JSON.stringify(texts)}｜工具结果=${JSON.stringify(toolResults)}｜就绪集=${JSON.stringify(ready)}｜调度输入=${JSON.stringify(timing)}`,
        );
      }
      const reqCount = await llm.requests().then((r) => r.length).catch(() => -1);
      const stderrLines = cli.out.stderr.split(/\r?\n/);
      const hb = stderrLines.filter((l) => /Heartbeat/i.test(l)).slice(-6).join('\n') || '（无 Heartbeat 行）';
      return [
        '',
        '--- 长驻 CLI stderr：含 Heartbeat 的行（末 6 条）---',
        hb,
        '--- 长驻 CLI stderr：末 14 行 ---',
        stderrLines.slice(-14).join('\n') || '（空）',
        `--- 读出口现状（LLM 请求数=${reqCount}，装心跳两轮共用 4 次）---`,
        ...rows,
      ].join('\n');
    };

    try {
      await cli.waitGatewayReady(20_000, 'T36 长驻进程');

      // ── 装心跳：发言内容即配对键，先跑哪个都一样 ─────────────────────────
      await send(SID_OK, MSG_OK);
      await send(SID_BROAD, MSG_BROAD);

      // 两个装心跳的轮次都真的跑了（工具调用各一次，参数各带各的提示词）。
      await waitFor(async () => (await llm.requests()).length >= 4, {
        what: '两个装心跳轮次跑完（各一次工具调用 + 一次结果回灌）',
        timeoutMs: 60_000,
      });
      const okCalls = await hbCallsOf(MSG_OK);
      const broadCalls = await hbCallsOf(MSG_BROAD);
      assert(
        okCalls.length >= 1 && okCalls.every((a) => a.includes(PROMPT_OK)),
        `SID_OK 的装心跳轮必须带短提示词（闸门放行侧；实际: ${JSON.stringify(okCalls)}）`,
      );
      assert(
        broadCalls.length >= 1 && broadCalls.every((a) => a.includes(PROMPT_BROAD)),
        `SID_BROAD 的装心跳轮必须带长提示词（闸门拒收侧；实际: ${JSON.stringify(broadCalls)}）`,
      );

      // LLM 请求数只证明结果轮已发出，不证明工具写入与轮末收尾都完成。调度器会
      // 静默跳过 working / 缺 metadata 的智能体，所以必须按它实际读取的节点面设闸。
      try {
        await waitFor(
          async () => {
            const [ok, broad] = await Promise.all([agentNodeOf(SID_OK), agentNodeOf(SID_BROAD)])
            const ready = (node, prompt) =>
              node?.status !== 'working' &&
              node?.metadata?.heartbeat?.enabled === true &&
              node?.metadata?.heartbeat?.interval_seconds === INTERVAL &&
              node?.metadata?.heartbeat?.prompt === prompt
            return ready(ok, PROMPT_OK) && ready(broad, PROMPT_BROAD)
          },
          {
            what: '两个智能体均结束 working 且心跳配置已落到调度器读取的节点面',
            timeoutMs: 60_000,
          },
        )
      } catch (e) {
        throw new Error(`${e.message}${await diagnose()}`)
      }

      // ── 等一个 tick：真进程里的调度器到点触发 ───────────────────────────
      // 放行侧应长出心跳轮（提示词作为用户发言落进转写）；拒收侧什么都不该有。
      try {
        await waitFor(
          async () => (await userTexts(SID_OK)).some((t) => t.includes(PROMPT_OK)),
          {
            what: 'SID_OK 的心跳轮落进转写（闸门放行 ⇒ 那一轮真的发生了）',
            timeoutMs: 100_000,
          },
        );
      } catch (e) {
        // 超时必带现场快照（三种「没到点」的长相一样，见 `diagnose`）。
        throw new Error(`${e.message}${await diagnose()}`);
      }

      // ── 证据：闸门的两侧判决——同一条链路，只有闸门在分岔 ───────────────
      //
      // ## 判据落在**就绪集**上，不落在转写上
      //
      // 闸门管的是「欲**升格成任务**」这件事（`conation.expressed` → `task.opened`），
      // **不是**「心跳轮开不开」。这条边界由单测钉死并写在文档里
      // （`heartbeat/tests.rs::an_over_broad_goal_is_refused_even_with_the_gate_open`：
      // 「拒绝同样是**事实**——触发与欲照样入格，只是不长成任务；静默拒绝就等于
      // 没有闸门」）。所以两侧智能体的**心跳轮都会跑**、提示词都进转写；拿转写判
      // 「拒收侧不发轮」是把闸门的职责读大了，判据本身错了。
      //
      // 闸门判决在用户可见面上的唯一形态是**就绪集**：过闸 ⇒ `task.opened` 落格
      // ⇒ 该任务进 `readyset.ready`；拒收 ⇒ 没有 `task.opened` ⇒ 就绪集里没有它。
      // 读口是生产路由 `agent/stats`（与 T31 同一出口、同一列），不碰内部存储。

      // 放行侧：等到就绪集里长出那条心跳任务（调度器 15s 一 tick + 抖动）。
      try {
        await waitFor(
          async () => ((await statsOf(SID_OK))?.readyset?.ready ?? []).length >= 1,
          {
            what: 'SID_OK 的心跳任务进就绪集（闸门放行 ⇒ 真的升格成 task.opened）',
            timeoutMs: 100_000,
          },
        );
      } catch (e) {
        // 超时必带现场快照（三种「没到点」的长相一样，见 `diagnose`）。
        throw new Error(`${e.message}${await diagnose()}`);
      }

      const okReady = (await statsOf(SID_OK))?.readyset?.ready ?? [];
      assert(
        okReady.length >= 1,
        `短提示词过闸 ⇒ 恰好开出一条心跳任务（同一条链路，只有闸门在分岔；实际: ${JSON.stringify(okReady)}）`,
      );
      // 任务号按触发 seq 派生（`hb-{triggered_seq}`，见 `heartbeat::mod.rs`）——这是
      // 「这条就绪任务确实出自心跳触发」在就绪集（只有 `task_id`/`seq`/`depends_on`
      // 三列）里唯一可辨识的形态。
      assert(
        okReady.every((t) => /^hb-\d+$/.test(t.task_id)),
        `就绪的那条必须是心跳任务（task_id 形如 hb-{触发 seq}；实际: ${JSON.stringify(okReady)}）`,
      );

      // 拒收侧：同样等到心跳轮跑过一轮（它照样开轮），但就绪集必须**始终为空**。
      try {
        await waitFor(
          async () => (await userTexts(SID_BROAD)).some((t) => t.includes(PROMPT_BROAD)),
          {
            what: 'SID_BROAD 的心跳轮落进转写（拒绝的是升格，不是开轮——轮照样开）',
            timeoutMs: 100_000,
          },
        );
      } catch (e) {
        throw new Error(`${e.message}${await diagnose()}`);
      }
      const broadReady = (await statsOf(SID_BROAD))?.readyset?.ready ?? [];
      assertEq(
        broadReady.length,
        0,
        `超长提示词被闸门判「目标过宽」⇒ **不得**升格成任务（就绪集必须空；实际: ${JSON.stringify(broadReady)}）`,
      );
      // 反向对照：拒收侧**也有**心跳轮（上面那条 waitFor 已证）——所以「就绪集空」
      // 不是因为「什么都没跑」，而正是闸门那一处分岔。两句话缺一，判据都能被
      // 「调度器压根没触发」这种平凡原因满足。
      assert(
        !JSON.stringify(broadReady).includes(PROMPT_BROAD),
        `拒收的目标不得出现在就绪集里（实际: ${JSON.stringify(broadReady)}）`,
      );

      // ── 第二个 tick：同一条长目标**只开一次**（去重判据随能力搬走之后，这里才证得了）
      // ────────────────────────────────────────────────────────────────
      //
      // 「哪些目标算已声明」这个判据已经搬进能力包（`conation.intents` 的 `declared`
      // 那一格，owner 在能力包），本插件只剩「读它、没声明过就开格」。两个半边**必须同时在场**
      // 才证得出「只开一次」：
      //
      // - 能力包自己的用例钉 `declared` 只含升格过的那几条（它不链接智能体）；
      // - 本条钉**组合**：真跑第二个 tick，`conation.expressed` 会多一条，
      //   `task.opened` 不许再多一条。
      //
      // 这条断言原来在智能体的单测里。搬走之后它在那个二进制里**不可能**成立（那里没有
      // owner，读不到 `declared`），而拿一份「算法一样」的替身让它继续绿，等于把
      // 「卸载能力包之后系统还完整」这句话变成不可判——替身不是 owner，它只是把红改绿。
      const okRounds = async () =>
        (await userTexts(SID_OK)).filter((t) => t.includes(PROMPT_OK)).length;
      const beforeSecond = await okRounds();
      try {
        await waitFor(async () => (await okRounds()) > beforeSecond, {
          what: 'SID_OK 的第二个心跳轮落进转写（去重要到第二次表达才看得见）',
          timeoutMs: 90_000,
        });
      } catch (e) {
        throw new Error(`${e.message}${await diagnose()}`);
      }
      const afterSecond = (await statsOf(SID_OK))?.readyset?.ready ?? [];
      assertEq(
        afterSecond.filter((t) => /^hb-\d+$/.test(t.task_id)).length,
        1,
        `第二次表达同一条目标 ⇒ **不得**再开一格（去重判据读的是能力包的 declared；实际: ${JSON.stringify(afterSecond)}）`,
      );

      // 跨智能体合并（`ViewDecl::agg`）：`fleet.axes.conation` 是能力包交的**汇总**，
      // 不是本插件算的。这里证两件事——那一格在真实装配里**有值**（agg 接上了），
      // 且率是从汇总的分子分母重算的（不是把各智能体的率再平均一遍：那是第二份口径）。
      const fleetConation = (await statsOf(SID_OK))?.fleet?.axes?.conation ?? null;
      assert(
        fleetConation !== null,
        `实例级主动性轴必须读得出来（能力包在、视图公开、agg 接上；实际: ${JSON.stringify(fleetConation)}）`,
      );
      const expressed = fleetConation.expressed;
      const escalated = fleetConation.escalated;
      assert(
        expressed >= 2 && escalated >= 1 && escalated <= expressed,
        `汇总的分子分母应可加（两个智能体都表达过，只有过闸那条升格；实际: ${JSON.stringify(fleetConation)}）`,
      );
      assertEq(
        fleetConation.adoption_rate,
        escalated / expressed,
        `汇总率必须由汇总的分子分母重算（实际: ${JSON.stringify(fleetConation)}）`,
      );

      // ── 「它有多主动」读得出来（SC-012 判据 3）────────────────────────
      //
      // `agent/stats.conation` 列（主动性外部效标）在生产里早就有，但在本条用例
      // 之前**没有任何 e2e 断言读过它**——读数口已定义而不被读，与没有读数口在
      // 用户侧是同一件事。本用例已经把 `conation_enabled` 打开、并真的跑出了
      // 一条过闸的自主意图，正是读这一列的地方。
      //
      // 列的口径（`stats.rs::conation` 的注记）：**分子与分母同出一列**——
      // 每条意图带 `task_id`，非空 = 已升格（分子），null = 只表达未升格（分母侧）。
      // 所以判据不是「拒收的 goal 不在列里」（它**在**，只是没升格），而是
      // **同一个 goal 在两列里分成两种形态**：过闸 ⇒ 带 task_id；拒收 ⇒ task_id 为 null。
      // 后者正是这一列能回答「它有多主动」的原因：只有分母没有分子，读数是 0 而不是缺席。
      const okConation = (await statsOf(SID_OK))?.conation ?? null;
      const okIntents = okConation?.intents ?? [];
      assert(
        okIntents.length >= 1,
        `过闸智能体的主动性列应记下至少一条意图（实际: ${JSON.stringify(okConation)}）`,
      );
      assert(
        okIntents.some((it) => typeof it.task_id === 'string' && it.task_id.length > 0),
        `过闸那条意图必须已升格（task_id 非空；实际: ${JSON.stringify(okIntents)}）`,
      );
      // 第二条意图来自**第二个 tick**（上面那一段特意等的）：它照样入列（欲是流），
      // 但**不得**再升格——「同一条长目标只开一格」在这一列里的形态就是「只有一个非空
      // task_id，其余全是 null」。这一句与 `readyset.ready` 那条互为两条独立证据：
      // 前者读意图流，后者读就绪集。
      const promoted = okIntents.filter((it) => typeof it.task_id === 'string' && it.task_id);
      assertEq(
        new Set(promoted.map((it) => it.task_id)).size,
        1,
        `第二次表达同一条目标不得再升格（只有一个 task_id；实际: ${JSON.stringify(okIntents)}）`,
      );
      assert(
        okIntents.filter((it) => !it.task_id).length >= 1,
        `重复表达照样进列（分母要留痕，去重只拦升格；实际: ${JSON.stringify(okIntents)}）`,
      );
      assert(
        okIntents.some((it) => String(it.goal ?? '').includes(PROMPT_OK)),
        `意图的 goal 应是过闸那条短提示词（实际: ${JSON.stringify(okIntents)}）`,
      );
      const broadConation = (await statsOf(SID_BROAD))?.conation ?? null;
      const broadIntents = broadConation?.intents ?? [];
      const broadOnGoal = broadIntents.filter((it) => String(it.goal ?? '').includes(PROMPT_BROAD));
      assert(
        broadOnGoal.length >= 1,
        `拒收侧也**表达过**意图（分母侧要留痕，否则「主动程度」没有分母；实际: ${JSON.stringify(broadConation)}）`,
      );
      assert(
        broadOnGoal.every((it) => it.task_id === null || it.task_id === undefined),
        `被闸门拒收的意图不得升格（task_id 必须为空；实际: ${JSON.stringify(broadOnGoal)}）`,
      );
      assertEq(
        broadConation?.adoption_rate,
        0,
        `拒收侧的主动采纳率必须是 0（分子为 0 而分母非空——这一列因此读得出「想过但没做成」；实际: ${JSON.stringify(broadConation)}）`,
      );
    } finally {
      cli.stop();
      llm.stop();
      cleanupHomedir(hd);
      // 收尾必须等子进程真的退干净（与 t28/t34 同一约定：Windows 上带活子进程退出会
      // 撞 libuv 断言，表现为「断言全过、退出码 0xC0000409」）。
      await waitFor(() => !process.getActiveResourcesInfo().includes('ProcessWrap'), {
        what: '长驻 CLI / mock-llm 子进程退出',
      });
    }
  },
);
