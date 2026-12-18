// e2e 基座：临时 homedir 夹具、Mock LLM/MCP 进程编排、CLI 运行、智能体落盘读取。
//
// 设计：
// - CLI 与后端是**进程内直连**（apps/cli/src/client.rs），单进程即可跑完整链路
//   （路由 → agent 插件 → model 插件 → HTTP → mock LLM；工具 → mcp 插件 → stdio → mock MCP）。
// - mock 与 CLI 全部走真实边界：HTTP（SSE）、stdio（JSON-RPC）、磁盘（homedir）。
// - 每个用例独立的临时 homedir + 独立 mock 实例，互不串扰。

import { spawn } from 'node:child_process';
import net from 'node:net';
import { mkdtempSync, writeFileSync, mkdirSync, readFileSync, readdirSync, statSync, existsSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cliBinaryPath, ensureCliBinary } from '../scripts/cli-binary.mjs';
// gateway WS 的客户端：复用共享前端依赖（packages/ui 已装 `ws`，不为测试再引一份）
import WebSocket from '../packages/ui/node_modules/ws/index.js';

const HERE = dirname(fileURLToPath(import.meta.url));
export const E2E_ROOT = resolve(HERE, '..');

// ---------- 被测二进制：总是最新的那一份 ----------
//
// 路径解析与**新鲜度判定**都在 `scripts/cli-binary.mjs`（与门禁同一个真相）。
//
// 这里曾经是「两个候选路径取第一个存在的」，于是本机那份过期 exe 被一直用下去：
// e2e 断言失败的方式与眼前的源码**直接矛盾**（源码里明明有的字段，运行时是
// undefined），排查方向被带偏到源码上。现在判据是**内容指纹**——产物是否对应当前
// 源码；对不上就重建，绝不静默使用。
//
// `E2E_CLI_EXE` 仍然优先：它是「我要用这一份」的显式声明，故意绕过新鲜度判定
// （外部二进制无法用本仓源码指纹衡量）。用它会失去这层保护，属知情选择。
let resolvedExe = process.env.E2E_CLI_EXE || null;
let ensured = false;

/** 当前被测二进制路径；首次调用时确保它对应当前源码（必要时重建）。 */
export function cliExe() {
  if (resolvedExe) return resolvedExe;
  if (!ensured) {
    // 只在真正要起进程时才付这个成本；指纹一致时这里不启动 cargo。
    ensureCliBinary(E2E_ROOT, { log: (m) => process.stderr.write(`[cli-binary] ${m}\n`) });
    ensured = true;
  }
  resolvedExe = cliBinaryPath(E2E_ROOT);
  return resolvedExe;
}

export const MOCK_LLM = join(HERE, 'mock-llm.mjs');
export const MOCK_MCP = join(HERE, 'mock-mcp.mjs');
export const MOCK_HTTP = join(HERE, 'mock-http.mjs');

// ---------- 端口分配 ----------
/**
 * 端口游标。基址可由 `E2E_PORT_BASE` 覆盖——门禁**并发**跑用例时
 * （`58-e2e.mjs`）按用例序号注入 `18080 + i*100`，使各用例子进程落在互不
 * 重叠的号段上（每段 100 个，够一个用例的 gateway + mock LLM + mock MCP 用）。
 *
 * 为什么不用「按 pid 派生」：并发跑的进程数（40+）与可用槽位同量级，`pid % N`
 * 的碰撞概率按生日问题算很高，而端口一撞用例就红——**确定性分段**（由调用方
 * 给序号）没有这个问题。
 *
 * 不设 `E2E_PORT_BASE` 时退回 18080：`node e2e/cases/tNN.mjs` 单独跑、或
 * `run-tests.mjs` 串行跑，都只有一个进程在用这段，安全。
 */
let portCursor = Number(process.env.E2E_PORT_BASE) || 18080;

/** 探测出 bind 不掉的端口（被占 / TIME_WAIT）；`nextPort()` 跳过它们。 */
const blockedPorts = new Set();

export function nextPort() {
  let p;
  do {
    p = ++portCursor;
  } while (blockedPorts.has(p));
  return p;
}

/**
 * ## 为什么确定性分段还需要可用性探测（2026-11-16）
 *
 * 分段防的是「用例**之间**互撞」，防不了「用例**和自己的上一轮**相撞」：分配是
 * 确定性的，同一用例每一轮都绑同一批端口，而上一轮的连接在 Windows 上以
 * TIME_WAIT 滞留 60s+，不设 `SO_REUSEADDR` 的 bind 撞上它就是 `WSAEADDRINUSE`
 * （os error 10048）。实测症状：单跑必绿、**连续复跑必随机红一条**——t13 的
 * gateway 起不来等超时，t25 / t4 各红一轮，四轮门禁红四条互不相同的用例而单跑
 * 逐条秒绿。抖动源不在用例，在**复跑节奏**。
 *
 * 对策：自执行模式在用例体求值之前探测本段全部端口，bind 不掉的标进黑名单。
 * 探测是纯监听 socket（无连接即关），自己不制造 TIME_WAIT；探过的端口随后被
 * 真实服务 bind 不会二撞。每段 100 口并发探测是毫秒级，成本可忽略。
 */
function probePort(port) {
  return new Promise((resolve) => {
    const srv = net.createServer();
    srv.once('error', () => resolve(false));
    srv.once('listening', () => srv.close(() => resolve(true)));
    srv.listen(port, '127.0.0.1');
  });
}

/** 探测 `[from, from + count)` 并把不可用的端口标进黑名单，返回黑名单大小。 */
export async function blockUnusablePorts(from = Number(process.env.E2E_PORT_BASE) || 18080, count = 100) {
  const usable = await Promise.all(Array.from({ length: count }, (_, i) => probePort(from + i)));
  usable.forEach((ok, i) => {
    if (!ok) blockedPorts.add(from + i);
  });
  return blockedPorts.size;
}

// 顶层 await：用例体（含**模块顶层**的 `nextPort()` 调用，如 t104 / t95）必须在本段
// 探测完成之后才求值——晚一步，顶层拿到的就是黑名单里的坏口。
if (process.env.E2E_CASE_SELF === '1') {
  await blockUnusablePorts();
}

// ---------- 等待口径与静止检测 ----------
/**
 * 单次等待与整例上限**统一 120s**（mock 与真 provider 同档：不设分档、不设 override）。
 * 调用点声明更小的值仍然生效。
 *
 * 快速失败靠的**不是**调小这个上限，而是下面的静止检测：观察到「不可能成功」的
 * 第一时刻就判失败，120s 只是最后一根绳子。
 */
export const HARD_MAX_MS = 120_000;

/**
 * 静止阈值：等待中的进程仍然存活，但连续这么久**没有任何可观察进展** ⇒ 立刻判失败。
 *
 * 为什么是 3 秒：一次正常轮里，事实（`request` / `sent` / `response` / `failed` /
 * `tool.*`）、子进程活动、stdout/stderr 至少会各出现其一，间隔都在百毫秒级；3 秒
 * 足够覆盖落盘轮询与进程启动的抖动，又远小于任何一条用例的整例上限。
 *
 * 判据（**不许在用例里悄悄调大**）：如果静默超过 3 秒是合法的，说明环该发的事实
 * 没发——租约、重试、`sent` 都应该是事实。静默不该是正常态。若哪条用例确实需要
 * 合法静默，单独报，由裁定决定，而不是在用例里放宽这个常量。
 */
export const STALL_MS = 3_000;
const CASE_T0 = Date.now();
let waitSeq = 0;

/** 把调用点声明的等待上限收敛到统一上限（不区分 profile）。 */
export function profileWait(ms) {
  return Math.min(ms, HARD_MAX_MS);
}

/** 这一次等待还能用多久（受整例上限约束）。 */
function remainingBudget() {
  return Math.max(0, HARD_MAX_MS - (Date.now() - CASE_T0));
}

/** 超时文案的公共尾巴：把「等的是什么、第几步、等了多久、轮询几次」摊开。 */
function waitDetail(seq, waited, polls, limit, what) {
  return `等「${what}」；第 ${seq} 次等待；已等 ${waited}ms；轮询 ${polls} 次；单次上限 ${limit}ms；整例上限 ${HARD_MAX_MS}ms`;
}

// ---------- 观察点：WAL 里的新事实 ----------
/** homedir 下的全部 `*.wal`（主智能体 / 子智能体 / 归档，最深 4 层）。 */
function walFiles(dir, depth = 4, out = []) {
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return out;
  }
  for (const e of entries) {
    const p = join(dir, e.name);
    if (e.isDirectory()) {
      if (depth > 0) walFiles(p, depth - 1, out);
    } else if (e.name.endsWith('.wal')) out.push(p);
  }
  return out;
}

/**
 * 进展快照：全部 WAL 的 `(路径, mtime, 大小)` 拼接 + 最新那条事实（`kind` / 键 / 时间戳）。
 *
 * 判「有没有进展」只看环自己写下的读数，不看进程自述：最后一条事实停在哪，
 * 正是失败文案必须回答的问题。
 */
function walProgress(root) {
  const files = walFiles(root).sort();
  const sig = [];
  let fact = null;
  let newest = -1;
  // 未还之债：有 `request` 而尚无同 key 的 `response` / `failed` ⇒ 环在等远端回答
  // （重试退避也算）。此时没有新行是**预期**，不是静止。
  const pending = new Set();
  for (const f of files) {
    let st;
    try {
      st = statSync(f);
    } catch {
      continue;
    }
    sig.push(`${f}:${Math.trunc(st.mtimeMs)}:${st.size}`);
    for (const line of readFileSyncSafe(f).split('\n')) {
      if (
        !line.includes('"kind":"request"') &&
        !line.includes('"kind":"response"') &&
        !line.includes('"kind":"failed"')
      ) {
        continue;
      }
      let e;
      try {
        e = JSON.parse(line);
      } catch {
        continue;
      }
      if (e.kind === 'request') pending.add(String(e.key ?? ''));
      else pending.delete(String(e.key ?? ''));
    }
    if (st.mtimeMs > newest) {
      newest = st.mtimeMs;
      const last = readFileSyncSafe(f).split('\n').filter(Boolean).pop();
      try {
        const e = JSON.parse(last);
        fact = {
          kind: e.kind ?? '?',
          // `event_id` 兜底：response / chat.assistant.final 这类事实的载荷里没有
          // `id`/`port`/`attempt`，只报 `key=?` 等于把「停在哪条事实」说丢了。
          key: String(e.id ?? e.key ?? e.port ?? e.attempt ?? e.event_id ?? '?'),
          ts: e.ts ?? e.at_ms ?? e.atMs ?? '?',
        };
      } catch {
        fact = { kind: '?', key: '?', ts: '?' };
      }
    }
  }
  return { sig: sig.join('|'), fact, pending: pending.size > 0 };
}

/** 静止失败文案：最后观察到的事实（kind + 键）、时间戳、已静止毫秒、当时在等什么。 */
function stallDetail(w) {
  const f = w.fact
    ? `最后观察到的事实 kind=${w.fact.kind} key=${w.fact.key} ts=${w.fact.ts}`
    : '最后观察到的事实 无（WAL 里没有一条可读事实）';
  return `${f}；已静止 ${Date.now() - w.lastProgress}ms；当时在等「${w.what}」`;
}

/** 当前存活的一次性 CLI 的观察器（`waitFor` 也读它判静止）。 */
let cliWatch = null;

function newWatch(what) {
  const w = { what, alive: true, lastProgress: Date.now(), fact: null };
  cliWatch = w;
  return w;
}

// ---------- 进程等待辅助 ----------
function waitFor(fn, { timeoutMs = 15_000, what = 'condition' } = {}) {
  const seq = ++waitSeq;
  const limit = Math.min(profileWait(timeoutMs), remainingBudget());
  const started = Date.now();
  const deadline = started + limit;
  let polls = 0;
  return new Promise((res, rej) => {
    const tick = async () => {
      polls++;
      try {
        if (await fn()) return res();
      } catch {
        /* 重试 */
      }
      if (cliWatch?.alive && !cliWatch.pending && Date.now() - cliWatch.lastProgress > STALL_MS) {
        return rej(
          new Error(
            `等待「${what}」静止超时（进程仍在运行但 ${STALL_MS}ms 无任何进展；${stallDetail(cliWatch)}；` +
              `${waitDetail(seq, Date.now() - started, polls, limit, what)}）`,
          ),
        );
      }
      if (Date.now() > deadline) {
        return rej(new Error(`等待「${what}」超时（${waitDetail(seq, Date.now() - started, polls, limit, what)}）`));
      }
      setTimeout(tick, 100);
    };
    void tick();
  });
}
export { waitFor };

async function fetchJson(url, opts = {}) {
  const r = await fetch(url, opts);
  return { status: r.status, body: await r.json().catch(() => null) };
}

// ---------- Mock LLM 进程 ----------
export class MockLlm {
  constructor(
    scenarios,
    { port = nextPort(), name = 'mock', rateLimit = null, usageFromRequest = false } = {},
  ) {
    this.port = port;
    this.name = name;
    this.base = `http://127.0.0.1:${port}`;
    this.scenarioPath = join(mkdtempSync(join(tmpdir(), 'symbio-e2e-llm-')), 'scenarios.json');
    // `rateLimit` 是 plan 级 429 限流语义（账号级配额，见 mock-llm.mjs 文件头），
    // 黑盒：只关心「真 provider 会限流」，不关心被测系统怎么改。
    // `usageFromRequest` 同样在 plan 级：打开后用量按请求体估算（水位会随智能体变长而
    // 涨落，而不是恒报 64）。缺省关闭，既存用例的水位口径不变。
    this.plan = {
      scenarios: scenarios ?? [],
      fallback: null,
      ...(rateLimit ? { rateLimit } : {}),
      ...(usageFromRequest ? { usageFromRequest: true } : {}),
    };
    writeFileSync(this.scenarioPath, JSON.stringify(this.plan));
    this.proc = null;
  }

  async start() {
    this.proc = spawn(process.execPath, [MOCK_LLM, '--port', String(this.port), '--scenarios', this.scenarioPath], {
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    this.proc.stderr.on('data', (d) => process.env.E2E_DEBUG && process.stderr.write(`[mock-llm:${this.name}] ${d}`));
    await waitFor(async () => {
      const r = await fetch(`${this.base}/_health`);
      return r.ok;
    }, { what: `mock-llm(${this.name}) 启动` });
    return this;
  }

  async requests() {
    const { body } = await fetchJson(`${this.base}/_requests`);
    return body?.requests ?? [];
  }

  async reset() {
    await fetchJson(`${this.base}/_reset`, { method: 'POST' });
  }

  /**
   * 运行中换场景表（`POST /_plan`）——用例用它表达**服务恢复了**：坏的那段时间
   * 用静态 `status` 注入，恢复时刻换成正常应答场景。
   *
   * 为什么不用 `failTimes` 的名额来定"什么时候好"：名额按**请求体指纹**消耗，而
   * 相邻两次自动压缩很可能压的是同一段前缀（切分点只在 User 边界落刀，边界每
   * 若干轮才前移一次）⇒ 两次压缩共用一个指纹、只烧一个名额。于是"第 N 次逻辑
   * 请求起正常"这条编排在跨轮重发时**对不上次数**（T18 的熔断/重试判据曾因此飘）。
   */
  async setPlan(scenarios, fallback = null) {
    const { status, body } = await fetchJson(`${this.base}/_plan`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ scenarios, fallback }),
    });
    assert(status === 200, `mock-llm /_plan 应受理（${status}：${JSON.stringify(body)?.slice(0, 200)}）`);
    this.plan = { scenarios, fallback };
    return body;
  }

  stop() {
    this.proc?.kill();
  }
}

// ---------- Mock HTTP 端点（web 外取工具的本地靶子） ----------
/**
 * 起一个本地 HTTP 服务当 `vdfs_read` URL 分支 / `web_search` 的靶子。
 *
 * ## 为什么需要它（而不是打真外网）
 *
 * 真外网在 CI 上不存在，且内容会变、对方会限流——那三类失败都**不在被测系统里**，
 * 却会被记成产品缺陷。本地靶子把「网络」换成确定性读数：状态码、`content-type`、
 * 正文，以及 `requests()` 里的**请求留痕**（回答「请求真的发出去了没有」）。
 *
 * ## `marker` 每次随机
 *
 * 与 `t64` 同一条思路：标记只在靶子上，模型侧无从得知 ⇒ 「结果里出现它」就是
 * 「真的取到了」。用例断言里的标记就是这里生成的那一个（构造时可显式指定）。
 *
 * @param port   监听端口（默认从 `nextPort()` 取，与 mock-llm 同一套分段）
 * @param slowMs `/slow` 的延迟毫秒数（配 `web_timeout` 逼超时）
 * @param marker 正文里的随机标记；不传则本进程生成
 */
export class MockHttp {
  constructor({ port = nextPort(), slowMs = 3000, marker = null } = {}) {
    this.port = port;
    this.base = `http://127.0.0.1:${port}`;
    this.marker = marker ?? `MOCKHTTP_${Math.random().toString(36).slice(2, 10).toUpperCase()}`;
    this.slowMs = slowMs;
    this.proc = null;
  }

  /** 靶子上的绝对 URL（用例里拼 `mock.url('/page')`）。 */
  url(path) {
    return `${this.base}${path}`;
  }

  async start() {
    this.proc = spawn(
      process.execPath,
      [MOCK_HTTP, '--port', String(this.port), '--slow-ms', String(this.slowMs), '--marker', this.marker],
      { stdio: ['ignore', 'pipe', 'pipe'] },
    );
    this.proc.stderr.on('data', (d) => process.env.E2E_DEBUG && process.stderr.write(`[mock-http] ${d}`));
    await waitFor(async () => {
      const r = await fetch(`${this.base}/_health`);
      return r.ok;
    }, { what: 'mock-http 启动' });
    return this;
  }

  /** 靶子收到过的请求（方法 / 路径 / 正文）。判「请求有没有真的发出去」用。 */
  async requests() {
    const { body } = await fetchJson(`${this.base}/_requests`);
    return body?.requests ?? [];
  }

  stop() {
    this.proc?.kill();
  }
}

// ---------- 临时 homedir 夹具 ----------

/**
 * 「对话面整体关闭」的 agent 配置片段——**空片段**。
 *
 * ## 为什么需要它
 *
 * 对话面（`classify` 判决 + `compose` 措辞 + `progress` 汇报）已整体移除：
 * 判决与措辞不再产任何 LLM 往返，也没有根级对话面文本落库。因此这个片段
 * 不再需要关任何开关——它保留是因为用例仍以 `dialogFaceOff()` 表达「本用例
 * 与对话面无关」这个**意图**，注入点不随开关的归属变化而改。
 *
 * ## 用法
 *
 * `pluginConfigs: { ...dialogFaceOff() }`；要在某个插件上再加键，传第二层：
 * `dialogFaceOff({ agent: { context_messages: 0 } })`。
 */
export const DIALOG_FACE_OFF = Object.freeze({});

/**
 * 把 `DIALOG_FACE_OFF` 展开成 `pluginConfigs` 片段（按插件深合并 `extra`）。
 *
 * 加这一层而不是让用例自己拼 `PLUGIN.yml`：用例该改的是**注入点**，不是「对话面关掉」
 * 这个意图。
 */
export function dialogFaceOff(extra = {}) {
  const plugins = new Set([...Object.keys(DIALOG_FACE_OFF), ...Object.keys(extra)]);
  const out = {};
  for (const plugin of plugins) {
    out[plugin] = { ...(DIALOG_FACE_OFF[plugin] ?? {}), ...(extra[plugin] ?? {}) };
  }
  return out;
}

export function makeHomedir({ providers, mcpServers, agentConfig, pluginConfigs } = {}) {
  const homedir = mkdtempSync(join(tmpdir(), 'symbio-e2e-home-'));
  const workdir = join(homedir, 'work');
  mkdirSync(workdir, { recursive: true });

  // model provider：`<homedir>/model/<id>/provider.json`
  for (const p of providers ?? []) {
    const dir = join(homedir, 'model', p.id);
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, 'provider.json'), JSON.stringify(p.config));
  }

  // mcp server：`<homedir>/mcp/<name>/server.json`
  for (const s of mcpServers ?? []) {
    const dir = join(homedir, 'mcp', s.name);
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, 'server.json'), JSON.stringify(s.config));
  }

  // 插件配置：`<homedir>/<插件名>/PLUGIN.yml`（插件根 = 系统根本身，一层目录 = 一个插件）。
  // 身份键 `plugin_provider` 是装配方（composite）的加载判据，由这里自动补上；
  // 它是保留键，插件读配置时会被剥离，不影响业务键。
  for (const [plugin, config] of Object.entries(pluginConfigs ?? {})) {
    const dir = join(homedir, plugin);
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, 'PLUGIN.yml'), yamlStringify({ plugin_provider: plugin, ...config }));
  }

  return { homedir, workdir };
}

/** 简单 YAML 序列化：只支持扁平键值 / 嵌套对象两层 / 布尔数字字符串。 */
function yamlStringify(obj, indent = 0) {
  const pad = '  '.repeat(indent);
  return (
    Object.entries(obj)
      .map(([k, v]) => {
        if (v == null) return `${pad}${k}: null`;
        if (typeof v === 'object' && !Array.isArray(v)) {
          return `${pad}${k}:\n${yamlStringify(v, indent + 1)}`;
        }
        if (typeof v === 'string') {
          // 含特殊字符的字符串加引号，避免 YAML 语法歧义
          return /^[A-Za-z0-9_.:/-]+$/.test(v) ? `${pad}${k}: ${v}` : `${pad}${k}: "${v.replace(/"/g, '\\"')}"`;
        }
        return `${pad}${k}: ${v}`;
      })
      .join('\n') + '\n'
  );
}

/** 在已建好的 homedir 上追加一个 MCP server 条目（供引用 homedir 路径的 args 用）。 */
export function addMcpServer(hd, name, config) {
  const dir = join(hd.homedir, 'mcp', name);
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, 'server.json'), JSON.stringify(config));
}

export function cleanupHomedir(hd) {
  try {
    rmSync(hd.homedir, { recursive: true, force: true });
  } catch {
    /* Windows 句柄延迟，留给系统临时目录清理 */
  }
}

// ---------- CLI 运行器 ----------
/**
 * 跑一次非交互 CLI。
 * 返回 { code, stdout, stderr }；stdout = 模型正文，stderr = 进度/工具/错误。
 *
 * `env` 是**追加**给 CLI 的环境变量（如 `SYMBIO_ROUTE_LOG=1` 打开路由留痕），
 * 不是替换——被测系统仍然继承本进程环境。
 */
export async function runCli({ homedir, workdir, message, modelAdr = null, agentAdr = null, principalAdr = null, mode = 'auto', timeoutMs = 120_000, stdinText = null, env = null }) {
  const seq = ++waitSeq;
  const limit = Math.min(profileWait(timeoutMs), remainingBudget());
  const started = Date.now();
  // `cliExe()` 会保证拿到的是「对应当前源码」的那一份（指纹不符则先重建）。
  // 二进制仍然缺失要**当场说清楚**：否则表现为 `code = -1` + 空 stderr，
  // 与"CLI 崩了"无法区分，得翻源码才知道是路径写错了。
  const exe = cliExe();
  if (!existsSync(exe)) {
    throw new Error(
      `CLI 二进制不存在：${exe}\n` +
        `构建：node scripts/cli-binary.mjs（等价于仓库根 cargo build -p symbio-cli --release）；\n` +
        `或经 E2E_CLI_EXE 指向既有二进制（会绕过新鲜度判定）。`,
    )
  }
  const argv = [exe, '--homedir', homedir, '--workdir', workdir, '--mode', mode];
  if (message != null) argv.push('-m', message);
  if (modelAdr) argv.push('--model-adr', modelAdr);
  if (agentAdr) argv.push('--agent-adr', agentAdr);
  if (principalAdr) argv.push('--principal-adr', principalAdr);
  if (stdinText != null) argv.push('--repl'); // stdin 喂多轮时强制 REPL
  // REPL 喂几行 = REPL 循环会打几个提示符（每轮先打「你 ›」再读一行）+ 收尾前再打一个
  // （第 N+1 个提示符在等 EOF）。这是关闭时机的同步锚点，见下面 stdin 段的注释。
  const replLineCount = stdinText == null ? 0 : stdinText.split('\n').filter((l) => l.trim() !== '').length;
  const REPL_PROMPT = '你 ›';
  let stdinClosed = false;
  const closeStdinWhenIdle = () => {
    if (stdinClosed) return;
    const prompts = (stdout.match(new RegExp(REPL_PROMPT, 'g')) ?? []).length;
    // 第 N+1 个提示符出现 ⇒ 最后一轮已收口、正在读下一行：此刻关 stdin，EOF 才轮到它。
    if (prompts >= replLineCount + 1) {
      stdinClosed = true;
      try {
        child.stdin.end();
      } catch {
        /* 子进程已退出 */
      }
    }
  };

  const t0 = Date.now();
  const WHAT = 'CLI 完成本轮（模型调用 + 工具往返）';
  const watch = newWatch(WHAT);
  const child = spawn(exe, argv.slice(1), {
    env: { ...process.env, E2E_STDIO: '1', ...env },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  // stdin 的关闭时机是 REPL 多轮的**真实竞态**，不是风格问题。一次性模式（`-m`）不读
  // stdin，立刻关；REPL 模式先把整份输入写进管道但**不关**——`run_repl` 每轮先打
  // 「你 ›」再 `next_line()`，等第 N+1 个提示符出现（最后一轮收口、正等下一行）才关，
  // 让它读到 EOF 正常退出。旧写法 `end(stdinText)` 一次写入并立刻关：并发下 CLI 起跑
  // 慢（加载插件树常见 > 1s），EOF 会与数据一起排在管道里，REPL 起读时把整段输入
  // 连同 EOF 一次吞掉——实测形态是 stdout 只剩两个空 prompt、stderr 以「再见。」收尾，
  // 第二轮从没被问过（`t4-multi-turn` 并发 7 下的偶发红，单例与并发 2 都不复现）。
  // 提示符是「读下一行之前」的同步点，比任何 sleep 都准；关早了无害（数据已在管道里），
  // 关晚了由 3s 静止观察点兜底。
  if (stdinText == null) child.stdin.end('');
  else child.stdin.write(stdinText.endsWith('\n') ? stdinText : `${stdinText}\n`);

  let stdout = '';
  let stderr = '';
  let polls = 0;
  let lastSig = null;
  const tail = (s) => String(s ?? '').trim().split('\n').slice(-6).join('\n      ');

  const result = await new Promise((resolve, reject) => {
    let settled = false;
    let timer = null;
    const finish = (err, res) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      watch.alive = false;
      if (cliWatch === watch) cliWatch = null;
      if (err) {
        try {
          child.kill();
        } catch {
          /* 已退出 */
        }
        reject(err);
      } else resolve(res);
    };

    // 观察点 ①：stdout/stderr 新输出。观察点 ②：子进程存活（`close` 之前都算活着）。
    child.stdout.on('data', (d) => {
      stdout += d;
      watch.lastProgress = Date.now();
      closeStdinWhenIdle();
    });
    child.stderr.on('data', (d) => {
      stderr += d;
      watch.lastProgress = Date.now();
    });
    child.on('error', (e) => finish(new Error(`CLI 启动失败：${e.message}`)));
    child.on('close', (code) => finish(null, { code: code ?? -1, stdout, stderr, ms: Date.now() - t0 }));

    // 观察点 ③：WAL 有无新事实（mtime/size/末条事实三者任一变化都算进展）。
    const tick = () => {
      polls++;
      try {
        const p = walProgress(homedir);
        if (p.sig !== lastSig) {
          lastSig = p.sig;
          if (p.fact) watch.fact = p.fact;
          watch.pending = p.pending;
          watch.lastProgress = Date.now();
        }
      } catch {
        /* homedir 还没建好：下一轮再看 */
      }
      if (settled) return;
      const now = Date.now();
      // 观察点 ④：进程活着却 3 秒无进展 ⇒ 判失败（不等到 120s）。
      // 有未还之债（request 已落、response/failed 未落）时无新行是预期：放行等待。
      if (!watch.pending && now - watch.lastProgress > STALL_MS) {
        return finish(
          new Error(
            `等待「${WHAT}」静止超时（进程仍在运行但 ${STALL_MS}ms 无任何进展；${stallDetail(watch)}；` +
              `${waitDetail(seq, now - started, polls, limit, WHAT)}；message=${JSON.stringify(message ?? '')}）\n` +
              `      stderr 末尾：\n      ${tail(stderr) || '（空）'}`,
          ),
        );
      }
      if (now > started + limit) {
        return finish(
          new Error(
            `等待「${WHAT}」超时（${waitDetail(seq, now - started, polls, limit, WHAT)}；` +
              `message=${JSON.stringify(message ?? '')}）\n` +
              `      stderr 末尾：\n      ${tail(stderr) || '（空）'}`,
          ),
        );
      }
      timer = setTimeout(tick, 100);
    };
    timer = setTimeout(tick, 100);
  });

  return result;
}

// ---------- 长驻 CLI（REPL）与 gateway HTTP 边界 ----------
const CLI_BUILTIN_GATEWAY_PORT = 9231; // gateway 默认端口（gateway/config.rs Default）

/**
 * 启动一个长驻 REPL CLI 进程。返回句柄：`invoke()`（gateway HTTP 边界）、
 * `send()`（喂一行消息进 REPL）、`waitGatewayReady()`、`stop()`。
 *
 * 为什么是 REPL 而不是 one-shot：one-shot（`-m`）一轮结束进程即退出，
 * 进程内插件树连同 gateway 一起消失——「发送」与「中止」两个入口要同时活着，
 * 只有常驻进程能做到（与浏览器前端同构）。
 */
export function startLongLivedCli({ homedir, workdir, agentAdr: givenAgentAdr = null, mode = 'auto', modelAdr = null, principalAdr = null, gatewayPort = CLI_BUILTIN_GATEWAY_PORT, headers: baseHeaders = { 'sec-fetch-site': 'same-origin' }, env: extraEnv = {} }) {
  const effectiveAgentAdr = givenAgentAdr ?? agentAdr('e2e-live');
  const argv = [
    '--homedir', homedir, '--workdir', workdir,
    '--mode', mode, '--agent-adr', effectiveAgentAdr, '--repl', '--quiet',
  ];
  if (modelAdr) argv.push('--model-adr', modelAdr);
  if (principalAdr) argv.push('--principal-adr', principalAdr);
  const child = spawn(cliExe(), argv, {
    stdio: ['pipe', 'pipe', 'pipe'],
    env: { ...process.env, E2E_STDIO: '1', ...extraEnv },
  });
  const out = { code: '', stdout: '', stderr: '' };
  child.stdout.on('data', (d) => { out.stdout += d; });
  child.stderr.on('data', (d) => { out.stderr += d; });

  const api = {
    proc: child,
    out,
    agentAdr: effectiveAgentAdr,
    gatewayPort,
    /** REPL 发一轮对话（异步写 stdin，不等待回复——等待用 waitFor 轮询存储/LLM） */
    send(message) {
      child.stdin.write(`${message}\n`);
    },
    /**
     * 等网关入站服务就绪。
     *
     * 判据是**两条**，缺一条都不算就绪：
     * 1. `GET /api/v1/health` 通（网关进程在监听）；
     * 2. `vdfs.read` 能取到根地址（**插件树能回答 VDFS 路由**）。
     *
     * 第 2 条是必须的：用例的就绪后第一个动作几乎都是取根地址，而"进程在监听"与
     * "树能路由"之间有一段窗口——曾出现 `health` 通过、紧接着 `vdfs.read` 无返回的
     * 偶发（`t15`，392ms 即失败）。就绪判据必须抬到用例真正需要的那**一个能力**上，
     * 否则窗口只是被搬到下一行。真要坏了，这里仍会超时并带上 stderr。
     *
     * `label` 只在失败信息里出现。用例里有多个进程时它是**必需**的：没有它，
     * "网关未就绪"无法区分是哪一个进程——而两个进程失败的原因完全不同
     * （首个进程失败 = 装配坏了；后续进程失败 = 端口被占）。
     */
    async waitGatewayReady(timeoutMs = 20_000, label = `:${gatewayPort}`) {
      try {
        await waitFor(
          async () => {
            try {
              const r = await fetch(`http://127.0.0.1:${gatewayPort}/api/v1/health`);
              if (!r.ok) return false;
            } catch {
              return false;
            }
            try {
              // 只取自述面：就绪判据要的是「树能路由」，不是「根里有什么」。
              const inv = await api.actionInvoke('', 'vdfs.read', { parts: ['node'] });
              return inv.status === 200 && typeof inv.body?.data?.path === 'string' && inv.body.data.path.length > 0;
            } catch {
              return false;
            }
          },
          { what: `gateway /api/v1/health + vdfs.read（${label}）`, timeoutMs },
        );
      } catch (e) {
        // 超时必带诊断：网关绑定失败/插件装配失败的线索都在 stderr
        throw new Error(`${e.message}\n--- CLI stderr 尾部 ---\n${out.stderr.slice(-1200) || '（空）'}`);
      }
    },
    /**
     * gateway HTTP 边界调用：`{metadata:{path,...}, payload}` —— 与 route_v2 同线格式。
     *
     * `headers` 追加到基础请求头（鉴权、`Idempotency-Key` 等）；合并顺序让调用点
     * 只写自己关心的那一项，不必复述 `content-type`。
     */
    async invoke(path, payload, metadata = {}, headers = {}) {
      const r = await fetch(`http://127.0.0.1:${gatewayPort}/api/v1/invoke`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', ...baseHeaders, ...headers },
        body: JSON.stringify({ metadata: { path, ...metadata }, payload }),
      });
      const body = await r.json().catch(() => null);
      return { status: r.status, body };
    },
    async invokeModel(path, payload, metadata = {}) {
      const r = await fetch(`http://127.0.0.1:${gatewayPort}/api/v1/invoke`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ metadata: { path, ...metadata }, payload }),
      });
      const body = await r.json().catch(() => null);
      return { status: r.status, body };
    },
    /**
     * adr「地址 + 动作」信封调用——与前端 `adrRouteOf`、后端契约 ACTION_KEY 逐字对齐：
     * **地址就是 route**（空地址 = 体系根，即不给地址的 `vdfs.read`；容器按地址首段
     * 把动作交给属主，中间没有转发层），动作标识进 `metadata.action`，
     * body = 对应动作的契约字段（无字段动作发空对象）。
     * 其余 metadata（`agent_adr` / `workdir`…）与 headers 透传给 {@link invoke}。
     */
    async actionInvoke(addr, action, body = {}, metadata = {}, headers = {}) {
      return this.invoke(addr || '', body, { action, ...metadata }, headers);
    },
    stop() {
      try { child.stdin.end(); } catch { /* 已退出 */ }
      try { child.kill(); } catch { /* 已退出 */ }
    },
  };
  child.on('exit', (code) => { out.code = code; });
  return api;
}

// ---------- 智能体实时面（与浏览器前端同构） ----------

/**
 * 智能体集合在 VDFS 根下的**顶层段名**（后端 `crates/symbio-plugin-agent` 的 `AGENT_SEG`）。
 *
 * 与 `SEG_MESSAGES` 同一理由自持：地址是跨端契约，写错表现为「读了个不存在的
 * 地址」而不是编译错误，而 e2e 的断言恰恰要靠地址形状判定行为（发言落在
 * `<根>/<AGENT_SEG>/<aid>` 这个智能体地址上）。
 */
export const AGENT_SEG = 'agent';

/** 智能体下的**消息集合段名**（后端 `crates/symbio-plugin-agent` 的 `SEG_MESSAGES`）。 */
export const SEG_MESSAGES = 'message';

/**
 * 在 gateway WS 边界上订阅**智能体实时面**——与浏览器前端同构的**一步**：
 *
 * `event_bus/subscribe`（WS 首帧，载荷带 `scopes`）→ 建立游标订阅，此后该地址
 * 子树下的每次 VDFS 变更都以 `kind = "vdfs"` 帧投递到这条连接上。
 *
 * ## 订阅即投递（没有第二个登记动作）
 *
 * 变更源与投递端在总线上是同一个东西：provider 的写点经 `EVENT_BUS_SINK` 发布，
 * 总线按订阅者的作用域前缀过滤后投给连接。**没有「谁来 publish」这一步**——
 * 旧机制的 `vdfs.watch` 登记（路径订阅表 + 投递端口 + 连接扇出）已整体删除。
 * 判据：订阅后跑一轮对话，若一条 `vdfs` 帧都没有，问题只在订阅地址或作用域。
 *
 * 作用域用**父目录** `<根>/agent` 而非 `<根>/agent/<aid>`：订阅一次覆盖全部智能体，
 * 切智能体不必重连；且智能体尚不存在时父目录一定在（`<根>/agent/<aid>` 可能还没被创建）。
 * 归属由客户端按前缀过滤。
 *
 * @returns 实时面句柄（`changes` 按**到达顺序**，`close()` 收连接）
 */
export async function subscribeAgentRealtime(cli, { agentAdr, gatewayPort }) {
  // ① 根地址锚点（前端 `main.ts` 启动期 `ensureVdfsRoot` 同款引导）
  const rootResp = await cli.actionInvoke('', 'vdfs.read', { parts: ['node'] });
  const root = rootResp.body?.data?.path;
  assert(
    typeof root === 'string' && root.length > 0,
    `vdfs/root 应返回根地址（${JSON.stringify(rootResp.body)?.slice(0, 200)}）`,
  );
  // 与后端同一条拼接规则：方案根后不另加斜杠，事件路径才会逐字相等。
  const scopeRoot = vdfsAddr(root, AGENT_SEG);
  /** 本次观测的作用域（订阅父目录的**子集**） */
  const scope = agentAdr;

  // ② 游标订阅：首帧就是订阅请求，`scopes` 是**投递过滤器**（前缀匹配），
  //    `agent_adr` 是外部 Model 的可见范围声明。
  const ws = new WebSocket(`ws://127.0.0.1:${gatewayPort}/api/v1/ws`);
  await new Promise((res, rej) => {
    ws.once('open', res);
    ws.once('error', rej);
  });
  ws.send(
    JSON.stringify({
      metadata: { path: 'event_bus/subscribe', agent_adr: scope },
      payload: { scopes: [scopeRoot] },
    }),
  );

  /** 作用域内的变更（`{path, data?}`，按到达顺序） */
  const changes = [];
  /** 作用域外的路径（诊断：订阅接错时它是唯一线索） */
  const outOfScope = [];
  ws.on('message', (data) => {
    try {
      const frame = JSON.parse(data.toString());
      // 信封：`PluginFrame::Data(event_bus_build_envelope(kind, aid, data))`
      const env = frame?.Data?.type === 'bus_event' ? frame.Data.data : null;
      if (!env || env.kind !== 'vdfs') return;
      const change = env.data; // `{ path, data? }`
      if (!change || typeof change.path !== 'string') return;
      if (change.path !== scope && !change.path.startsWith(`${scope}/`)) {
        outOfScope.push(change.path);
        return;
      }
      changes.push(change);
    } catch {
      /* 忽略非 JSON 帧 */
    }
  });

  /** 智能体节点自身的变更（`path` = 作用域根） */
  const agentChanges = () => changes.filter((c) => c.path === scope);
  /** 消息节点变更 → `{ mid, data, arrival }`；`arrival` = 到达序号（**顺序的唯一来源**） */
  const messages = () =>
    changes
      .map((c, arrival) => ({ c, arrival }))
      .filter(({ c }) => {
        const rel = c.path.slice(scope.length + 1).split('/');
        return rel.length === 2 && rel[0] === SEG_MESSAGES && rel[1].length > 0;
      })
      .map(({ c, arrival }) => ({
        mid: c.path.slice(scope.length + 1).split('/')[1],
        data: c.data ?? null,
        arrival,
      }));
  /** 某节点在流上的全部帧（按到达顺序） */
  const framesOf = (mid) => messages().filter((m) => m.mid === mid);

  return {
    scope,
    changes,
    outOfScope,
    messages,
    framesOf,
    agentChanges,
    /** 智能体节点最后一次视图（离开 working 的那一帧就是本轮实时面的最后一帧） */
    agentNode() {
      const all = agentChanges();
      return all.length ? (all[all.length - 1].data ?? null) : null;
    },
    close() {
      try { ws.close(); } catch { /* 已关闭 */ }
    },
  };
}

/**
 * 实时面「这一轮跑完」的判据（`sendAndSettle` 与起手 spawn 一轮的用例共用）。
 *
 * 智能体节点的变更帧**不都带状态词**——轮首落骨架、消息增删等写点也会推智能体节点帧，
 * 那些帧的 `data.status` 是 `undefined`。判据若只看「最后一帧不是 working」，一个
 * 无状态的中间帧就会冒充收尾（t87 在并发 6 下踩过：第三幕只看到 `working→?` 就返回，
 * 模型请求晚了一拍才落地）。所以先滤出**真正带状态词**的帧，再看「见过 working、
 * 且最后一个状态帧已离开 working」。
 *
 * @param sc `sub.agentChanges().slice(mark)` 的帧序列
 * @returns {boolean} 判据成立 ⇒ 调用方可以断言这一轮的产出
 */
export function settledAfterWorking(sc) {
  const st = sc.filter((c) => typeof c.data?.status === 'string');
  return (
    st.length > 0 &&
    st.some((c) => c.data.status === 'working') &&
    st[st.length - 1].data.status !== 'working'
  );
}

/**
 * 实时面静止的静默窗（毫秒）。
 *
 * 取 250 的参照是后端的进度帧节流（`PROGRESS_MIN_INTERVAL_MS = 200`，
 * `crates/symbio-plugin-agent/src/transcript/deliver.rs`）：流式期间相邻两帧至少隔
 * 200ms，静默窗不小于它，才不会把「两个帧之间的空隙」读成「不响了」。它不承担
 * 「证明没有轮在跑」——那件事由调用方自己等（见 {@link sendAndSettle}），本条只负责
 * 把**已在投递队列里的尾巴**放干净。
 */
const REALTIME_QUIET_MS = 250;

/**
 * 等实时面**静止**：连续 {@link REALTIME_QUIET_MS} 没有新帧才算到了。
 *
 * 为什么必须等：实时面（事件总线订阅）是**投递**，权威运行态是**读**（`vdfs.read`）。
 * 两者不同步——读口说「已空闲」的那一刻，上一轮的收尾帧可能还在投递队列里。此时
 * 发下一句并取水位线，那条**上一轮的**收尾帧就落在水位线之后，被
 * {@link settledAfterWorking} 当成本轮的收尾 ⇒ 函数在模型还没被叫到时就返回
 * （t47 并发 6 下 5/6 复现：断言跑在长轮刚开局处，`artifact.added` 只数到早读那一次；
 *  t87 的另一半同源：重试轮还在跑就发了下一幕）。
 *
 * 静默窗同时覆盖「消息已发出、还没开轮」的窗口：开轮帧是水位线之后的第一帧，不会
 * 与上一轮的尾巴混在一起。
 *
 * @param sub `subscribeAgentRealtime` 给出的实时面句柄
 */
export async function waitRealtimeQuiet(sub, { quietMs = REALTIME_QUIET_MS, timeoutMs = 15_000 } = {}) {
  let seen = sub.agentChanges().length;
  let quietSince = Date.now();
  await waitFor(
    () => {
      const now = sub.agentChanges().length;
      if (now !== seen) {
        seen = now;
        quietSince = Date.now();
        return false;
      }
      return Date.now() - quietSince >= quietMs;
    },
    { what: '实时面静止（上一轮的尾巴投递完）', timeoutMs },
  );
}

/**
 * 经 REPL 发一轮消息，并在**智能体实时面**上等这一轮真正跑完。
 *
 * 判据是「智能体节点见过 working、且最后一次离开 working」（无状态词的中间帧不算
 * 收尾，见 {@link settledAfterWorking}）：那一帧是本轮实时面的最后一帧（后端先清
 * 在途、再复位运行态，两者走同一条订阅 FIFO）。水位线 `mark` 不可省——否则订阅后
 * 首帧的空闲态会让条件在开跑前就成立（t16 踩过）。
 *
 * **水位线必须在实时面静止之后取**（{@link waitRealtimeQuiet}）：判据认的是
 * 「水位线之后的那一帧收尾」，而实时面不带轮的身份——只等权威读口离开 working 是
 * 不够的（投递落后于读口），上一轮的收尾帧会落在水位线之后冒充当轮收尾。
 *
 * 这是「边跑边等、等到了再断言」的统一入口：等的是**实时面**（用户如何看到就
 * 如何等），转写 / 读数断言随后走 `cli.actionInvoke`（`vdfs.read` 等生产动作）。
 * REPL 与一次性 CLI 走同一条投递协议（`ask` 发 `message.post` @ `<根>/agent/<aid>`，
 * 见 `apps/cli/src/client.rs`），因此智能体节点的运行态帧对这条入口一样成立。
 *
 * 前置仍是「调用前没有别的轮在跑」（起手 spawn 的用例先按实时面/读口等干净）：
 * 静默窗只放掉上一轮的尾巴，识别不了一轮**正跑得起劲但恰好没在出帧**的情形。
 *
 * @param cli `startLongLivedCli` / `startRealtimeAgent` 给出的进程句柄
 * @param sub `subscribeAgentRealtime` 给出的实时面句柄
 * @param message 本轮用户发言（写进 REPL stdin）
 */
export async function sendAndSettle(cli, sub, message, { timeoutMs = 60_000 } = {}) {
  await waitRealtimeQuiet(sub, { timeoutMs: Math.min(timeoutMs, 15_000) });
  const mark = sub.agentChanges().length;
  cli.send(message);
  await waitFor(
    () => settledAfterWorking(sub.agentChanges().slice(mark)),
    { what: '本轮跑完（实时面离开 working）', timeoutMs },
  );
}

// ---------- 智能体读出口（生产路由，不落盘读数） ----------
//
// 转写 / 元数据的读数只走两条**用户可见**的出口（与前端同构）：
// - 消息集合：`vdfs.read`（地址 `<根>/agent/<aid>`，取 `body` 面）→ `JSON.parse(text).messages`
//   （前端 `loadMessages` 走的同一条地址）；
// - 其余列：gateway `invoke` 的其它路由（`agent/stats` 等）。
//
// 智能体的内部存储文件是**实现细节**，用例不读它：形状一变、缓存策略一改，
// 与被测行为无关的断言就会红，而那种红没有诊断价值。

/**
 * 起一个**长驻读回 CLI** 并等它的 gateway 就绪——一次性轮次跑完后读转写 / 读数的入口。
 *
 * 前置：该 homedir 的 gateway 插件配置必须以**同一个 `gatewayPort`** 开启入站
 * （`inbound_enabled: true`，与 T28/T31 同一约定），否则进程里没有监听口。
 */
export async function startReadbackCli({
  homedir,
  workdir,
  agentAdr: givenAgentAdr = agentAdr('e2e-readback'),
  mode = 'auto',
  modelAdr = `vap://model/${PROVIDER_ID}`,
  principalAdr = null,
  gatewayPort = nextPort(),
}) {
  const cli = startLongLivedCli({ homedir, workdir, agentAdr: givenAgentAdr, mode, modelAdr, principalAdr, gatewayPort });
  try {
    await cli.waitGatewayReady();
  } catch (e) {
    cli.stop();
    throw e;
  }
  return cli;
}

/**
 * 起读回 CLI 并订阅它的**智能体实时面**——「边跑边等、等到了再断言」的用例的统一入口。
 *
 * 这是 e2e 读转写的**正道**（用户如何看到就如何读）：等消息 / 读历史都经这条
 * 句柄——`sub.messages()` 是前端实时面所见，`cli.actionInvoke(addr, 'vdfs.read')` 是前端
 * 加载历史的同一出口。智能体尚不存在也能订阅（作用域挂的是父目录
 * `<根>/agent`，归属按前缀过滤）；CLI 以 `--agent-adr <完整 agent_adr>` 启动，智能体
 * 由首条消息 / `vdfs.write` 建立。
 *
 * @returns `{ cli, sub }`；收尾 `sub.close()` + `cli.stop()`（子进程退出仍由用例的
 * `waitFor(!ProcessWrap)` 兜底）
 */
export async function startRealtimeAgent({
  homedir,
  workdir,
  agentAdr,
  mode = 'auto',
  modelAdr = `vap://model/${PROVIDER_ID}`,
  principalAdr = null,
  gatewayPort = nextPort(),
}) {
  const cli = await startReadbackCli({ homedir, workdir, agentAdr, mode, modelAdr, principalAdr, gatewayPort });
  try {
    const sub = await subscribeAgentRealtime(cli, { agentAdr, gatewayPort });
    return { cli, sub };
  } catch (e) {
    cli.stop();
    throw e;
  }
}

/**
 * 按**地址**读一个智能体叶子的转写（`{ messages: [...] }`）。
 *
 * 叶子尚不存在（或正文为空）⇒ `null`：与「先跑一轮、再读」的用例前提配合，
 * `assertTranscriptInvariants` 拿到 `null` 会当场报缺。传给 `.some()` 之类的调用
 * 会以 TypeError 失败——同样是失败，不会静默变绿。
 */
export async function readTranscriptAt(cli, addr) {
  const resp = await cli.actionInvoke(addr, 'vdfs.read', { parts: ['body'] });
  if (resp.status !== 200) return null;
  // 正文面住在 `body.content` 里（读只有一个动作，三面各占各的槽）。
  const text = resp.body?.data?.body?.content?.text;
  if (typeof text !== 'string' || text.length === 0) return null;
  const leaf = JSON.parse(text);
  return leaf?.messages ?? null;
}

/**
 * 读某个智能体的消息集合（生产读出口版的「转写读数」）。
 *
 * 先取根地址（`vdfs.read` 的自述面，前端 `ensureVdfsRoot` 同款），再按
 * `<根>/agent/<aid>` 读叶子——这条地址就是前端加载历史用的那一条。
 */
export async function readAgentMessages(cli, aid) {
  // 智能体地址是对外唯一的智能体标识；测试夹具与生产同一条规则。
  return readTranscriptAt(cli, agentAdr(aid));
}

/**
 * 取 VDFS 根地址（`vdfs.read`——**唯一的「不给地址」入口**）。
 *
 * 根叫什么**归 vdfs 插件**，使用方不写死：问一次，之后一律从父地址往下拼。与前端
 * `ensureVdfsRoot`、CLI 的 `fetch_root_addr` 同款。
 */
export async function vdfsRoot(cli) {
  const rootResp = await cli.actionInvoke('', 'vdfs.read', { parts: ['node'] });
  const root = rootResp.body?.data?.path;
  assert(
    typeof root === 'string' && root.length > 0,
    `vdfs/root 应返回根地址（${JSON.stringify(rootResp.body)?.slice(0, 200)}）`,
  );
  return root;
}

/** 顶层智能体的容器地址 `<根>/agent/<aid>`。 */
export async function agentAddr(cli, aid) {
  return `${await vdfsRoot(cli)}/${AGENT_SEG}/${aid}`;
}

/**
 * **先建智能体**（`vdfs.write` 打在地址 `<根>/agent/<aid>` 上，`content.create = true`）。
 *
 * 收件箱是智能体**内部的集合**——智能体不在，就没有它可写。曾经这条由
 * `agent/chat/send` 悄悄代劳（它 `get_or_create`），于是「先建后写」这件事在
 * 调用方看起来可有可无；走地址面后它显式化了：一次写路径一个事实，智能体的存在
 * 由**智能体节点的那一次写**负责，消息写入不附带建智能体的语义（也不该由它带——
 * 那正是  清掉的「选项随消息走」的同一处乖违）。
 *
 * 与前端 `createAgent`、`register_subagent`、CLI `ensure_agent` 同一条形状：
 * 带 `create` 的写是 **upsert**（不存在则就地创建，已存在则浅合并 metadata），
 * 所以「新建」与「改元数据」是同一次调用。
 *
 * @param metadata 写进智能体 metadata 的字段（`workdir` / `mode` / `risk_level` / `model_adr`…）
 */
export async function createAgent(cli, aid, metadata = {}) {
  const addr = await agentAddr(cli, aid);
  const resp = await cli.actionInvoke(
    addr,
    'vdfs.write',
    { content: { create: true, text: JSON.stringify({ metadata: { ...metadata } }) } },
    { action: 'vdfs.write', agent_adr: agentAdr(aid), ...metadata },
  );
  assert(
    resp.status === 200,
    `创建智能体 ${aid} 应受理（${resp.status}: ${JSON.stringify(resp.body)?.slice(0, 200)}）`,
  );
  return resp;
}

/**
 * 经 HTTP 边界**发一条用户消息**（`message.post` @ 智能体地址）。
 *
 * 发消息只有一个协议：把一条消息交给一个容器。落点是智能体地址 ⇒ 私聊（收件箱
 * + 开轮由那个空间自己解释），落点是房间地址 ⇒ 群内发言（另一个用例面）。
 * 收件箱地址（`<aid>/inbox`）是内部机制，e2e 不再拼它——只有 `t118` 的反向
 * 安全用例仍写一次，用来证明那条路径拒绝二进制。
 *
 * @param metadata 透传进 ctx 的调用级字段（`agent_adr` / `workdir`）
 * @returns 原始回执（`{ status, body }`）；`body.data.id` 是条目 id
 */
export async function postMessage(cli, aid, text, metadata = {}) {
  const addr = await agentAddr(cli, aid);
  const resp = await cli.actionInvoke(
    addr,
    'message.post',
    { text },
    { action: 'message.post', agent_adr: agentAdr(aid), ...metadata },
  );
  return resp;
}

/**
 * 经 HTTP 边界**中止一轮**（`action(<智能体地址>, "abort")`）。
 *
 * 曾经的 `agent/chat/abort` 是它的 address-less 别名，且本就复用同一个
 * `abort_turn` 实现；双轨退役后只留节点动作这一条。
 * 回执的 `ok` 才是判据（http 层恒 200：智能体从未跑过同样返回 200 + `ok: false`）。
 */
export async function abortAgent(cli, aid, metadata = {}) {
  const addr = await agentAddr(cli, aid);
  const resp = await cli.actionInvoke(
    addr,
    'agent.abort',
    {},
    { action: 'agent.abort', agent_adr: agentAdr(aid), ...metadata },
  );
  return resp;
}

/**
 * 经 HTTP 边界**回填一次恢复**（`action(<aid>/message/<mid>, <动作词>)`）。
 *
 * 曾经的入口是 `agent/chat/send` 的 `resume` 字段（输入面双轨退役）。
 * 落点是**目标消息自身**。`retry_subtree` 的目标必须是用户轮锚：后端保留旧支、
 * 复制用户内容另开新支；其它动作由后端按目标节点与动作事实续接。
 * 入队会产生新 id 并丢掉恢复锚点，因此恢复不能走发言入口。
 *
 * 动作词取 `ResumeAction` 的线上词形（snake_case）：`answer` / `approve` /
 * `reject` / `supply` / `retry` / `retry_subtree` / `retry_compaction`。载荷
 * `args` / `reason` / `answer` 按动作词透传，`mode` / `risk_level` 是**调用级**
 * 运行选项（不同来源各带各的）。
 *
 * 入口是**智能体地址**上的 owner 动作：目标消息由 `payload.message_id` 定位，
 * e2e 不拼消息地址（后端在 owner 内解释定位字段）。
 *
 * 回执的 `ok` 才是判据（http 层恒 200：智能体忙碌时同样 200 + `ok: false`）。
 *
 * @param targetId 恢复落点的消息 id（提问所在的 tool_call 节点 id 等稳定锚点）
 */
export async function resumeAgent(cli, aid, targetId, action, payload = {}, metadata = {}) {
  const addr = agentAdr(aid);
  const resp = await cli.actionInvoke(
    addr,
    `agent.${action}`,
    { payload: { message_id: targetId, ...payload } },
    { action: `agent.${action}`, agent_adr: addr, ...metadata },
  );
  return resp;
}

/**
 * 造一个智能体目录：`<homedir>/agent/<id>/agent.json`。
 *
 * 智能体由 `agent` 插件拥有，**每个智能体就是一个目录**（定义、状态、对话同住）。
 * 定义正文只带名称 / 介绍 / 指令与参与开关；模型与沙箱沿智能体（继承根 provider），
 * 因此模型、沙箱与权限不写入智能体定义，而由智能体 metadata 与运行链决定。
 */
export function makeAgentDir(homedir, { id, name = id, persona = '' }) {
  const dir = join(homedir, 'agent', id);
  mkdirSync(dir, { recursive: true });
  writeFileSync(
    join(dir, 'agent.json'),
    JSON.stringify(
      {
        id,
        messages: [],
        created_at: 0,
        updated_at: 0,
        metadata: {
          title: name,
          description: `${name} 的测试定义`,
          instructions: persona,
          enabled: true,
          auto_reply: true,
        },
      },
      null,
      2,
    ),
  );
  return dir;
}

// ---------- 文件辅助 ----------
export function readFileSyncSafe(path) {
  try {
    return readFileSync(path, 'utf8');
  } catch {
    return '';
  }
}

/**
 * 智能体事实源的**全量事件**：live 段（`v2-events.wal`）+ 归档段（`transcripts/wal-archive`）。
 *
 * 两条纪律，各治一种真实故障：
 *
 * 1. **逐文件切行，不把几份原文拼起来再切**。WAL 是 append-only 的 JSONL，而写方
 *    （`crates/symbio-plugin-agent/src/store/wal.rs::append`）分两次落盘——先写行、
 *    再写换行。读方若正好落在两步之间，末行就是一条**完整但还没有换行**的 JSON；
 *    把下一份文件的原文直接接上去，两条事件会粘成一行，`JSON.parse` 报
 *    「Unexpected non-whitespace character after JSON」。文件边界不该承担
 *    「上一份文件是否以换行结尾」这个假设。
 * 2. **末行解析不了就丢掉，其余行解析不了照抛**。写方先 `write_all` 行、再
 *    `flush` + `sync_data`，未提交的尾行本来就可能只写了一半——它按定义不是事件
 *    （崩溃语义也是「已落盘的还在，没落的不算」），丢掉不算丢数据；非末行解析
 *    失败说明盘上真坏了，必须响亮地失败。
 *
 * 顺序沿用既有口径（live 在前、归档在后）：本函数只负责「读出全部事件」，
 * 需要时序的断言自己按 `seq` 排。
 */
export function agentWalEvents(homedir, aid) {
  const dir = join(homedir, 'agent', aid);
  const archiveDir = join(dir, 'transcripts', 'wal-archive');
  const files = [join(dir, 'v2-events.wal')];
  if (existsSync(archiveDir)) {
    for (const name of readdirSync(archiveDir)) files.push(join(archiveDir, name));
  }
  const events = [];
  for (const file of files) {
    const lines = readFileSyncSafe(file)
      .split('\n')
      .filter((line) => line.trim());
    lines.forEach((line, i) => {
      try {
        events.push(JSON.parse(line));
      } catch (err) {
        if (i === lines.length - 1) return; // 未提交的尾行：写方还没把这一行写完
        throw new Error(`${file} 第 ${i + 1} 行不是合法 JSON：${err.message}`);
      }
    });
  }
  return events;
}

// ---------- 断言辅助 ----------
/**
 * 地址去尾部斜杠：方案根（`vap://`）的 `//` 是方案分隔，不是尾斜杠。
 *
 * 测试里拿它拼子地址（`${trimAddr(root)}/agent`）时，方案根会得到合法地址
 * `vap:///agent`（归一化折叠）；直接 `trim_end_matches('/')` 会把它切成 `vfs:`。
 */
export function trimAddr(path) {
  const s = String(path ?? '')
  const scheme = s.match(/^[A-Za-z][A-Za-z0-9+.-]*:\/\//)?.[0]
  if (scheme) return scheme + s.slice(scheme.length).replace(/\/+$/, '')
  return s.replace(/\/+$/, '')
}

/**
 * 根 + 相对路径 → 地址（与后端 `join_addr` 同一条规则）。
 *
 * 方案根（`vap://`）后直接接相对路径：`vdfsAddr('vap://', 'agent')` →
 * `vap://agent`；普通根仍用 `/` 分隔。测试拿它拼地址后再与事件路径按字符串
 * 比较时，两边必须是同一个坐标系。
 */
/**
 * 智能体主体地址（线上 `agent_adr` 字段的唯一合法值形态）：`vap://agent/<id>`。
 *
 * 线上没有裸 id——id 只在 agent 插件内部与存储目录上存在；e2e 从 id 到线上值
 * 的换算统一走这里（与后端 agent 插件 `identity::agent_adr` 同一条规则）。
 */
export function agentAdr(aid) {
  return `vap://agent/${aid}`
}

/** 测试用模型配置地址构造器；生产代码只接收和透传完整 model_adr。 */
export function modelAdr(configKey) {
  return `vap://model/${configKey}`
}

export function vdfsAddr(root, ...parts) {
  const rel = parts
    .join('/')
    .replace(/^\/+|\/+$/g, '')
  if (!rel) return String(root ?? '').trim()
  const base = trimAddr(root)
  return base.endsWith('://') ? `${base}${rel}` : `${base}/${rel}`
}

export function assert(cond, msg) {
  if (!cond) throw new Error(`断言失败: ${msg}`);
}

export function assertEq(actual, expected, msg) {
  const a = typeof actual === 'object' ? JSON.stringify(actual) : String(actual);
  const e = typeof expected === 'object' ? JSON.stringify(expected) : String(expected);
  if (a !== e) throw new Error(`断言失败: ${msg}\n  期望: ${e}\n  实际: ${a}`);
}

// ---------- 用例定义 ----------
/**
 * 用例文件默认导出：`export default defineCase('名称', async () => { ... })`。
 *
 * 用例放在 `e2e/cases/<名字>.mjs`（`_` 前缀为共享材料，不当作用例）：
 * `run-tests.mjs` 与门控（scripts/gate.d/60-e2e.mjs）都按目录**发现式**加载，
 * 新增用例文件即自动纳入两者，无需改任何清单。
 *
 * 同时登记到进程级登记表：用例文件被**直接运行**时，`cases/_selfrun.mjs`
 * （每个用例文件首行引入的副作用 import）据它执行本用例并按结果退出。
 */
export function defineCase(name, fn) {
  const c = { name, fn };
  globalThis.__E2E_CASES = globalThis.__E2E_CASES ?? [];
  globalThis.__E2E_CASES.push(c);
  return c;
}

// ---------- 共享用例材料 ----------
export const PROVIDER_ID = 'mock-prov';

/** 标准 mock provider 配置（openai_chat 协议，指向指定端口的 mock-llm）。 */
export function providerConfig(port, overrides = {}) {
  return {
    id: PROVIDER_ID,
    name: 'Mock Provider',
    provider: 'openai',
    api_base: `http://127.0.0.1:${port}/v1`,
    api_key: 'mock-key',
    model: 'mock-model',
    temperature: 0.1,
    max_tokens: 1024,
    api_protocol: 'openai_chat', // mock 只实现了 chat completions 线格式
    enabled: true,
    ...overrides,
  };
}

export function textOf(m) {
  if (m == null) return '';
  if (typeof m.content === 'string') return m.content;
  if (Array.isArray(m.content)) return m.content.map((p) => p.text ?? '').join('');
  return '';
}

/**
 * v2 事实网格里的**轮次事实**种类——「这一轮说了什么 / 跑出了什么」。
 *
 * 网格里同时住着两类事件：**轮次事实**（用户格 / 收束格 / 兜底格 / 产物格）与
 * **派生副作用**（`memory.encoded` / `memory.recalled`，编码 / 检索 / 巩固与技能观测）。
 * 断言轮次事实时先按本表筛一遍：用「总数等于几」去断言会把两类混在一起——
 * 派生素化多写一条就假红、少写一条又假绿（t26 / t27 各踩过一次）。
 *
 * 与 `Rust 侧 `turn_facts` 判据` 同一口径；两边分开
 * 是因为 e2e 跑在**独立进程**里，够不着 Rust 测试的语料。
 */
export const TURN_FACT_KINDS = new Set([
  'user.message',
  'chat.assistant.final',
  'chat.assistant.fallback',
  'artifact.added',
]);

/** 从事实网格里筛出**轮次事实**（按 `TURN_FACT_KINDS`）——见该常量的文档。 */
export function turnFacts(events) {
  return events.filter((e) => TURN_FACT_KINDS.has(e.kind));
}

/**
 * wire 形态词 → 断言用的**旧类型词**折叠（e2e 侧判据，与前端分派轴无关）。
 *
 * ChatNode 的 `type` 只有五值
 * （body/notice/skeleton/interaction/typing），呈现变体住 `meta.style_tag`。
 * e2e 若继续拿 `m.type === 'tool_call'` 这类**旧词**比较，条件永远不成立——
 * 断言不报错、只是不再命中靶子（静默跳过），这比失败更危险。
 * 所有对消息节点 / 实时帧 `type` 的判据一律经本函数折叠回旧词再比。
 *
 * 前端不认这些旧词（前端只按五值分派）；这里保留旧词是因为**用例断言的就是
 * 后端标注的事实**——`style_tag` 是后端随节点下发的注解，读它正当。
 *
 * 旧词与未知值原样透传（存量 fixture 与未来新词都不会被误判成别的）。
 */
export function msgTypeOf(m) {
  const t = m?.type ?? m?.msg_type ?? undefined;
  const tag = m?.meta?.style_tag;
  if (t === 'skeleton') return tag === 'tool' ? 'tool_call' : 'turn';
  if (t === 'body') return tag === 'reasoning' ? 'reasoning' : 'text';
  // 相应批次：思考事实从 `body + tag` 归位到 `notice`（折叠叶），与压缩同格——
  // 两格共用一个 type，变体只在 style_tag 上分。
  if (t === 'notice') return tag === 'reasoning' ? 'reasoning' : 'compression';
  if (t === 'interaction') return 'user_prompt';
  return t;
}

/**
 * wire 角色的折叠读法（镜像前端 `schemas/chat_node.messageRoleOf` 的判据）。
 *
 * `role` 已退出 wire（`skip_serializing_if`）：实时帧与**新落盘**
 * 的消息都不再带这一格。直接拿 `m.role === 'tool'` 比较的断言会静默失去靶子
 * （147f 的同一课）——一律经本函数折叠再比。
 *
 * 判据与后端 `ChatNode::node_role()` / 前端 `messageRoleOf` 同一条：
 * 残留 `role` 格在先，`principal.kind` 兜底（person→user、agent→assistant、
 * tool→tool、system→system），两格皆无按助手（与前端默认一致）。
 */
const PRINCIPAL_KIND_TO_ROLE = Object.freeze({
  person: 'user',
  agent: 'assistant',
  tool: 'tool',
  system: 'system',
});
export function msgRoleOf(m) {
  if (m?.role != null) return m.role;
  const kind =
    typeof m?.principal === 'object' && m?.principal !== null ? m.principal.kind : undefined;
  return PRINCIPAL_KIND_TO_ROLE[kind] ?? 'assistant';
}

/**
 * 转写不变量（所有用例共享的落盘断言）：
 * - `seq` 严格递增、消息 id 唯一；
 * - 每个 tool_call 必有 role=tool 的结果子节点（「有请求必有响应」）。
 */
export function assertTranscriptInvariants(messages, label) {
  assert(Array.isArray(messages), `${label}: 智能体转写（消息集合）读不到`);
  let lastSeq = -Infinity;
  const ids = new Set();
  for (const m of messages) {
    if (m.seq != null) {
      assert(m.seq > lastSeq, `${label}: seq 未严格递增（${lastSeq} → ${m.seq} @ ${m.id}）`);
      lastSeq = m.seq;
    }
    assert(!ids.has(m.id), `${label}: 消息 id 重复 ${m.id}`);
    ids.add(m.id);
  }
  for (const m of messages) {
    if (msgTypeOf(m) === 'tool_call') {
      const result = messages.find((x) => x.parent_id === m.id && msgRoleOf(x) === 'tool');
      assert(result, `${label}: tool_call ${(m.meta?.tool_name ?? m.id)} 没有结果子节点（有请求无响应）`);
    }
  }
}

