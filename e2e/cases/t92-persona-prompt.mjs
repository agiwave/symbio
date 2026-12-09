import './_selfrun.mjs';
// T92 系统提示词（人格）是**一个文件、三级回落**：工作区 > 智能体 > 插件，
// 至多注入一段。填一份 ⇒ 两条面向用户的输出面（轮内正文 / 对话措辞）读到的系统
// 提示词里都有它；换一个智能体 ⇒ 各读各的；三级都没有 ⇒ 两处都没有，系统照常运行。
//
// ## 本用例钉的是「人格随智能体走，且只有一份真源」
//
// 人格曾有三份来源（插件级配置字段 / 智能体 metadata 字段 / 指令文件），设计重复。
// 现在唯一 owner 是 `agent` 插件的 `plugin/instructions.rs`：按 **工作区 > 智能体 >
// 插件** 回落读一份 `AGENTS.md`。本用例把这条判定变成可执行的几件事：
//
// | 要证的事 | 唯一能看见它的地方 |
// |---|---|
// | 能力出现 | 首次模型请求的 system 里出现指令段（含标题与正文） |
// | **一致性** | 措辞那条**静默**请求的 system 里也有同一段，且排在指令段之前 |
// | **各归各** | 两个智能体各写一份 AGENTS.md ⇒ 各自那条请求只读到自己的那一份 |
// | **工作区覆盖** | 工作区有 AGENTS.md ⇒ 读到工作区那一份，智能体级被覆盖 |
// | **插件兜底** | 智能体级没有、插件目录有 AGENTS.md ⇒ 读到插件默认那一份 |
// | 清空后消失 | 三级都没有 ⇒ 两处都没有它，而这一轮照常落库 |
//
// 「一致性」是本条的要害：两条输出面各自拼自己的系统提示词
// （`loop` 的 `resolve_system_prompt` 与 `compose` 的 `build_system_prompt`），
// 它们能读到同一段，唯一的原因是这一段只有一个 owner（开轮装配时注入的
// `agent.config` 那一格）。
//
// ## 为什么由请求体判，而不读后端状态
//
// 「提示词送达了模型」只有模型那一侧看得见。系统里没有任何一处记录「本轮用的提示词
// 是什么」——那正是 prompt 装配的纪律（不存第二份）。因此判据取 mock 侧记录的
// 请求体：那是唯一的现象，也是真正重要的那一份（模型看到什么，就是什么）。
import { join } from 'node:path';
import { mkdirSync, writeFileSync } from 'node:fs';
import {
  agentAdr, modelAdr, MockLlm,
  makeHomedir,
  cleanupHomedir,
  runCli,
  assert,
  assertEq,
  defineCase,
  providerConfig,
  PROVIDER_ID,
} from '../helpers.mjs';
import { systemTextOf, envelopeOf, isSilentAuxRequest } from '../llm-contract.mjs';

/** 三份人格正文：各自一个不可能偶然出现在别处的标记。 */
const PROMPT_AGENT_A = 'T92-A：你说话简短，不寒暄，先给结论。';
const PROMPT_AGENT_B = 'T92-B：你说话啰嗦，先讲背景再给结论。';
const PROMPT_WORKSPACE = 'T92-工作区：本项目一律用中文，先给结论。';
const PROMPT_PLUGIN = 'T92-插件默认：你是这个项目的默认助手，先给结论再解释。';

/** 三级指令段各自的标题（`instructions.rs` 的排版）——用它判「这一段来自哪一级」。 */
const TITLE_AGENT = '【本智能体指令】';
const TITLE_WORKSPACE = '【工作区指令】';
const TITLE_PLUGIN = '【插件默认指令】';

const U_WORK = '帮我把 README 读一下';
const U_DIRECT = '我们刚才聊了什么';

/** 措辞请求的识别标记（compose `wording.rs::INSTRUCTION` 首句） */
const COMPOSE_MARK = '你是这个助手本人';

/** 一轮「干活」+ 一轮「说到刚才」（后者会走措辞那条静默往返，见 t61 的手法） */
const TURNS_ON = `${U_WORK}\n${U_DIRECT}\n`;

/** 写一个智能体定义（`<homedir>/agent/<id>/agent.json`）——人格不在这里。 */
function writeAgent(homedir, id) {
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
        metadata: { title: id, description: `${id} 的测试定义`, enabled: true, auto_reply: true },
      },
      null,
      2,
    ),
  );
  return dir;
}

/** 智能体级 AGENTS.md（`<homedir>/agent/<id>/AGENTS.md`）。 */
function writeAgentMd(homedir, id, body) {
  writeFileSync(join(homedir, 'agent', id, 'AGENTS.md'), body);
}

/** 插件级 AGENTS.md（`<homedir>/agent/AGENTS.md`，部署期兜底默认）。 */
function writePluginMd(homedir, body) {
  writeFileSync(join(homedir, 'agent', 'AGENTS.md'), body);
}

/** 工作区级 AGENTS.md（`<homedir>/work/AGENTS.md`，最贴近上下文）。 */
function writeWorkMd(homedir, body) {
  writeFileSync(join(homedir, 'work', 'AGENTS.md'), body);
}

/** 主线请求 = 带工具面的那条；辅助请求（分类 / 措辞）恒不带工具面 */
const mainRequests = (reqs) => reqs.filter((q) => !isSilentAuxRequest(q) && envelopeOf(q).hasTools);
const composeRequests = (reqs) =>
  reqs.filter((q) => !envelopeOf(q).hasTools && systemTextOf(q).includes(COMPOSE_MARK));

/** 跑一轮、取主线请求的 system 文本（顺带断言退出码与主线请求数）。 */
async function runMain(llm, hd, agentId, stdin = `${U_WORK}\n`) {
  await llm.reset();
  const out = await runCli({
    homedir: hd.homedir,
    workdir: hd.workdir,
    modelAdr: modelAdr(PROVIDER_ID),
    agentAdr: agentAdr(agentId),
    stdinText: stdin,
  });
  assertEq(out.code, 0, `CLI 退出码（stderr: ${out.stderr.slice(0, 600)}）`);
  const reqs = await llm.requests();
  const main = mainRequests(reqs);
  assertEq(main.length, 1, `应有 1 条主线请求（实际 ${main.length}）`);
  return systemTextOf(main[0]);
}

export default defineCase(
  'T92 系统提示词：三级 AGENTS.md 回落，段同时送达轮内正文与对话措辞，各智能体各读各的',
  async () => {
    const llm = await new MockLlm([
      // 分类先发生，用 `once` 消耗掉（与 t21 / t61 同一手法：分类请求与主线请求的
      // 末条 user 是同一句话，按序区分）
      { id: 'cls-work', match: U_WORK, content: 'work', once: true },
      { id: 'cls-direct', match: U_DIRECT, content: 'direct', once: true },
      { id: 'main', content: '主线回答：README 已读完。' },
      { id: 'compose', content: '我们刚才在聊 README 的事。' },
    ]).start();

    const hd = makeHomedir({
      providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
      pluginConfigs: {
        // 对话面显式全开：本用例要读的就是「措辞」那条请求，不能依赖默认值。
        classify: { classify_enabled: true },
        compose: { compose_enabled: true },
        agent: { progress_enabled: false },
      },
    });

    try {
      // ── A 能力出现 + 一致性 + 各归各：两个智能体各写一份智能体级 AGENTS.md ──
      writeAgent(hd.homedir, 'e2e-t92-a');
      writeAgent(hd.homedir, 'e2e-t92-b');
      writeAgentMd(hd.homedir, 'e2e-t92-a', PROMPT_AGENT_A);
      writeAgentMd(hd.homedir, 'e2e-t92-b', PROMPT_AGENT_B);

      // ① 轮内正文 + ② 一致性（智能体 A，两轮输入触发措辞那条静默往返）
      await llm.reset();
      const on = await runCli({
        homedir: hd.homedir,
        workdir: hd.workdir,
        modelAdr: modelAdr(PROVIDER_ID),
        agentAdr: agentAdr('e2e-t92-a'),
        stdinText: TURNS_ON,
      });
      assertEq(on.code, 0, `CLI 退出码（stderr: ${on.stderr.slice(0, 600)}）`);
      const reqs = await llm.requests();
      const main = mainRequests(reqs);
      const compose = composeRequests(reqs);
      assertEq(main.length, 1, `应有 1 条主线请求（实际 ${main.length}）`);
      assertEq(compose.length, 1, `应有 1 条措辞请求（实际 ${compose.length}）`);

      const mainSys = systemTextOf(main[0]);
      assert(mainSys.includes(TITLE_AGENT), `主线 system 应有智能体指令段（实际前 300 字：${mainSys.slice(0, 300)}）`);
      assert(mainSys.includes(PROMPT_AGENT_A), '主线 system 应带智能体级正文（段注册了但没送达 = 最安静的失效）');

      const composeSys = systemTextOf(compose[0]);
      assert(
        composeSys.includes(PROMPT_AGENT_A),
        `措辞 system 应带同一段——否则同一个人在两处口吻不同（实际前 300 字：${composeSys.slice(0, 300)}）`,
      );
      const promptAt = composeSys.indexOf(TITLE_AGENT);
      const instrAt = composeSys.indexOf(COMPOSE_MARK);
      assert(
        promptAt >= 0 && instrAt >= 0 && promptAt < instrAt,
        '指令段必须排在措辞指令段之前（指令在后才压得住措辞，反过来就是「怎么写」压过「我是谁」）',
      );

      // ③ 各归各：智能体 B 只读到自己的那一份
      const bSys = await runMain(llm, hd, 'e2e-t92-b');
      assert(bSys.includes(PROMPT_AGENT_B), `智能体 B 应读到自己的正文（实际前 300 字：${bSys.slice(0, 300)}）`);
      assert(!bSys.includes(PROMPT_AGENT_A), '智能体 B 不该读到智能体 A 的正文——人格串味就是「各归各」失效');

      // ── B 工作区覆盖：工作区有 AGENTS.md ⇒ 读到工作区那一份，智能体级被覆盖 ──
      writeWorkMd(hd.homedir, PROMPT_WORKSPACE);
      const wsSys = await runMain(llm, hd, 'e2e-t92-a');
      assert(wsSys.includes(TITLE_WORKSPACE), `工作区有内容时应读【工作区指令】段（实际前 300 字：${wsSys.slice(0, 300)}）`);
      assert(wsSys.includes(PROMPT_WORKSPACE), '工作区正文应到场');
      assert(
        !wsSys.includes(PROMPT_AGENT_A),
        '工作区级覆盖智能体级：不该再读到智能体自己的那一份',
      );

      // ── C 插件兜底：智能体级没有、插件目录有 ⇒ 读到插件默认那一份 ──
      // 另建一个干净 homedir（不带工作区 / 智能体级文件），只在插件目录放 AGENTS.md。
      const hdPlug = makeHomedir({
        providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
        pluginConfigs: { agent: { progress_enabled: false } },
      });
      writeAgent(hdPlug.homedir, 'e2e-t92-fallback');
      writePluginMd(hdPlug.homedir, PROMPT_PLUGIN);
      const plugSys = await runMain(llm, hdPlug, 'e2e-t92-fallback');
      assert(plugSys.includes(TITLE_PLUGIN), `应回落【插件默认指令】段（实际前 300 字：${plugSys.slice(0, 300)}）`);
      assert(plugSys.includes(PROMPT_PLUGIN), '插件默认正文应到场');
      cleanupHomedir(hdPlug);

      // ── D 清空：三级都没有 ⇒ 段消失，而系统照常运行 ──
      const hdNone = makeHomedir({
        providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
        pluginConfigs: { agent: { progress_enabled: false } },
      });
      writeAgent(hdNone.homedir, 'e2e-t92-none');
      const offSys = await runMain(llm, hdNone, 'e2e-t92-none');
      assert(
        !offSys.includes(TITLE_AGENT) && !offSys.includes(TITLE_WORKSPACE) && !offSys.includes(TITLE_PLUGIN),
        `三级都没有时不该有任何指令段（实际前 300 字：${offSys.slice(0, 300)}）`,
      );
      assert(
        !offSys.includes(PROMPT_AGENT_A) && !offSys.includes(PROMPT_AGENT_B) &&
          !offSys.includes(PROMPT_WORKSPACE) && !offSys.includes(PROMPT_PLUGIN),
        '四份正文都必须消失——留在提示词里就是「没写人格却在生效」',
      );
      // 「照常运行」的可执行形式：系统提示词仍在（不是被删空）
      assert(offSys.trim().length > 0, '没有指令段不该让系统提示词变空');
      cleanupHomedir(hdNone);
    } finally {
      llm.stop();
      cleanupHomedir(hd);
    }
  },
);