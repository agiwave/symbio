import './_selfrun.mjs';
// T90 主动开口是一条**插件能力**：摘掉 `heartbeat` 的装配行（插件目录 `PLUGIN.yml` 的
// `plugin_enabled: false`）之后，这条能力在系统里不该留下任何痕迹，而系统照常运行。
//
// ## 本用例钉的是「插件能承载能力」不是假想
//
// 主动开口是三个代表能力里唯一今天什么都不缺的：`heartbeat` 已是独立 crate，扫描循环、
// 空闲判定、收件箱写入全在包内，`loop` / `agent` 都不认识它。它的价值不是「再搬一次」，
// 而是把拆分模板冻下来——**一条能力摘掉之后，四件事同时成立**：
//
// | 要证的事 | 唯一能看见它的地方 |
// |---|---|
// | 资源面没有它 | 首次模型请求的系统提示词资源树：启用侧有 `heartbeat/config`，停用侧没有；两侧都没有专用 `heartbeat` 工具 |
// | 不再产生主动事实 | 停用侧一个完整触发窗内，转写里不出现那条提示词（LLM 侧也没收到过） |
// | 系统完整运行 | 停用侧照常跑完普通轮次，窗口之后还能再跑一轮（不是在等一个坏掉的系统） |
// | 触发确实到过点 | 同窗的启用侧真的把提示词落进了转写——否则「停用侧没有」可能只是还没到点 |
//
// ## 为什么两侧必须**同时**跑、同一个智能体 id
//
// 调度器的相位由智能体 id 的确定性哈希决定（`phase_ms`，0–30s），tick 是 15s。两个智能体
// 各用各的 id 时，「停用侧没触发」与「停用侧的相位恰好还没到」在读数上无法区分。
// 同一 id + 同时起步 ⇒ 两侧的到点时刻相同 ⇒ 一侧触发过之后，另一侧的窗口必然已经过去。
// 停用侧因此不需要猜一个超时，而是等「启用侧实测的触发时刻 + 一个 tick」。
//
// ## 停用走的是插件目录，不是源码
//
// `plugin_enabled` 是 `.symbio/<插件>/PLUGIN.yml` 上的运行期装配位（与本仓
// `plugin_manager` 的停用同一条路）。用例只翻这一个键，装配侧没有任何分支。
import {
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
import { agentAdr, modelAdr, trimAddr } from '../helpers.mjs';

/**
 * 两侧同用一个智能体 id：相位（抖动）因此相同，触发时刻才可对照。
 *
 * ## 结尾那个 `-2` 不是笔误
 *
 * 到点时刻 = `interval_seconds` + `phase_ms(id)` 第一次被 15s tick 扫到的那个格点
 * （`heartbeat/scheduler.rs`），而 `phase_ms` 是 id 的**确定性哈希**（0–30s）。
 * `-2` 这个后缀让相位落在 0ms ⇒ 首个 tick（启动后 15s）就触发；不带后缀的 id
 * 相位是 22s ⇒ 要等到第二个 tick（30s），整例凭空多 15s。
 *
 * 代价：换工具链后 `DefaultHasher` 的实现若变，相位跟着变，本例会回落成多等一两个
 * tick。**那时它仍然绿，只是慢 15–30s**（`FIRE_TIMEOUT_MS` 兜底），不会假红——
 * 所以这是一次无害的提速，不是一条新的判据。想换 id 前先用
 * `heartbeat::scheduler::phase_ms` 算一遍相位。
 */
const AID = 'e2e-t90-heartbeat-2';

/** 普通一轮的用户发言：证明系统在能力缺席时照常工作。 */
const MSG = '开始工作（T90）';
const MSG_AGAIN = '继续（T90）';

/** 心跳提示词：它作为 user 消息落进转写，就是「主动开口发生过」的唯一读数。 */
const PROMPT = '自主推进（T90）';

/** 心跳间隔取 1s：到点只由 tick（15s）与相位（≤30s）决定，不再叠一个长间隔。 */
const INTERVAL = 1;

/**
 * 停用侧断言前等的毫秒数：只够吸收「两侧启动 / 回合结束」的百毫秒级偏差。
 *
 * 不是调度器的扫描周期（`heartbeat/scheduler.rs::TICK_SECS` = 15s）——理由见调用点的
 * 长注释：两侧同 id ⇒ 同相位 ⇒ 到点条件落在同一个格点上。
 */
const FIRE_SETTLE_MS = 3_000;

/**
 * 启用侧等触发的上限。
 *
 * 注入后（tick 1s / jitter 2s）到点时刻 = interval + 相位 + 首个 tick ≈ 4s，
 * 90s 仍是保守兜底；**不注入时**（出厂 15s tick + 30s 相位）同一上限也够——
 * 旋钮只改等待尺度，不改判据，超时线不必跟着旋钮变。
 */
const FIRE_TIMEOUT_MS = 90_000;

const gatewayConfig = (port) => ({
  inbound_enabled: true,
  inbound_protocol: 'http',
  inbound_bind: '127.0.0.1',
  inbound_port: port,
  inbound_token: '',
  inbound_readonly: false,
});

/**
 * 起一侧：自己的 mock LLM、homedir、长驻 CLI。
 *
 * `heartbeatEnabled: false` 只写一个键——`heartbeat/PLUGIN.yml` 的 `plugin_enabled`。
 */
async function bootSide(label, { heartbeatEnabled }) {
  const llm = await new MockLlm([{ id: 'rest', content: '收到。' }]).start();
  const gatewayPort = nextPort();
  const hd = makeHomedir({
    providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
    pluginConfigs: {
      gateway: gatewayConfig(gatewayPort),
      ...dialogFaceOff(),
      // heartbeat 是可选插件（不再默认装配）：两侧都要显式建目录，启用侧空配置即
      // 默认启用，停用侧翻 `plugin_enabled: false`——测的正是这一个键的差别。
      heartbeat: heartbeatEnabled ? {} : { plugin_enabled: false },
    },
  });
  const cli = startLongLivedCli({
    homedir: hd.homedir,
    workdir: hd.workdir,
    // 中立智能体 id：REPL 自己那一轮的 `updated_at` 会抹掉被测智能体的空闲基线。
    agentAdr: agentAdr(`e2e-t90-live-${label}`),
    modelAdr: modelAdr(PROVIDER_ID),
    gatewayPort,
    // 调度节奏注入：tick 15s→1s、抖动 30s→2s、间隔下限 10s→1s。判据不变（启用侧
    // 到点触发、停用侧一个触发窗内不产生提示词事实），变的只是「等一个 tick」的尺度。
    // 本用例的心跳配置走建智能体 metadata 直写（不经资源校验），但下限注入与 t36
    // 同口径，避免两条用例对同一旋钮各拿一套语义。见 `scheduler.rs` 的
    // `TICK_OVERRIDE_SECS` / `MIN_INTERVAL_OVERRIDE_SECS` 注记。
    env: {
      SYMBIO_HEARTBEAT_TICK_SECS: '1',
      SYMBIO_HEARTBEAT_JITTER_SECS: '2',
      SYMBIO_HEARTBEAT_MIN_INTERVAL_SECS: '1',
    },
  });

  const root = async () => {
    const resp = await cli.actionInvoke('', 'vdfs.read', { parts: ['node'] });
    const path = resp.body?.data?.path;
    assert(typeof path === 'string' && path.length > 0, 'vdfs/root 应返回根地址');
    return trimAddr(path);
  };

  const requestOfTurn = async (marker) => {
    const reqs = await llm.requests();
    for (const r of reqs) {
      const users = (r.body.messages ?? []).filter((m) => m.role === 'user');
      if (String(users.at(-1)?.content ?? '').includes(marker)) return r;
    }
    return null;
  };

  const side = {
    label,
    llm,
    cli,
    hd,
    /** 建智能体时就带上心跳配置：停用侧也**有**这份数据，缺的是执行它的插件。 */
    async createAgent() {
      const addr = `${await root()}/agent/${AID}`;
      const created = await cli.actionInvoke(
        addr,
        'vdfs.write',
        { content: { create: true, text: JSON.stringify({
          metadata: {
            workdir: hd.workdir,
            mode: 'auto',
            risk_level: 'medium',
            heartbeat: {
              enabled: true,
              interval_seconds: INTERVAL,
              prompt: PROMPT,
              include_history: true,
            },
          },
        }) } });
      assertEq(created.status, 200, `创建智能体（${JSON.stringify(created.body)?.slice(0, 300)}）`);
      return addr;
    },
    async say(addr, text) {
      const w = await cli.actionInvoke(addr, 'message.post', { text });
      assertEq(w.status, 200, `写收件箱（${JSON.stringify(w.body)?.slice(0, 300)}）`);
    },
    /** 转写里的 user 发言正文（读出口 = 前端加载历史同一出口）。 */
    async userTexts() {
      const msgs = (await readAgentMessages(cli, AID)) ?? [];
      return msgs.filter((m) => msgRoleOf(m) === 'user').map((m) => String(m.content ?? ''));
    },
    async assistantCount() {
      const msgs = (await readAgentMessages(cli, AID)) ?? [];
      return msgs.filter((m) => msgRoleOf(m) === 'assistant').length;
    },
    /** 最后一次 user 消息是 `marker` 的那次请求里的工具名（工具面读数）。 */
    async toolsOfTurn(marker) {
      const r = await requestOfTurn(marker);
      return r ? (r.body.tools ?? []).map((t) => t.function?.name).filter(Boolean) : null;
    },
    /** 最后一次 user 消息是 `marker` 的那次请求里的系统提示词（资源树读数）。 */
    async systemOfTurn(marker) {
      const r = await requestOfTurn(marker);
      if (!r) return null;
      return (r.body.messages ?? [])
        .filter((m) => m.role === 'system')
        .map((m) => (typeof m.content === 'string'
          ? m.content
          : Array.isArray(m.content)
            ? m.content.map((p) => p.text ?? '').join('')
            : ''))
        .join('\n');
    },
    stop() {
      cli.stop();
      llm.stop();
    },
  };
  return side;
}

/** 超时现场：两侧各自的转写、请求数、stderr 尾部——三种「没触发」长得一样。 */
async function diagnose(enabled, disabled) {
  const rows = [];
  for (const s of [enabled, disabled]) {
    const texts = await s.userTexts().catch((e) => `读取失败: ${e?.message ?? e}`);
    const reqs = await s.llm.requests().then((r) => r.length).catch(() => -1);
    const hbLines =
      s.cli.out.stderr
        .split(/\r?\n/)
        .filter((l) => /Heartbeat/i.test(l))
        .slice(-4)
        .join('\n') || '（无 Heartbeat 行）';
    rows.push(
      `  ${s.label}｜user 发言=${JSON.stringify(texts)}｜LLM 请求=${reqs}`,
      `  ${s.label} stderr（含 Heartbeat 的末 4 条）：`,
      hbLines,
      `  ${s.label} stderr 末 10 行：`,
      s.cli.out.stderr.split(/\r?\n/).slice(-10).join('\n') || '（空）',
    );
  }
  return ['', '--- T90 现场 ---', ...rows].join('\n');
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export default defineCase(
  'T90 主动开口是插件能力：停用 heartbeat 后资源地址消失、一个触发窗内不产生提示词事实，系统完整运行',
  async () => {
    // 两侧互不依赖，一起起：串行起会把「两个 mock + 两个 CLI」的启动时间相加，而它们
    // 本来可以重叠（`nextPort()` 是同步游标，两边的号段照样分开）。
    const [enabled, disabled] = await Promise.all([
      bootSide('on', { heartbeatEnabled: true }),
      bootSide('off', { heartbeatEnabled: false }),
    ]);
    try {
      await Promise.all([
        enabled.cli.waitGatewayReady(20_000, 'T90 启用侧'),
        disabled.cli.waitGatewayReady(20_000, 'T90 停用侧'),
      ]);

      // ── 建智能体（两侧都带同一份心跳配置），各跑一轮普通对话 ─────────────
      const addrOn = await enabled.createAgent();
      const addrOff = await disabled.createAgent();
      await Promise.all([enabled.say(addrOn, MSG), disabled.say(addrOff, MSG)]);

      // 普通轮真的跑完：两侧转写里各有一条 assistant 回复。
      for (const s of [enabled, disabled]) {
        await waitFor(async () => (await s.assistantCount()) >= 1, {
          what: `${s.label} 的普通轮跑完`,
          timeoutMs: 30_000,
        });
      }

      // ── 资源面：这是「能力在不在」最直接的一条读数 ─────────────────────
      const onTools = await enabled.toolsOfTurn(MSG);
      const offTools = await disabled.toolsOfTurn(MSG);
      assert(onTools !== null, '启用侧应留下普通轮的请求记录（工具面读数）');
      assert(offTools !== null, '停用侧应留下普通轮的请求记录（工具面读数）');
      assert(
        !onTools.includes('heartbeat') && !offTools.includes('heartbeat'),
        `心跳配置不再有专用工具，两侧工具面都不该含 heartbeat（实际: ${onTools.join(',')} / ${offTools.join(',')}）`,
      );
      const onSys = await enabled.systemOfTurn(MSG);
      const offSys = await disabled.systemOfTurn(MSG);
      assert(onSys !== null, '启用侧应留下普通轮的系统提示词记录（资源树读数）');
      assert(offSys !== null, '停用侧应留下普通轮的系统提示词记录（资源树读数）');
      assert(
        onSys.includes('heartbeat/config'),
        `启用 heartbeat 时资源树应含 heartbeat/config 地址（实际: ${onSys.slice(0, 600)}）`,
      );
      assert(
        !offSys.includes('heartbeat/config'),
        `停用 heartbeat 后资源树不该含 heartbeat/config 地址（实际: ${offSys.slice(0, 600)}）`,
      );
      // 负面读数要有下限：工具面整体变空会让「不含」白绿，而那意味着别的插件也丢了。
      assert(offTools.length > 0 && onTools.length > 0, '停用 heartbeat 只该拿掉它自己的资源，其余插件的能力应仍在');

      // ── 启用侧：等到心跳真的落进转写（「到点」的实测时刻）──────────────
      try {
        await waitFor(async () => (await enabled.userTexts()).some((t) => t.includes(PROMPT)), {
          what: '启用侧的心跳提示词落进转写（到点触发）',
          timeoutMs: FIRE_TIMEOUT_MS,
        });
      } catch (e) {
        throw new Error(`${e.message}${await diagnose(enabled, disabled)}`);
      }
      const firedAt = Date.now();

      // ── 停用侧：确认那一格点真的被扫过之后，再断言什么都没有 ─────────────
      //
      // 判据链：两侧同 id ⇒ **同相位** ⇒ 到点条件落在同一个格点上。启用侧在
      // `firedAt` 触发，就已经证明停用侧那一格点的到点条件同样成立；剩下要确认的只有
      // 「它的扫描确实发生在这个格点之后」。
      //
      // 所以要跨过的偏差只有**两侧启动与回合结束的差**（都来自同一条 `Promise.all`，
      // 实测 100ms 量级），而不是一个 tick：到点条件的余量是
      // `idle(≈10s) − (INTERVAL + phase)(≈1s) ≈ 9s`，比那点偏差大两个数量级。
      //
      // 这里原先是 `sleep(firedAt - startedAt) + 5s`——那段时间在 `firedAt` **之前**
      // 就已经流过了，从 `firedAt` 起再睡一遍等于把同一扇窗等两次（实测多睡 26s），
      // 多证明的东西是零。
      //
      // ⚠️ 这条余量的前提是 `INTERVAL` 远小于 tick（本用例取 1s vs 15s）。把间隔调大到
      // 接近 tick 时，「同一个格点」的余量就没了，那时必须退回「跨一个扫描周期」那种保守下界。
      await sleep(FIRE_SETTLE_MS);

      const offTexts = await disabled.userTexts();
      assert(
        !offTexts.some((t) => t.includes(PROMPT)),
        `停用 heartbeat 后一个完整触发窗内不得产生提示词事实（实际 user 发言: ${JSON.stringify(offTexts)}）`,
      );
      // 第二个读数口：LLM 侧也从没收到过那条提示词——转写没写不等于没发出去。
      const offSawPrompt = (await disabled.llm.requests()).some((r) =>
        JSON.stringify(r.body.messages ?? []).includes(PROMPT),
      );
      assert(!offSawPrompt, '停用 heartbeat 后模型侧也不该收到提示词（转写与请求两处都要空）');

      // ── 系统完整运行：窗口之后停用侧还能照常跑一轮 ─────────────────────
      const before = await disabled.assistantCount();
      await disabled.say(addrOff, MSG_AGAIN);
      await waitFor(async () => (await disabled.assistantCount()) > before, {
        what: '停用侧在触发窗之后仍能跑完一轮普通对话（系统完整运行）',
        timeoutMs: 30_000,
      });
      assertEq(disabled.cli.proc.exitCode, null, '停用侧进程在整条用例里应始终在跑（不是崩溃后被判绿）');

      // ── 反向对照：停用侧确实**有**心跳数据，缺的是执行它的插件 ─────────
      //
      // 上面三条读数合起来排除了「没配置所以没触发」：配置在、插件不在 ⇒ 能力不在。
      const stat = await disabled.cli.actionInvoke(addrOff, 'vdfs.read', { parts: ['node'] });
      const hb = stat.body?.data?.node?.metadata?.heartbeat;
      assertEq(stat.status, 200, `vdfs.read 自述面应受理（${JSON.stringify(stat.body)?.slice(0, 200)}）`);
      assertEq(hb?.prompt, PROMPT, '停用侧智能体里的心跳配置必须在（缺的只是执行它的插件）');
      assertEq(hb?.enabled, true, '停用侧的心跳配置必须是启用态（否则「没触发」另有原因）');
    } finally {
      enabled.stop();
      disabled.stop();
      cleanupHomedir(enabled.hd);
      cleanupHomedir(disabled.hd);
      // 收尾等子进程退干净（Windows 上带活子进程退出会撞 libuv 断言）。
      await waitFor(() => !process.getActiveResourcesInfo().includes('ProcessWrap'), {
        what: '长驻 CLI / mock-llm 子进程退出',
      });
    }
  },
);
