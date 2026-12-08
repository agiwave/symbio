import './_selfrun.mjs';
// T92 系统提示词是**智能体自己的配置**：填一段 ⇒ 两条面向用户的输出面（轮内正文 /
// 对话措辞）读到的系统提示词里都有它；换一个智能体 ⇒ 各读各的；清空 ⇒ 两处都没有，
// 而系统照常运行。
//
// ## 本用例钉的是「人格随智能体走，不随系统走」
//
// 名册 #47「人格语气一致」（`docs/003-design/026-能力拆分与影响类.md` §2.3）判为
// **A 可插件**时，它长在一个独立插件里。多智能体是常态之后那条路不成立：一个插件
// 只能持有一份人格，于是「每个智能体一个语气」被迫变成「每个智能体一个插件」。
// 现在人格的唯一 owner 是**智能体定义里的 `system_prompt`**（`metadata.system_prompt`，
// 由定义页 `<id>/definition` 改）。本用例把这条判定变成可执行的四件事：
//
// | 要证的事 | 唯一能看见它的地方 |
// |---|---|
// | 能力出现 | 首次模型请求的 system 里出现系统提示词段（含 `【系统提示词】` 标题与正文） |
// | **一致性** | 措辞那条**静默**请求的 system 里也有同一段，且排在指令段之前 |
// | **各归各** | 两个智能体各写一段 ⇒ 各自那条请求只读到自己的那一段 |
// | 清空后消失 | 换一个没写系统提示词的智能体 ⇒ 两处都没有它，而这一轮照常落库 |
// | **回落默认** | 插件配了默认提示词、智能体显式关覆盖 ⇒ 读到的是插件默认那一段 |
//
// 「一致性」是本条的要害：两条输出面各自拼自己的系统提示词
// （`loop` 的 `resolve_system_prompt` 与 `compose` 的 `build_system_prompt`），
// 它们能读到同一段，唯一的原因是这一段只有一个 owner（开轮装配时注入的
// `agent.config` 那一格）。若某天有人把它复制成两份常量，主线侧断言仍然绿，
// 措辞侧那条会红。
//
// ## 为什么由请求体判，而不读后端状态
//
// 「提示词送达了模型」只有模型那一侧看得见。系统里没有任何一处记录「本轮用的提示词
// 是什么」——那正是 prompt 装配的纪律（不存第二份）。因此判据取 mock 侧记录的
// 请求体：那是唯一的现象，也是真正重要的那一份（模型看到什么，就是什么）。
//
// ## 为什么「清空」写智能体定义而不是删代码
//
// 清空 = 定义里不带 `system_prompt` 键。装配侧没有任何分支——「可以没有人格」
// 因此不是两句承诺，而是「那一段根本没注册」。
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

/** 系统提示词正文：一个不可能偶然出现在别处的标记，判据因此不必依赖上下文。 */
const PROMPT_A = 'T92-A：你说话简短，不寒暄，先给结论。';
const PROMPT_B = 'T92-B：你说话啰嗦，先讲背景再给结论。';
/** 插件级默认系统提示词（`default_system_prompt`）：没开覆盖的智能体的兜底人格。 */
const PROMPT_DEFAULT = 'T92-默认：你是这个项目的默认助手，先给结论再解释。';
/** 系统提示词段的标题（开轮装配的排版）——用它判「这一段来自智能体定义」 */
const SEGMENT_TITLE = '【系统提示词】';

const U_WORK = '帮我把 README 读一下';
const U_DIRECT = '我们刚才聊了什么';

/** 措辞请求的识别标记（compose `wording.rs::INSTRUCTION` 首句） */
const COMPOSE_MARK = '你是这个助手本人';

/** 一轮「干活」+ 一轮「说到刚才」（后者会走措辞那条静默往返，见 t61 的手法） */
const TURNS_ON = `${U_WORK}\n${U_DIRECT}\n`;

/**
 * 写一个智能体定义（`<homedir>/agent/<id>/agent.json`）。
 *
 * 与 `makeAgentDir` 同一形状，但**系统提示词是显式参数**：本用例要判「写得进 /
 * 清得掉」两态，把它做成 `null` 比传空串更贴近「定义里根本没这个键」。
 *
 * `override` 是「覆盖默认系统提示词」开关的三态表达（`undefined` = 键缺席 /
 * `true` = 开 / `false` = 关）：缺席 = 存量形态（用智能体自己的提示词），
 * 关 = 显式回落插件级默认。回落判据必须显式写 `false`，因为「键缺席」走的是
 * 向后兼容分支（用智能体自己的提示词），不会回落默认。
 */
function writeAgent(homedir, id, systemPrompt, override) {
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
          title: id,
          description: `${id} 的测试定义`,
          enabled: true,
          auto_reply: true,
          ...(systemPrompt == null ? {} : { system_prompt: systemPrompt }),
          ...(override == null ? {} : { system_prompt_override: override }),
        },
      },
      null,
      2,
    ),
  );
  return dir;
}

/** 主线请求 = 带工具面的那条；辅助请求（分类 / 措辞）恒不带工具面 */
const mainRequests = (reqs) => reqs.filter((q) => !isSilentAuxRequest(q) && envelopeOf(q).hasTools);
const composeRequests = (reqs) =>
  reqs.filter((q) => !envelopeOf(q).hasTools && systemTextOf(q).includes(COMPOSE_MARK));

export default defineCase(
  'T92 系统提示词：段同时送达轮内正文与对话措辞，各智能体各读各的，清空后两处都消失',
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
      // provider **不写** `system_prompt`：模型配置已不再持有该字段，出厂形态下
      // 注册段只可能来自智能体定义。
      providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
      pluginConfigs: {
        // 对话面显式全开：本用例要读的就是「措辞」那条请求，不能依赖默认值。
        classify: { classify_enabled: true },
        compose: { compose_enabled: true },
        agent: { progress_enabled: false },
      },
    });

    try {
      // ── A 能力出现：两个智能体各写一段系统提示词 ─────────────────────────
      writeAgent(hd.homedir, 'e2e-t92-a', PROMPT_A);
      writeAgent(hd.homedir, 'e2e-t92-b', PROMPT_B);

      // ── B 两条输出面的读数（智能体 A）───────────────────────────────────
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

      // ① 轮内正文：系统提示词段到场，且是**开轮装配排的那个版**（标题 + 正文）
      const mainSys = systemTextOf(main[0]);
      assert(mainSys.includes(SEGMENT_TITLE), `主线 system 应有【系统提示词】段（实际前 300 字：${mainSys.slice(0, 300)}）`);
      assert(mainSys.includes(PROMPT_A), '主线 system 应带系统提示词正文（段注册了但没送达 = 最安静的失效）');

      // ② 一致性：同一条静默路径（换一个插件、换一份提示词）也读到了同一段
      const composeSys = systemTextOf(compose[0]);
      assert(
        composeSys.includes(PROMPT_A),
        `措辞 system 应带同一段提示词——否则同一个人在两处口吻不同（实际前 300 字：${composeSys.slice(0, 300)}）`,
      );
      const promptAt = composeSys.indexOf(SEGMENT_TITLE);
      const instrAt = composeSys.indexOf(COMPOSE_MARK);
      assert(
        promptAt >= 0 && instrAt >= 0 && promptAt < instrAt,
        '系统提示词段必须排在措辞指令段之前（指令在后才压得住措辞，反过来就是「怎么写」压过「我是谁」）',
      );

      // ── C 各归各：智能体 B 只读到自己的那一段 ───────────────────────────
      await llm.reset();
      const b = await runCli({
        homedir: hd.homedir,
        workdir: hd.workdir,
        modelAdr: modelAdr(PROVIDER_ID),
        agentAdr: agentAdr('e2e-t92-b'),
        stdinText: `${U_WORK}\n`,
      });
      assertEq(b.code, 0, `智能体 B 的 CLI 退出码（stderr: ${b.stderr.slice(0, 600)}）`);
      const bMain = mainRequests(await llm.requests());
      assertEq(bMain.length, 1, `智能体 B 应有 1 条主线请求（实际 ${bMain.length}）`);
      const bSys = systemTextOf(bMain[0]);
      assert(bSys.includes(PROMPT_B), `智能体 B 应读到自己的提示词（实际前 300 字：${bSys.slice(0, 300)}）`);
      assert(!bSys.includes(PROMPT_A), '智能体 B 不该读到智能体 A 的提示词——人格串味就是「各归各」失效');

      // ── D 清空：段消失，而系统照常运行 ───────────────────────────────────
      writeAgent(hd.homedir, 'e2e-t92-none', null);
      await llm.reset();

      const off = await runCli({
        homedir: hd.homedir,
        workdir: hd.workdir,
        modelAdr: modelAdr(PROVIDER_ID),
        agentAdr: agentAdr('e2e-t92-none'),
        stdinText: `${U_WORK}\n`,
      });
      assertEq(off.code, 0, `清空后 CLI 仍应正常退出（stderr: ${off.stderr.slice(0, 600)}）`);

      const offReqs = await llm.requests();
      const offMain = mainRequests(offReqs);
      assertEq(offMain.length, 1, `清空后仍应有 1 条主线请求（实际 ${offMain.length}）`);
      const offSys = systemTextOf(offMain[0]);
      assert(!offSys.includes(SEGMENT_TITLE), `清空后不该再有【系统提示词】段（实际前 300 字：${offSys.slice(0, 300)}）`);
      assert(
        !offSys.includes(PROMPT_A) && !offSys.includes(PROMPT_B),
        '清空后两份正文都必须消失——留在提示词里就是「没写人格却在生效」',
      );
      // 「照常运行」的可执行形式：系统提示词仍在（不是被删空），且这一轮真的跑完了
      assert(offSys.trim().length > 0, '没有系统提示词不该让系统提示词变空');
      assertEq(offReqs.filter((q) => !isSilentAuxRequest(q) && envelopeOf(q).hasTools).length, 1, '清空后主线轮次照常发生');

      // ── E 回落默认：插件配了默认提示词，智能体显式关覆盖 ⇒ 读到默认那一段 ──
      // 回落判据是**显式关覆盖**（`system_prompt_override: false`）：定义里没写
      // `system_prompt`，但开关明确落回插件级默认。注意「键缺席」走的是向后兼容
      // 分支（用智能体自己的提示词，此处为空 ⇒ 不注入），**不会**回落默认，因此
      // 这里必须显式传 `false`。插件配置是 homedir 级的（`<homedir>/agent/PLUGIN.yml`），
      // 因此另建一个带默认提示词配置的 homedir，不污染上面的 D 段。
      const hd2 = makeHomedir({
        providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
        pluginConfigs: {
          agent: { progress_enabled: false, default_system_prompt: PROMPT_DEFAULT },
        },
      });
      writeAgent(hd2.homedir, 'e2e-t92-fallback', null, false);
      await llm.reset();

      const fb = await runCli({
        homedir: hd2.homedir,
        workdir: hd2.workdir,
        modelAdr: modelAdr(PROVIDER_ID),
        agentAdr: agentAdr('e2e-t92-fallback'),
        stdinText: `${U_WORK}\n`,
      });
      assertEq(fb.code, 0, `回落场景的 CLI 退出码（stderr: ${fb.stderr.slice(0, 600)}）`);

      const fbReqs = await llm.requests();
      const fbMain = mainRequests(fbReqs);
      assertEq(fbMain.length, 1, `回落场景应有 1 条主线请求（实际 ${fbMain.length}）`);
      const fbSys = systemTextOf(fbMain[0]);
      assert(fbSys.includes(SEGMENT_TITLE), `回落场景应有【系统提示词】段（实际前 300 字：${fbSys.slice(0, 300)}）`);
      assert(
        fbSys.includes(PROMPT_DEFAULT),
        `没开覆盖的智能体应回落到插件默认提示词（实际前 300 字：${fbSys.slice(0, 300)}）`,
      );
      assert(
        !fbSys.includes(PROMPT_A) && !fbSys.includes(PROMPT_B),
        '回落场景不该读到其它智能体的提示词',
      );
      cleanupHomedir(hd2);
    } finally {
      llm.stop();
      cleanupHomedir(hd);
    }
  },
);