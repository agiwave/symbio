/**
 * 事实 · `crates/symbio-platform/src/deploy/mod.rs` —— 编译期装配清单
 *
 * ## 它替掉了什么
 *
 * `assembly.rs` 里手写的三样东西——`PLUGIN_ID_*`、`ASSEMBLY_SUB_AGENT_PLUGINS`、
 * `ASSEMBLY_UNDISABLABLE_PLUGINS`——其实都只是各插件目录 `PLUGIN.yml` 的投影。
 * 手写时加一个插件要动装配方（甚至忘了动，运行时才「找不到插件」）。现在：
 *
 * - `PLUGIN_ID_*` ← `plugin_id`（必须等于目录名，E-001 同判据）
 * - `ASSEMBLY_SUB_AGENT_PLUGINS` ← `plugin_assembly: sub_agent`，按 `plugin_order`
 * - `ASSEMBLY_UNDISABLABLE_PLUGINS` ← `plugin_undisablable: true`
 * - `ASSEMBLY_CORE_PLUGINS` ← `sub_agent` 且**非** `plugin_optional`（默认装配，含可删项）
 * - `ASSEMBLY_OPTIONAL_PLUGINS` ← `sub_agent` 且 `plugin_optional: true`（插件市场候选，）
 * - `ASSEMBLY_REQUIRED_PLUGINS` ← 本文件写死的 [`REQUIRED_IDS`]（系统装配策略，不可删除的最小底座）
 *
 * 三档语义（）：**必装**（`REQUIRED_IDS`，不可删）/ **默认内置可删**（core 里非
 * 必装的那批，开箱即装、目录自动补出、但用户可删）/ **市场按需**（optional，不默认装配）。
 * 「默认装配」与「不可删除」是两件事：前者看是否在 core（决定 `ensure_required` 补目录），
 * 后者只看必装集（决定 `uninstall` 拒绝与 `PluginEntry.required`）。
 *
 * **为什么必装集写死在系统、不由插件声明**：「我是不是系统的骨干」是装配策略的判断，
 * 不是插件的自我描述。让插件写 `plugin_required: true` 自称必装，等于把「减少必装」
 * 的裁决权交给每个插件——任何人加一个插件都能顺手标成不可删。故与容器写死
 * `SYSTEM_LEVEL_PROVIDERS`（home / composite 不作为子插件）同构：必装 id 收口在装配方。
 * 代价是加/减必装要动本文件——这正是「谁能改必装」应有的门槛。
 *
 * **加插件 = 建目录 + 写 `PLUGIN.yml` + 声明**；`assembly.rs` 与共享层零改动
 * （DE-023  / C5）。命中手改时，门禁 `gen-facts --check` 判红。
 *
 * ## 命名规则
 *
 * `PLUGIN_ID_` + 目录名大写；`plugin_manager` 这类带 `plugin_` 前缀的目录按既有
 * 标识符 `PLUGIN_ID_MANAGER` 收口（去掉重复的 `PLUGIN_`，否则读成 `PLUGIN_ID_PLUGIN_MANAGER`）。
 *
 * ## 插件 id 不再整表上架构面（只留「别人必须认识它」的那几个）
 *
 * 部署身份归**插件自己**：每个插件在 `src/lib.rs` 里自持一条 `pub(crate) const
 * PLUGIN_ID_X`（值 == 目录名，E-001 仍从全局常量表校验）。曾经每个 id 都生成到这里，
 * 于是 core 成了「全部插件名的字典」，而门面 `pub use …deploy::*` 又把它整份转给
 * 扩展层——任何插件都能按名字认出任何兄弟插件，这正是 VAP 想消掉的耦合。
 *
 * 现在只有两类 id 留在这里，因为它们有**跨 crate 的读者**，而读者在依赖图上位于
 * 插件之下（不能反向依赖插件 crate，也不能等插件实例出现才知道段名）：
 *
 * - **地址入口段**（`vdfs` / `agent`）：ingress、runtime、CLI 在构造任何插件之前就要
 *   判「这条 route 是不是资源寻址」「这个地址在不在会话域内」——那是地址语法本身，
 *   不是某条路由的字面量（DE-061 §3 把入口段的取值 owner 定为部署身份）。
 * - **装配拓扑**（`home` / `composite` / `local` / `plugin_manager` / `ui_prefs`）：
 *   容器要认出「谁是根容器 / 谁是工具分发容器 / 谁有专属入口」，这是装配方的事实。
 *
 * 名单外的常量一律不生成。新增插件不需要在这里登记；只有「别人必须认识它」时，
 * 才把它的 id 加进 [`ROUTING_IDS`] 并写清读者是谁。
 */
// @gate test

import path from "node:path";
import { fileURLToPath } from "node:url";
import { pluginIds, pluginManifestRel, readPluginManifest } from "./_plugin-yml.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const OUT_REL = "crates/symbio-platform/src/deploy/mod.rs";

const WAIVER =
  "// dead-code-allow R-003: 装配清单是部署契约面，未用常量仍须存在（owner: scripts/facts/assembly.mjs 生成，每个插件目录的 PLUGIN.yml 是唯一声明处）";

/**
 * 系统必装集 —— **装配策略写死在此，不来自任何插件的 `PLUGIN.yml`**（）。
 *
 * 判据：缺了它一次正常会话就跑不起来，或少了它整个界面无法再操作。逐个理由见注释；
 * 其余插件一律默认可删（core 里非本集）或市场可选（optional）。增删必装要改这里并经
 * 下方校验：必装 id 必须是 sub_agent 且非 optional，否则生成器判红。
 */
const REQUIRED_IDS = [
  "plugin_manager", // 插件管理入口：删了就没有启停/删除任何插件的界面
  "model", // 模型服务：没有它不产生任何回复
  "vdfs", // 资源树底座：界面所有资源页经它取数（同时不可停用）
  "ui_prefs", // 界面偏好底座：外观/关于的后端权威（同时不可停用）
];

/** `plugin_manager` → `PLUGIN_ID_MANAGER`；其余目录 → `PLUGIN_ID_<大写>` */
function constName(id) {
  return `PLUGIN_ID_${id.toUpperCase().replace(/^PLUGIN_/, "")}`;
}

/**
 * 仍然生成到本文件（架构面）的插件 id —— **只收「别人必须认识它」的那几个**。
 *
 * 判据：有跨 crate 读者，且读者位于依赖图**下方**（readers 不能依赖插件 crate）。
 * 否则 id 归插件自持（`src/lib.rs` 的 `pub(crate) const`）。加条目必须写清读者，
 * 否则它只是又一次「core 认识所有插件名」。
 */
const ROUTING_IDS = new Map([
  ["vdfs", "资源寻址入口段：ingress / runtime / CLI 在插件实例出现之前就要认出 `vdfs/<地址>`"],
  ["agent", "会话树挂载段：ingress 按它划外部 Model 的地址域（`<根>/agent/...`）"],
  ["home", "装配根：`crates/symbio/src/init.rs` 用它建根插件"],
  ["composite", "系统树容器：`home` 按它构造根容器"],
  ["local", "工具分发容器：`composite` 按它识别工具子插件"],
  ["plugin_manager", "插件管理入口：`composite` 不把它当普通子插件"],
  ["ui_prefs", "界面偏好：`plugin_manager` 跳过它的重复条目（有专属入口）"],
]);

function readPlugins(root) {
  const plugins = [];
  for (const id of pluginIds(root)) {
    const rel = pluginManifestRel(id);
    const m = readPluginManifest(root, id);
    if (m.plugin_id !== id) {
      throw new Error(`${rel}：plugin_id=${JSON.stringify(m.plugin_id)} 与目录名 ${JSON.stringify(id)} 不一致`);
    }
    const assembly = m.plugin_assembly;
    if (assembly !== "sub_agent" && assembly !== "none") {
      throw new Error(`${rel}：plugin_assembly 必须是 sub_agent / none，读到 ${JSON.stringify(assembly)}`);
    }
    const order = assembly === "sub_agent" ? Number(m.plugin_order) : 0;
    if (assembly === "sub_agent" && !Number.isInteger(order)) {
      throw new Error(`${rel}：plugin_assembly: sub_agent 必须给整数 plugin_order`);
    }
    const undisablable = m.plugin_undisablable === "true";
    if (m.plugin_undisablable && m.plugin_undisablable !== "true" && m.plugin_undisablable !== "false") {
      throw new Error(`${rel}：plugin_undisablable 只能是 true / false`);
    }
    if (undisablable && assembly !== "sub_agent") {
      throw new Error(`${rel}：不在子树清单里的插件不存在「停用」动作，plugin_undisablable 没有意义`);
    }
    const optional = m.plugin_optional === "true";
    if (m.plugin_optional && m.plugin_optional !== "true" && m.plugin_optional !== "false") {
      throw new Error(`${rel}：plugin_optional 只能是 true / false`);
    }
    if (optional && assembly !== "sub_agent") {
      throw new Error(`${rel}：不在子树清单里的插件不参与默认装配，plugin_optional 没有意义`);
    }
    if (optional && undisablable) {
      throw new Error(`${rel}：可选插件不默认加载，不能同时是界面底座（plugin_undisablable）`);
    }
    // 必装不由插件声明（）：若某个 PLUGIN.yml 残留 plugin_required，判红并要求删除——
    // 否则「谁都能把自己标成必装」的后门还在，写死的策略就形同虚设。
    if ("plugin_required" in m) {
      throw new Error(`${rel}：plugin_required 已收口到装配策略（scripts/facts/assembly.mjs 的 REQUIRED_IDS），插件不得自行声明必装`);
    }
    plugins.push({
      id,
      comment: m.plugin_comment ?? "",
      constName: constName(id),
      assembly,
      order,
      undisablable,
      optional,
    });
  }
  return plugins;
}

function renderAssembly(root, requiredIds = REQUIRED_IDS, strictRouting = true) {
  const plugins = readPlugins(root);

  const dupConst = new Map();
  const dupOrder = new Map();
  for (const p of plugins) {
    if (dupConst.has(p.constName)) {
      throw new Error(`常量名 ${p.constName} 同时来自 ${dupConst.get(p.constName)} 与 ${p.id}`);
    }
    dupConst.set(p.constName, p.id);
    if (p.assembly === "sub_agent") {
      if (dupOrder.has(p.order)) {
        throw new Error(`plugin_order ${p.order} 同时来自 ${dupOrder.get(p.order)} 与 ${p.id}`);
      }
      dupOrder.set(p.order, p.id);
    }
  }

  const mounted = plugins.filter((p) => p.assembly === "sub_agent").sort((a, b) => a.order - b.order);
  const undisablable = mounted.filter((p) => p.undisablable);
  const core = mounted.filter((p) => !p.optional);
  const optional = mounted.filter((p) => p.optional);

  // 必装集来自系统写死的 REQUIRED_IDS，按子树装配序投影（）。
  // 每条校验挡住「系统点了一个不存在 / 可选 / 非子树的插件为必装」——
  // 写死的策略一旦和插件事实脱节，宁可生成失败，也不产出一张骗人的必装表。
  const byId = new Map(mounted.map((p) => [p.id, p]));
  const required = [];
  for (const id of requiredIds) {
    const p = byId.get(id);
    if (!p) {
      throw new Error(`REQUIRED_IDS 里的「${id}」不在 sub_agent 装配清单里（目录缺失或 plugin_assembly 不是 sub_agent）`);
    }
    if (p.optional) {
      throw new Error(`REQUIRED_IDS 里的「${id}」声明了 plugin_optional，必装插件不能同时是市场可选`);
    }
    required.push(p);
  }

  // 名单里的 id 必须真实存在：残留条目会让「别人必须认识它」这套说法变成空话
  // （与 E-013 白名单里那条打不中的名字同一类错误）。
  const known = new Set(plugins.map((p) => p.id));
  for (const id of strictRouting ? ROUTING_IDS.keys() : []) {
    if (!known.has(id)) {
      throw new Error(`ROUTING_IDS 里的「${id}」没有对应插件目录——留条打不中的名字等于没有这条判据`);
    }
  }

  const lines = [];
  lines.push("// 编译期装配清单 —— **由 `scripts/facts/assembly.mjs` 生成，请勿手改**。");
  lines.push("//");
  lines.push("// 事实源：`crates/symbio-plugin-<id>/PLUGIN.yml`。加插件 = 建目录 + 写声明 + 代码，");
  lines.push("// 本文件与 `assembly.rs` 都不需要人改；漂移由 `gen-facts --check` 判红。");
  lines.push(WAIVER);
  lines.push("");
  lines.push("// ============ 跨 crate 必须认识的插件 id（地址根 / 装配拓扑） ============");
  lines.push("//");
  lines.push("// 其余插件 id 归各自 crate 的 `pub(crate) const PLUGIN_ID_X` 自持：部署身份在");
  lines.push("// 它自己的模块里，core 不持有「全部插件名」的字典（见生成器模块文档）。");
  lines.push("");
  for (const p of [...plugins].sort((a, b) => a.id.localeCompare(b.id))) {
    const why = ROUTING_IDS.get(p.id);
    if (!why) continue;
    lines.push(`/// ${why}`);
    lines.push(
      "// dead-code-allow R-001: 读者在依赖图下方（ingress / runtime / 装配方），没有它就只能写裸字面量",
    );
    lines.push(`pub const ${p.constName}: &str = "${p.id}";`);
    lines.push("");
  }
  lines.push("/// 子 Agent 子树默认挂载的插件清单（按 `plugin_order` 排序）。");
  // 生成物必须与 `render` 逐字相等（`gen-facts --check`）；`cargo fmt --all` 会给
  // 数组里的行尾注释补对齐，那会把生成物改成「手改过」的样子。跳过格式化，
  // 让两侧对同一份文本达成一致。
  lines.push("#[rustfmt::skip]");
  lines.push("pub const ASSEMBLY_SUB_AGENT_PLUGINS: &[&str] = &[");
  for (const p of mounted) {
    lines.push(`    "${p.id}", // ${p.comment}`);
  }
  lines.push("];");
  lines.push("");
  lines.push("/// **核心插件**——默认装配且不可删除。这是注入 `REQUIRED_PLUGINS` 的唯一清单（）。");
  lines.push("#[rustfmt::skip]");
  lines.push("pub const ASSEMBLY_CORE_PLUGINS: &[&str] = &[");
  for (const p of core) {
    lines.push(`    "${p.id}", // ${p.comment}`);
  }
  lines.push("];");
  lines.push("");
  lines.push("/// **可选插件**——不默认装配，出现在插件市场里，安装后与核心插件同权（）。");
  lines.push("#[rustfmt::skip]");
  lines.push("pub const ASSEMBLY_OPTIONAL_PLUGINS: &[&str] = &[");
  for (const p of optional) {
    lines.push(`    "${p.id}", // ${p.comment}`);
  }
  lines.push("];");
  lines.push("");
  lines.push("/// **不可停用的插件**——界面自身的底座（停用其中一个，少的是整个界面）。");
  lines.push("#[rustfmt::skip]");
  lines.push("pub const ASSEMBLY_UNDISABLABLE_PLUGINS: &[&str] = &[");
  for (const p of undisablable) {
    lines.push(`    "${p.id}", // ${p.comment}`);
  }
  lines.push("];");
  lines.push("");
  lines.push("/// **必装插件**——不可删除的最小底座（`plugin_required: true`）。");
  lines.push("/// 与核心集是两件事：核心集决定首次启动补哪些目录，本集只决定「能不能删」。");
  lines.push("/// 删除拒绝（`uninstall`）与前端只读投影（`PluginEntry.required`）都查这一份。");
  lines.push("#[rustfmt::skip]");
  lines.push("pub const ASSEMBLY_REQUIRED_PLUGINS: &[&str] = &[");
  for (const p of required) {
    lines.push(`    "${p.id}", // ${p.comment}`);
  }
  lines.push("];");
  lines.push("");
  return lines.join("\n");
}

export default {
  id: "assembly",
  title: "编译期装配清单（插件 id / 子 Agent 清单 / 核心集 / 可选集 / 不可停用集）",
  out: OUT_REL,
  stamp: false,
  // `requiredIds` 仅供回归测试注入小仓库的必装集；真仓走写死的 REQUIRED_IDS。
  render: ({ root, requiredIds, strictRouting }) =>
    renderAssembly(root, requiredIds, strictRouting),
};
