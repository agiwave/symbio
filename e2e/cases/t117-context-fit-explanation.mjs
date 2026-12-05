import './_selfrun.mjs';
// T117 上下文裁剪解释：后端把真实裁剪结果写进终答事实，重建读面可直接消费。
//
// 判据不读内存、不重算预算：只从真实 CLI 一轮留下的 WAL 终答载荷取 section_fit，
// 核对保留/裁剪计数与被裁来源的 token 成本，并拒绝任何正文字段混入解释。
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
  readFileSyncSafe,
  dialogFaceOff,
  waitFor,
} from '../helpers.mjs';
import { join } from 'node:path';

const AID = 'e2e-t117';

export default defineCase(
  'T117 上下文裁剪解释：终答事实携带来源与成本，不携带上下文正文',
  async () => {
    const llm = await new MockLlm([
      { id: 'final', match: '裁剪解释', content: '回答完成。' },
    ]).start();
    const hd = makeHomedir({
      providers: [
        {
          id: PROVIDER_ID,
          config: providerConfig(llm.port, { max_context_tokens: 512 }),
        },
      ],
      pluginConfigs: dialogFaceOff(),
    });

    try {
      const result = await runCli({
        homedir: hd.homedir,
        workdir: hd.workdir,
        message: '请验证裁剪解释',
        modelAdr: modelAdr(PROVIDER_ID),
        agentAdr: agentAdr(AID),
      });
      assertEq(result.code, 0, `CLI 退出码（stderr: ${result.stderr.slice(0, 600)}）`);

      const events = readFileSyncSafe(join(hd.homedir, 'agent', AID, 'v2-events.wal'))
        .split('\n')
        .filter(Boolean)
        .map((line) => JSON.parse(line));
      const finals = events.filter((event) => event.kind === 'chat.assistant.final');
      assertEq(finals.length, 1, '一轮只应落一条终答事实');
      const fit = finals[0].payload?.context?.section_fit;
      assert(fit, `小上下文窗口必须真实裁剪并交出解释：${JSON.stringify(finals[0].payload?.context)}`);
      assert(Number.isInteger(fit.kept_sections) && fit.kept_sections >= 0, '保留段数必须是非负整数');
      assert(fit.dropped_sections.length > 0, `至少应裁掉一个来源：${JSON.stringify(fit)}`);
      assertEq(
        fit.over_tokens,
        Math.max(0, fit.demanded_tokens - fit.budget_tokens),
        '超界成本由需求与预算直接给出',
      );
      for (const dropped of fit.dropped_sections) {
        assertEq(
          Object.keys(dropped).sort().join(','),
          'slot,tokens',
          `被裁来源只允许名称与成本：${JSON.stringify(dropped)}`,
        );
        assert(typeof dropped.slot === 'string' && dropped.slot.length > 0, '来源槽位必须有名字');
        assert(Number.isInteger(dropped.tokens) && dropped.tokens >= 0, '来源成本必须是非负整数');
      }
      assert(!JSON.stringify(fit).includes('请验证裁剪解释'), '解释不得泄漏用户正文');
      assert(!JSON.stringify(fit).includes('回答完成。'), '解释不得泄漏模型正文');
    } finally {
      llm.stop();
      cleanupHomedir(hd);
      await waitFor(() => !process.getActiveResourcesInfo().includes('ProcessWrap'), {
        what: 'CLI / mock-llm 子进程退出',
      });
    }
  },
);
