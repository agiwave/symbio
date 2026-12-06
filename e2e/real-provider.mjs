#!/usr/bin/env node
/**
 * 真实 provider 入口的**共享闸门**：配置加载 + 可达性检查。
 *
 * ## 为什么单独抽出这个文件
 *
 * `real-team-mode.mjs` 与 `real-group-team.mjs` 都是**显式运行、打真实 provider** 的入口，
 * 不进默认 CI、不进门禁。它们必须共用同一条判据：配置从哪儿读、缺服务时怎样拒跑。
 * 两份拷贝一旦漂移，最坏的形态是「一个入口拒绝启动、另一个悄悄跑空」——而它们
 * 声明的能力（真实模型上的团队协作）恰好只能靠「真的跑起来」来证明。
 *
 * ## 拒绝启动而不是回退
 *
 * 缺 provider 配置 / 服务不可达 / 模型没加载，一律 `exit(2)`。悄悄回退 MockLLM 会把
 * 「真实环境的测试验证」偷换成「mock 又绿了一遍」。
 *
 * ## 用法
 *
 * ```js
 * import { loadRealProvider, requireServer } from './real-provider.mjs';
 * const cfg = loadRealProvider({ envPrefix: 'SYMBIO_GROUP' });
 * await requireServer(cfg);
 * ```
 *
 * 默认 provider 取仓内 `.symbio/model/LMStudio/provider.json`（本机 LMStudio，
 * `127.0.0.1:1234`）。覆盖方式（`<PREFIX>` 由调用方给，默认 `SYMBIO_TEAM`）：
 *
 * - `<PREFIX>_PROVIDER_JSON` —— 另一份 provider.json 的路径
 * - `<PREFIX>_API_BASE` / `<PREFIX>_MODEL` / `<PREFIX>_API_KEY` —— 逐项覆盖
 */
import { readFileSyncSafe } from './helpers.mjs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), '..');

/** 仓内默认 provider 配置（本地 LMStudio）。 */
export const DEFAULT_PROVIDER_JSON = join(REPO, '.symbio', 'model', 'LMStudio', 'provider.json');

/** 拒启动：真实 provider 入口不允许含糊其辞地继续跑。 */
export function refuse(why) {
  console.error(`✖ 拒绝启动（真实 provider 入口不回退 mock）: ${why}`);
  process.exit(2);
}

/**
 * 读真实 provider 配置。
 *
 * @param {{ envPrefix?: string }} [options] 环境变量前缀（默认 `SYMBIO_TEAM`）
 */
export function loadRealProvider({ envPrefix = 'SYMBIO_TEAM' } = {}) {
  const path = process.env[`${envPrefix}_PROVIDER_JSON`] || DEFAULT_PROVIDER_JSON;
  const raw = readFileSyncSafe(path);
  if (!raw.trim()) {
    refuse(`provider 配置不存在或为空: ${path}（也可用 ${envPrefix}_PROVIDER_JSON 指定其它路径）`);
  }
  let cfg;
  try {
    cfg = JSON.parse(raw);
  } catch (e) {
    refuse(`provider 配置不是合法 JSON: ${path}（${e.message}）`);
  }
  if (!cfg.api_base || !cfg.model) {
    refuse(`provider 配置缺 api_base / model: ${path}`);
  }
  if (process.env[`${envPrefix}_API_BASE`]) cfg.api_base = process.env[`${envPrefix}_API_BASE`];
  if (process.env[`${envPrefix}_MODEL`]) cfg.model = process.env[`${envPrefix}_MODEL`];
  if (process.env[`${envPrefix}_API_KEY`]) cfg.api_key = process.env[`${envPrefix}_API_KEY`];
  return cfg;
}

/** 真实服务可达性闸门：`/models` 必须列出目标模型，否则这条入口没有存在意义。 */
export async function requireServer(cfg) {
  const base = cfg.api_base.replace(/\/+$/, '');
  const headers = cfg.api_key ? { Authorization: `Bearer ${cfg.api_key}` } : {};
  let ids;
  try {
    const resp = await fetch(`${base}/models`, { headers });
    const body = await resp.json();
    ids = (body?.data ?? []).map((m) => m?.id).filter(Boolean);
  } catch (e) {
    refuse(`真实服务不可达: ${base}（${e.message}）。请先启动本地 LMStudio 服务。`);
  }
  if (!ids.includes(cfg.model)) {
    refuse(`服务 ${base} 未加载模型 ${cfg.model}（可用: ${ids.join(', ') || '（空）'}）`);
  }
  console.error(`[real] provider ${cfg.id} → ${base} · 模型 ${cfg.model} ✓`);
}
