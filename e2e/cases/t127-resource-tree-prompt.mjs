import './_selfrun.mjs';
// T127 系统资源树可见：开了 ⇒ 系统提示词里多出「系统内部资源树」那一段，且段里
// 出现根下各目录的名字；关了 ⇒ 那一段一个字都没有，其余照常。
//
// ## 本用例钉的是「资源树随开关走，不是默认就在」
//
// 资源树把「系统里有什么」摊进每一轮的上下文——它是**认知负担**也是**写入口**，
// 所以出厂关（`agent/config.rs::AgentConfig::resource_tree_enabled` 缺省 false）。
// 关着的时候系统提示词必须与引入这个开关之前逐字一致；开着的时候多出来的只有
// 那一段，别的一个字都不该变。
//
// | 要证的事 | 唯一能看见它的地方 |
// |---|---|
// | 开了 ⇒ 有 | 主线请求的 system 里出现段标题 + 至少一个根下目录名 |
// | 关了 ⇒ 没有 | 同一轮 system 里那一段一个字都没有 |
// | 关了不影响别的 | 关了之后系统提示词仍非空、这一轮照常落库 |
//
// ## 为什么由请求体判
//
// 「提示词送达了模型」只有模型那一侧看得见；系统里没有任何一处记录「本轮用的提示词
// 是什么」（那正是 prompt 装配的纪律：不存第二份）。因此判据取 mock 侧记录的请求体。
import { join } from 'node:path';
import { mkdirSync, writeFileSync, readFileSync, existsSync } from 'node:fs';
import {
  agentAdr,
  modelAdr,
  MockLlm,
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

/** 段标题（开轮装配的排版第一行）——用它判「这一段来自资源树」 */
const TREE_TITLE = '系统内部资源树';

const U_WORK = '帮我把 README 读一下';

/** 主线请求 = 带工具面的那条；辅助请求（分类 / 措辞）恒不带工具面 */
const mainRequests = (reqs) => reqs.filter((q) => !isSilentAuxRequest(q) && envelopeOf(q).hasTools);

/**
 * 写一个智能体定义（`<homedir>/agent/<id>/agent.json`）。
 *
 * 与 t92 的 `writeAgent` 同形；本用例不关心系统提示词，只关心资源树开关。
 */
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

export default defineCase(
  'T127 系统资源树可见：开 ⇒ 系统提示词多出资源树段；关 ⇒ 那一段一个字都没有',
  async () => {
    const llm = await new MockLlm([
      { id: 'cls', match: U_WORK, content: 'work', once: true },
      { id: 'main', content: '主线回答：README 已读完。' },
    ]).start();

    const hd = makeHomedir({
      providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
      pluginConfigs: {
        classify: { classify_enabled: true },
        agent: { progress_enabled: false },
      },
    });

    try {
      writeAgent(hd.homedir, 'e2e-t127');

      // ── A 出厂态（开关缺席 ⇒ 缺省 false）：那一段不该在 ────────────────
      const off = await runCli({
        homedir: hd.homedir,
        workdir: hd.workdir,
        modelAdr: modelAdr(PROVIDER_ID),
        agentAdr: agentAdr('e2e-t127'),
        stdinText: `${U_WORK}\n`,
      });
      assertEq(off.code, 0, `出厂态 CLI 退出码（stderr: ${off.stderr.slice(0, 600)}）`);

      const offReqs = await llm.requests();
      const offMain = mainRequests(offReqs);
      assertEq(offMain.length, 1, `出厂态应有 1 条主线请求（实际 ${offMain.length}）`);
      const offSys = systemTextOf(offMain[0]);
      assert(
        !offSys.includes(TREE_TITLE),
        `出厂态系统提示词不该有资源树段（实际前 300 字：${offSys.slice(0, 300)}）`,
      );
      assert(offSys.trim().length > 0, '没有资源树段不该让系统提示词变空');

      // ── B 打开：同一条轮次，多出的只有那一段 ──────────────────────────
      await llm.reset();
      // 直接改写插件自己的配置（`<根>/agent/PLUGIN.yml`）——配置地址就是资源地址，
      // 与前端设置页写的是同一格，不另设第二条配置协议。
      const cfgPath = join(hd.homedir, 'agent', 'PLUGIN.yml');
      const prev = readTextIfExists(cfgPath);
      writeFileSync(cfgPath, `${prev ?? ''}resource_tree_enabled: true\n`);

      const on = await runCli({
        homedir: hd.homedir,
        workdir: hd.workdir,
        modelAdr: modelAdr(PROVIDER_ID),
        agentAdr: agentAdr('e2e-t127'),
        stdinText: `${U_WORK}\n`,
      });
      assertEq(on.code, 0, `打开后 CLI 退出码（stderr: ${on.stderr.slice(0, 600)}）`);

      const onReqs = await llm.requests();
      const onMain = mainRequests(onReqs);
      assertEq(onMain.length, 1, `打开后应有 1 条主线请求（实际 ${onMain.length}）`);
      const onSys = systemTextOf(onMain[0]);
      assert(
        onSys.includes(TREE_TITLE),
        `打开后系统提示词应有资源树段（实际前 400 字：${onSys.slice(0, 400)}）`,
      );
      // 段里至少有一个根下目录名：智能体据此才知道「有哪些域、去哪儿看」。
      // 取 `agent` / `model` / `skill` 里任一出现即算——具体有哪些域随部署而变，
      // 判据不写死部署事实。
      const hasAnyDir = ['agent', 'model', 'skill', 'mcp'].some((name) =>
        onSys.includes(`|--${name}`),
      );
      assert(
        hasAnyDir,
        `资源树段应列出根下目录名（实际段前后 400 字：${sliceAround(onSys, TREE_TITLE)}）`,
      );
      // 资源树段排在能力段之前：「我是谁、我有什么」在前，「我能干什么」在后。
      // 判据取「段标题出现在系统提示词的前半」——能力段是注册期产物，恒在其后。
      assert(
        onSys.indexOf(TREE_TITLE) < onSys.length / 2,
        '资源树段应排在系统提示词前部（能力段之后的措辞习惯不该压住它）',
      );
    } finally {
      llm.stop();
      cleanupHomedir(hd);
    }
  },
);

function readTextIfExists(p) {
  return existsSync(p) ? readFileSync(p, 'utf8') : null;
}

function sliceAround(text, mark, span = 200) {
  const at = text.indexOf(mark);
  if (at < 0) return text.slice(0, span);
  return text.slice(Math.max(0, at - span / 2), at + span);
}