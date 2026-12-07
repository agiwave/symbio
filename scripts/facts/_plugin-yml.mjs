/**
 * `PLUGIN.yml` 与 **装配声明** 的唯一读取点。
 *
 * ## 为什么它是一份共享材料
 *
 * 多份事实生成器与审计读同一批声明：`routes-rs.mjs`（跨插件地址常量）、
 * `authz-rows.mjs`（授权行）、`plugin-entry-audit` / `uninstall-edge-audit` /
 * `capability-ledger-audit`（装配位）。各写一遍「声明长什么样」，分叉不会报错——
 * 它先表现为某一份读不到新字段，然后表现为生成物静默少一条。
 *
 * ## 清单是 YAML 形状，装配声明是 Rust
 *
 * **运行期会读**的事实（路由、授权行、跨插件事件名）住在 `PLUGIN.yml`：它们要被制品
 * 带着走、被装配方按目录读。**编译期才知道**的事实——装在第几位、能不能停用 / 卸载、
 * 是不是市场可选——住在插件自己的 `src/lib.rs` 里（`submit_plugin_decl!`），因为改它们
 * 要和插件的其余代码一起被读、被审，而 YAML 里的布尔值改动谁也看不见。
 *
 * | 键 / 位置 | 生成物 |
 * |---|---|
 * | `src/lib.rs` 的 `submit_plugin_decl!` | 无生成物：链接期进 `inventory`，读侧是 `symbio_platform::deploy` 的投影 |
 * | `plugin_id` | 无生成物：与目录名、声明 id 三方一致由 E-001 / E-016 守 |
 * | `plugin_routes` | `crates/symbio-plugin-api/src/routes.rs` |
 * | `shared_events` | `crates/symbio-plugin-api/src/events.rs` |
 * | `shared_event_ports` | `crates/symbio-plugin-api/src/events.rs`（`port_of_fact`） |
 * | `principal_<slug>` | `crates/symbio-platform/src/sdk/authz/rows.gen.rs` |
 * | `tool_namespace` | `crates/symbio-platform/src/kernel/chat/tool_namespaces.gen.rs` |
 * | `trigger_kinds` | `crates/symbio-platform/src/kernel/event/trigger_kinds.gen.rs` |
 * | （目录名本身） | `crates/symbio/Cargo.toml` 与 `crates/symbio/src/lib.rs` 的标记块 |
 *
 * `plugin_comment` 是**一句话自述**（人读的短名，随清单一起进制品），不参与任何生成。
 *
 * ## YAML schema 只有一行一个 `key: value`
 *
 * 本仓不引 YAML 解析器：清单是**线性声明**，不是嵌套文档。`#` 注释与空行跳过，
 * 重复键直接抛错（后写的悄悄覆盖前一条，正是「声明了但没生效」的形态）。
 * 列表值用逗号分隔（`plugin_routes: root, watch`），不是缩进列表——缩进会把
 * 这份 schema 变成需要解析器的那一类。
 *
 * 一行一条记录的写法同理：授权行不写成缩进列表，而是每条一个 `principal_<slug>` 键
 * （`principal_main: agent/main|reply+define.work|thread_private`）——键名不参与
 * 语义，只用来让「一行一个主体」这件事成立，顺序即声明序。
 */
// @gate lib

import fs from "node:fs";
import path from "node:path";

/** 插件 crate 前缀；`symbio-plugin-api` 是宿主门面，不算插件。 */
export const PLUGIN_CRATE_PREFIX = "symbio-plugin-";
export const PLUGIN_API_DIR = "symbio-plugin-api";

/**
 * 插件目录名（= 路由前缀 = 实例名），按字典序。
 *
 * 空清单是**范围读空了**，不是「没有插件」——抛错让生成器停在这里，
 * 而不是产出一份空清单（`gen-facts` 的退出码 2 同一条判据）。
 */
export function pluginIds(root) {
  const dir = path.join(root, "crates");
  const ids = fs
    .readdirSync(dir, { withFileTypes: true })
    .filter(
      (e) =>
        e.isDirectory() &&
        e.name.startsWith(PLUGIN_CRATE_PREFIX) &&
        e.name !== PLUGIN_API_DIR,
    )
    .map((e) => e.name.slice(PLUGIN_CRATE_PREFIX.length))
    .sort();
  if (ids.length === 0) throw new Error(`${path.join(root, "crates")} 里一个插件目录都没有——范围读空了`);
  return ids;
}

/** 单个插件清单的仓根相对路径（报错定位用）。 */
export function pluginManifestRel(id) {
  return `crates/${PLUGIN_CRATE_PREFIX}${id}/PLUGIN.yml`;
}

/** `key: value` 扁平 schema；任何读不懂的行、重复键都抛错。 */
export function parseManifest(text, where) {
  const out = {};
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const m = line.match(/^([a-z_]+):\s*(.*)$/);
    if (!m) throw new Error(`${where}：读不懂这一行 ${JSON.stringify(raw)}`);
    const [, key, value] = m;
    if (key in out) throw new Error(`${where}：\`${key}\` 出现了两次`);
    out[key] = value.trim();
  }
  return out;
}

/** 读一个插件的清单；缺失即抛错（新插件必须带声明）。 */
export function readPluginManifest(root, id) {
  const rel = pluginManifestRel(id);
  const abs = path.join(root, ...rel.split("/"));
  if (!fs.existsSync(abs)) {
    throw new Error(`缺少 ${rel}——新插件必须带 PLUGIN.yml（加插件 = 目录 + 声明 + 代码）`);
  }
  return parseManifest(fs.readFileSync(abs, "utf8"), rel);
}

// ==================== 装配声明（`src/lib.rs` 的 `submit_plugin_decl!`） ====================

/** 装配声明所在的源码文件（仓根相对路径）。 */
export function pluginDeclRel(id) {
  return `crates/${PLUGIN_CRATE_PREFIX}${id}/src/lib.rs`;
}

/**
 * 读一个插件的装配声明。
 *
 * 返回 `{ rel, line, id, assembly, order, optional, undisablable, required }`；`id` 为
 * `null` 表示写成了表达式而不是字面量（审计据此报「id 必须是字面量」，因为脚本要拿它
 * 与目录名比对）。
 *
 * 解析规则刻意写得窄：一个插件**恰好一条**声明，`order` 只对 `sub_agent` 有意义，
 * 旗标是裸标识符。宽一点（允许一条文件里多条、允许 `order` 为表达式）只会让审计
 * 判得更少而不是更多。
 */
export function readPluginDecl(root, id) {
  const rel = pluginDeclRel(id);
  const abs = path.join(root, ...rel.split("/"));
  if (!fs.existsSync(abs)) throw new Error(`缺少 ${rel}——插件 crate 必须有 lib.rs`);
  const src = fs.readFileSync(abs, "utf8");
  const m = src.match(/submit_plugin_decl!\s*\(([\s\S]*?)\)\s*;/);
  if (!m) {
    throw new Error(
      `${rel}：缺少 \`submit_plugin_decl!\`——每个插件都要自报装配位（装第几位 / 可否停用 / 是否市场可选）`,
    );
  }
  const body = m[1];
  const line = src.slice(0, m.index).split(/\r?\n/).length;
  // 旗标判定前先把字符串字面量掏空：id 里出现 "required" 这样的字样不该算旗标。
  const bare = body.replace(/"(?:[^"\\]|\\.)*"/g, '""');
  const flag = (name) => new RegExp(`(?:^|[,(])\\s*${name}\\s*(?=[,)]|$)`).test(bare);
  const idLit = body.match(/\bid:\s*"([^"]*)"/);
  const orderLit = body.match(/\border:\s*(\d+)/);
  const host = /\bassembly:\s*none\b/.test(bare);
  return {
    rel,
    line,
    id: idLit ? idLit[1] : null,
    assembly: host ? "none" : "sub_agent",
    order: orderLit ? Number(orderLit[1]) : 0,
    optional: flag("optional"),
    undisablable: flag("undisablable"),
    required: flag("required"),
  };
}
