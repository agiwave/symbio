/**
 * route-facts — 「后端有哪些控制面路由」的**唯一提取实现**
 *
 * ## 为什么提取本身要有一份 owner
 *
 * 路由的注册处就是各插件 `async fn route()` 体内的 `match` 分支：容器按**插件目录名**
 * 建实例表、剥掉首段再把余段作路径参数转发给下一跳 `route()`（地址规则见
 * `crates/symbio-plugin-api/src/routes.rs` 的模块文档）。所以「分支 + 目录名」就是那条地址的
 * 完整真相，**没有别的地方登记它**。
 *
 * 三份判定都要读它：`docs/004-ref/006-当前事实表.md` §1 的路由列、前端常量
 * `packages/ui/src/constants/routes.gen.ts`、以及 `plugin-entry-audit`（判某条地址是否真实
 * 存在、报告每条路由的消费方）。各写一遍正则 = 各有一份「什么算一条路由」的判据，
 * 它们会在某个不引人注目的下午分叉（比如一份开始把 `|` 复合分支漏掉）。
 * 本模块因此从 `facts/current.mjs` 与 `plugin-entry-audit.mjs` 里提出这段解析。
 *
 * ## 判据形态（为什么只认 `match` 分支）
 *
 * 只取 `match` 分支左侧的字符串字面量（`"a/b" | "c" => …`），不整段抓字符串——后者会把
 * `get("approved")` 这类参数名当成路由（实测踩坑）。函数体用**大括号配对**取，不按
 * 固定长度截断：截断窗口要么漏掉后面的分支，要么吃进下一个函数。
 *
 * ## 动态分发：分支提不出来，但**词表**在本模块
 *
 * `local/<工具短名>` 按运行期已注册的工具名分发、容器按挂载名分发——静态提不出分支，
 * 因此**不在** `controlPlaneRoutes` 的产出里（`docs/004-ref/006-当前事实表.md` §1 把它们标成「动态」）。
 *
 * `vdfs.<动作>` 是第三种形态：路由 path 只承载**资源地址**，操作在线上 `metadata.action`
 * 里，动作词表就是契约层 `crates/symbio-platform/src/contract` 各动作模块的 `ACTION_KEY`
 * （`vdfsOps`）。判「一条动作能不能被分发」时必须把它算进来，否则 `vdfs.watch` 这类
 * **真实存在**的动作会被读成幽灵——这正是 E-012 要抓的反面。
 */
// @gate lib

import { readdirSync, readFileSync, existsSync } from "node:fs";
import path from "node:path";
import { matchBrace, stripComments, stripTestModules } from "./rust-scan.mjs";

/**
 * 「未接线」标记：模块级 `#![allow(dead_code)]`。
 *
 * 整体抑制 dead_code 等于自述「这块代码还没有接线」，它里面的 `CapabilityMeta`
 * 与 `match` 分支都是**未接线的定义**——不排除就会让生成物报出一条模型看不到的工具、
 * 或一条**没人能到达的路由**。
 *
 * 判据取**模块级属性**而不是猜注释文案——可用 grep 复核。当前全仓**无实例**，
 * 保留此判据是为了将来再出现未接线模块时自动生效。
 */
export const UNWIRED_MARKER = "#![allow(dead_code)]";

/** 递归收集插件源码（排除测试文件与 docs 目录：测试里的 meta 不是生产事实） */
export function collectRs(dir) {
  const out = [];
  for (const ent of readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, ent.name);
    if (ent.isDirectory()) {
      if (ent.name === "docs") continue;
      out.push(...collectRs(p));
    } else if (
      ent.name.endsWith(".rs") &&
      !ent.name.endsWith(".test.rs") &&
      ent.name !== "tests.rs"
    ) {
      out.push(p);
    }
  }
  return out;
}

/** 该插件目录里**参与生产事实**的源码，已去注释、去内联测试模块 */
export function pluginSources(dir) {
  return collectRs(dir)
    .map((f) => readFileSync(f, "utf8"))
    .filter((raw) => !raw.includes(UNWIRED_MARKER))
    .map((raw) => stripTestModules(stripComments(raw)));
}

/**
 * 提取 `async fn <name>(…)` 的函数体（大括号配对）。
 *
 * 只认**第一个** `async fn <name>(`：生产实现总在测试替身之前，且调用方读的是
 * 已剥掉（或抹空）内联测试模块的文本——不过滤的话 `chat_loop/state.test.rs` 里那个
 * `route` 会先被取到，插件就被误判成「零路由分支」。
 */
export function fnBody(txt, name) {
  return fnBodySpan(txt, name)?.body ?? null;
}

/**
 * 同 {@link fnBody}，但连带返回**体首行在原文里的行号**（1 起）。
 *
 * 需要把判据报到具体某一行的守卫（`plugin-entry-audit` 的 E-002 注册侧）读这个；
 * 只要体的调用方继续用 `fnBody`。
 */
export function fnBodySpan(txt, name) {
  const i = txt.indexOf(`async fn ${name}(`);
  if (i < 0) return null;
  const open = txt.indexOf("{", i);
  if (open < 0) return null;
  return {
    body: txt.slice(open, matchBrace(txt, open) + 1),
    startLine: txt.slice(0, open).split("\n").length,
  };
}

/**
 * 从一个 `route` 函数体里提取分支，**带函数体内的行号**（1 起）。
 *
 * 这是「什么算一条路由分支」的唯一语法实现：`relativeRouteArms`（只要名字）、
 * `extractRouteArms`（生成路由清单与前端常量）与 `plugin-entry-audit`（判某条地址是否
 * 真实存在、报每条路由落在哪一行）都读它。两处各写一遍正则，就会有两份分支的定义——
 * 一份开始漏掉 `|` 复合分支时，另一份不会。
 */
export function routeArmLines(body) {
  const out = [];
  body.split("\n").forEach((line, k) => {
    const eq = line.indexOf("=>");
    if (eq < 0) return;
    for (const m of line.slice(0, eq).matchAll(/"([a-z][a-z0-9_/-]*)"/g)) {
      if (m[1] === "_") continue;
      out.push({ arm: m[1], line: k + 1 });
    }
  });
  return out;
}

/** 见 {@link routeArmLines}：同一份语法的「只取名字」投影（去重、排序）。 */
export function relativeRouteArms(body) {
  return [...new Set(routeArmLines(body).map((x) => x.arm))].sort();
}

/**
 * 从 `async fn route(…)` 体内提取路由分支，并按插件目录名补成绝对地址。
 *
 * 路由本身是**相对**的：容器剥掉首段再转发，插件只分发余下部分。**`home` 例外**——它是
 * 根容器，收到的路径参数未经剥离，路由本身就是完整地址。
 *
 * ## 前缀取**目录名**，不取 `PluginMeta::new` 的首参
 *
 * 容器按目录名建实例表并在 `route` 里按它分发（`composite.rs`「目录名 = 实例名」），
 * 所以目录名才是真正的路由前缀。`PluginMeta` 首参**不参与路由**—— 之后它只是
 * 出厂 id；把它当前缀曾产出 `hooks/fire` 这类**不存在的路由**并被下游文档照抄。
 * 改用目录名后「生成器说出的路由」与「容器真正认的路由」同源，而 E-001 另外钉住
 * 「`PluginMeta` 首参 == 目录名」，使两者不会再分叉。
 */
export function extractRouteArms(t, pluginName) {
  const body = fnBody(t, "route");
  if (!body) return [];
  const out = new Set();
  for (const arm of relativeRouteArms(body)) {
    out.add(
      pluginName && pluginName !== "home" && !arm.startsWith(`${pluginName}/`)
        ? `${pluginName}/${arm}`
        : arm
    );
  }
  return [...out].sort();
}

/** 插件 crate（`crates/symbio-plugin-*`，去掉 api）的名字后缀 = 路由前缀 = 实例名 */
export function pluginDirs(root) {
  const base = path.join(root, "crates");
  return readdirSync(base, { withFileTypes: true })
    .filter(
      (e) =>
        e.isDirectory() &&
        e.name.startsWith("symbio-plugin-") &&
        e.name !== "symbio-plugin-api",
    )
    .map((e) => e.name.slice("symbio-plugin-".length))
    .sort();
}

/** 单个插件的静态路由（完整地址，已按目录名补前缀） */
export function pluginRouteArms(root, dirName) {
  const routes = new Set();
  for (const t of pluginSources(path.join(root, "crates", `symbio-plugin-${dirName}`, "src"))) {
    for (const arm of extractRouteArms(t, dirName)) routes.add(arm);
  }
  return [...routes].sort();
}

/** 全仓静态可提取的控制面路由（跨插件去重、排序） */
export function controlPlaneRoutes(root) {
  const all = new Set();
  for (const dir of pluginDirs(root)) {
    for (const r of pluginRouteArms(root, dir)) all.add(r);
  }
  return [...all].sort();
}

/**
 * **插件内部动词**：只在插件树内（Rust 跨插件 / worker 进程）调用，前端从不直接使用。
 *
 * 它们是「实现机制」而不是「对外契约」：调用方经父容器 route 到 owner，路径只是
 * 一次内部寻址，前端没有任何理由知道这些字符串。资源地址化后，跨模块传递的是
 * 可路由的 adr，owner 内部怎么分解动作对插件外透明（DE-005 / DE-006）。因此把它们
 * 从**对外可见**的前端常量表与契约表移除，只在插件实现、`symbio-plugin-api/src/routes.rs`
 * （Rust 调用方常量）与模块文档里保留。
 *
 * 判据的分工：
 * - `controlPlaneRoutes()` / `dispatchableRoutes()`（E-012 判可分发）**仍含**这些地址；
 * - `externalControlPlaneRoutes()`（前端常量表 / RE-006 §2.3）**不含**这些地址。
 *
 * 新增内部动词要确保前端零调用（否则 M-008 会因词表缺失而判前端写死路由）。
 */
export const INTERNAL_ROUTES = [
  "agent/consume", // worker 驱动：收件箱出队 → user.message 事实
  "agent/project", // worker 驱动：终答事实 → 消息节点
  "agent/worker_ready", // worker 启动闸门（Rust 调用方常量）
  "classify/decide", // agent 编排层 → classify 判决
  "classify/parse", // agent 编排层 → classify 应答解析
  "compose/wording", // agent 编排层 → compose 措辞（Rust 调用方常量）
  "model/project_tools", // agent 编排层 → model 工具名投影（Rust 调用方常量）
  "hook/fire", // 工具执行器 → hook 挂钩（Rust 调用方常量）
  "hook/list", // hook 注册表枚举
  "hook/register", // hook 注册表登记
  // telegram 通道：前端零使用、外部 Model 被入口白名单拒绝，调用方只有 CLI 运维
  // 与 e2e；通道自身的收发走 Telegram API 与 agent 地址面（round.rs），不经这些
  // 路由被其它插件消费——运维动词不进对外常量表。
  "telegram/get_updates",
  "telegram/send",
  "telegram/set_chat_id",
  "telegram/start_listener",
  "telegram/status",
  "telegram/stop_listener",
  // 进程内存活探针：无前端/生产消费方，e2e 仅用它做订阅者计数对照。
  "event_bus/ping",
];

/** 对外可见的控制面路由：内部动词除外的静态路由（前端常量表 / RE-006 §2.3 的口径） */
export function externalControlPlaneRoutes(root) {
  const internal = new Set(INTERNAL_ROUTES);
  return controlPlaneRoutes(root).filter((r) => !internal.has(r));
}

/**
 * 路由常量的**唯一**定义处（`symbio-plugin-api`）。路径和生成物不同步时
 * `existsSync` 恒假 ⇒ 本函数返回空清单，
 * E-012 从「每条常量都判」退化成「无可判」，**以绿灯形式静默失效**。
 * 故路径只在这里写一次，调用方一律引用它。
 */
export const ROUTE_CONST_FILE = ["crates", "symbio-plugin-api", "src", "routes.rs"];

/** `ROUTE_CONST_FILE` 的绝对路径（供报错定位用）。 */
export function routeConstPath(root) {
  return path.join(root, ...ROUTE_CONST_FILE);
}

/**
 * `ROUTE_*` 声明（名、值、行号）。
 *
 * 行号来自**去注释后**的文本——`stripComments` 保留行结构，所以报出来的位置就是
 * 编辑器里那一行。注释里的示例（``/// `ROUTE_FOO` ``）因此不会被当成声明。
 */
export function routeConstDecls(root) {
  const abs = routeConstPath(root);
  if (!existsSync(abs)) return [];
  const out = [];
  const lines = stripComments(readFileSync(abs, "utf8")).split("\n");
  lines.forEach((line, i) => {
    const m = line.match(
      /(?:pub\s+)?const\s+(ROUTE_[A-Z0-9_]+)\s*:\s*&\s*(?:'static\s+)?str\s*=\s*"([^"]+)"/
    );
    if (m) out.push({ name: m[1], value: m[2], line: i + 1 });
  });
  return out;
}

/**
 * 契约层里的 VDFS 动作声明（常量名 + 动作标识），按文件名与声明顺序。
 *
 * 「地址 + 动作」协议下动作词表的 owner 不再是 vdfs 插件自己的常量表，而是
 * `crates/symbio-platform/src/contract`：一动作一模块，模块的 `ACTION_KEY` 就是
 * 该动作的线上标识。
 */
function vdfsActionDecls(root) {
  const dir = path.join(root, "crates", "symbio-platform", "src", "contract");
  if (!existsSync(dir)) return [];
  const out = [];
  for (const file of readdirSync(dir).filter((n) => n.endsWith(".rs")).sort()) {
    const txt = stripComments(readFileSync(path.join(dir, file), "utf8"));
    for (const m of txt.matchAll(
      /pub const ACTION_KEY\s*:\s*&\s*(?:'static\s+)?str\s*=\s*"([^"]+)"/g,
    )) {
      out.push({ module: file.replace(/\.rs$/, ""), value: m[1] });
    }
  }
  return out;
}

/**
 * 动作模块名集合（`vdfs_list` 等，按声明顺序）。
 *
 * 返回**名字**而不是值：生成器要判「动作是否引用了某条地址的常量名」，先把名字
 * 解析成值会与本次生成互相依赖（首轮生成时文件还不存在）。
 *
 * 契约目录不存在 ⇒ 空集合（那说明这个根里没有契约层）。对拿它做**成员判定**的
 * 守卫，空集合的失效方向是「什么都判红」，不是静默放行。
 */
export function vdfsOpIds(root) {
  return new Set(vdfsActionDecls(root).map((d) => d.module));
}

/** 动作标识词表（`vdfs.list` 这种线上值，按声明顺序）。 */
export function vdfsOps(root) {
  return vdfsActionDecls(root).map((d) => d.value);
}

/**
 * 「这条地址能不能被分发」的集合：各插件 `route()` 的静态分支。
 *
 * vdfs 的动作标识**不再进这个集合**：地址只回答「哪个资源」，动作是 route 之外的
 * `metadata.action`（`vdfs.list` 这种带点的线上值，本来也不构成一条路径）。
 *
 * 它是**充分非必要**的：不在这里不代表不合法（`local/<工具名>`、容器挂载名由运行期
 * 集合决定，静态读不出），所以拿它判红时必须允许逐行豁免并写明运行期来源。反过来，
 * 一张写死的「动态命名空间」白名单会让 `local/serch` 这种拼错的工具名一路放行——
 * 本集合刻意不含白名单。
 */
export function dispatchableRoutes(root) {
  return new Set(controlPlaneRoutes(root));
}

/**
 * 每条路由的**一句话职责**，取自插件 `route()` 里那条 `match` 分支**正上方**的
 * `///` 文档注释。
 *
 * ## 为什么是这个形状、而不是 `ROUTE_*` 常量的注释
 *
 * 两种候选里只有这一种覆盖**全部**路由：`crates/symbio-plugin-api/src/routes.rs` 的常量只收
 * 「有真实 Rust 调用方」的路径（该模块明令不收预留常量），而静态路由里大半是
 * **前端专用**的（`home/*`、`telegram/*`、`hook/*`、`skill/*`…）——
 * 它们没有常量，也就不可能有常量上的注释。
 *
 * 更根本的理由是**归属**：`match` 分支是这条地址的**注册处**，描述写在注册处旁边，
 * 改路由的人必然看到它；写在别处（哪怕同仓的 core 常量）就多了一处可能不同步。
 *
 * ## 为什么单独一份提取、且读**带注释**的原文
 *
 * `pluginSources()` 会剥掉注释（那是「什么算一条路由」需要的形态），而这里要的正是
 * 被剥掉的那部分。故本函数自己收文件，不复用那条去注释路径。
 *
 * 取的是**紧贴分支的连续 `///` 块的第一行**——一句话职责，不要整段论证
 * 取的是**紧贴分支上方的那一段注释的第一行**——一句话职责，不要整段论证
 * （论证归 ADR 与模块 README，见 `docs/README.md` 的职责边界）。
 *
 * ## 为什么收 `//` 而不只是 `///`
 *
 * 分支在**函数体内**，`///` 在那里不是 Rustdoc，插件作者自然写 `//`。
 * 只认 `///` 的后果是绝大多数分支抽不到——表会整列空着，而那看起来像「没写」。
 *
 * ## 为什么要求「连续、紧邻」
 *
 * `match` 上方常有一大段**整体**说明（如 agent 的「本表只留非 CRUD 路由」），
 * 它离第一条路由隔着 `match path {`。所以判据是**连续注释行**——任何非注释行
 * （含 `match` 本身）都把已攒的说明丢掉。少了这条，第一条路由会挂到与它无关的
 * 段落头上，而那正是「看起来提取成功、其实说的是别的事」的形态。
 */
export function routeArmDocs(root) {
  const out = new Map();
  const base = path.join(root, 'crates');
  if (!existsSync(base)) return out;
  const crateDirs = readdirSync(base, { withFileTypes: true })
    .filter(
      (e) =>
        e.isDirectory() &&
        e.name.startsWith('symbio-plugin-') &&
        e.name !== 'symbio-plugin-api',
    )
    .map((e) => e.name)
    .sort();
  for (const crateDir of crateDirs) {
    const dirName = crateDir.slice('symbio-plugin-'.length);
    for (const file of collectRs(path.join(base, crateDir, 'src'))) {
      const body = fnBody(readFileSync(file, 'utf8'), 'route');
      if (!body) continue;
      /** 当前连续注释块的第一句（还没成块时 null） */
      let lead = null;
      for (const line of body.split('\n')) {
        const doc = line.match(/^\s*\/\/[/!]?\s?(.*)$/);
        if (doc) {
          if (lead === null && doc[1].trim()) lead = doc[1].trim();
          continue;
        }
        const eq = line.indexOf('=>');
        if (eq >= 0 && lead) {
          for (const m of line.slice(0, eq).matchAll(/"([a-z][a-z0-9_/-]*)"/g)) {
            if (m[1] === '_') continue;
            const abs =
              dirName !== 'home' && !m[1].startsWith(`${dirName}/`)
                ? `${dirName}/${m[1]}`
                : m[1];
            if (!out.has(abs)) out.set(abs, lead);
          }
        }
        lead = null;
      }
    }
  }
  return out;
}

/**
 * 地址 → 常量名：`ROUTE_` + 地址大写（`/` → `_`）。
 *
 * 与 `routes.rs` 的命名规则**逐字同构**（「标识符去掉 `ROUTE_` 前缀后必须
 * 等于值的大写形式」），于是后端手写常量与前端生成常量在**名字**上也对得上——
 * 读代码的人不需要在两栈之间做一次翻译。
 */
export function routeConstName(routePath) {
  return `ROUTE_${routePath.replace(/\//g, "_").toUpperCase()}`;
}
