import './_selfrun.mjs';
// T125 真实群聊收束判定的纯函数夹具：null/working/stale 不得被当成完成。
import {
  assert, assertEq, defineCase,
} from '../helpers.mjs';
import { progressIssue, settlementIssues } from '../real-group-observe.mjs';

const LEAD = 'vap://agent/lead';
const DESIGNER = 'vap://agent/designer';

const member = (address, progress) => ({ principal: { principal_adr: address }, progress });
const snapshot = (progressByAddress) => ({
  members: Object.entries(progressByAddress).map(([address, progress]) => member(address, progress)),
});
const states = () => new Map();

export default defineCase('T125 真实群聊严格收束判定', async () => {
  assertEq(progressIssue(member(LEAD, null)), null);
  assertEq(progressIssue(member(LEAD, { status: 'working', text: '正在处理' })), 'working');
  assertEq(progressIssue(member(LEAD, { status: 'streaming', text: '' })), 'streaming');
  assertEq(progressIssue(member(LEAD, { status: 'idle', text: '已回复' })), null);
  assertEq(progressIssue(member(LEAD, { status: 'error', text: '失败' })), null);
  assertEq(progressIssue(member(LEAD, { status: 'idle', text: '上一轮已中断' })), 'interrupted');

  const notStarted = settlementIssues(snapshot({ [LEAD]: null }), states(), [LEAD], { [LEAD]: 9 }, 9);
  assert(notStarted.some((issue) => issue.includes('not-started')), 'null 进度不能算已运行');

  const running = settlementIssues(
    snapshot({ [LEAD]: { status: 'working', text: '正在处理' } }),
    states(), [LEAD], { [LEAD]: 9 }, 9,
  );
  assert(running.some((issue) => issue.includes('working')), 'working 必须阻塞收束');

  const interrupted = settlementIssues(
    snapshot({ [LEAD]: { status: 'idle', text: '上一轮已中断' } }),
    states(), [LEAD], { [LEAD]: 9 }, 9,
  );
  assert(interrupted.some((issue) => issue.includes('interrupted')), 'stale 中断不能算成功');

  const watermark = settlementIssues(
    snapshot({ [LEAD]: { status: 'idle', text: '已回复' } }),
    states(), [LEAD], { [LEAD]: 8 }, 9,
  );
  assert(watermark.some((issue) => issue.includes('watermark')), '水位未覆盖末条必须阻塞');

  const observed = states();
  const active = snapshot({
    [LEAD]: { status: 'idle', text: '已回复' },
    [DESIGNER]: { status: 'working', text: '正在处理' },
  });
  const first = settlementIssues(active, observed, [LEAD, DESIGNER], { [LEAD]: 9, [DESIGNER]: 7 }, 9);
  assert(first.some((issue) => issue.includes(DESIGNER)), '运行中的设计师必须阻塞');
  const done = snapshot({
    [LEAD]: { status: 'idle', text: '已回复' },
    [DESIGNER]: { status: 'idle', text: '已回复' },
  });
  const second = settlementIssues(done, observed, [LEAD, DESIGNER], { [LEAD]: 9, [DESIGNER]: 9 }, 9);
  assertEq(second.length, 0, '明确终态、水位覆盖后应可进入静默窗口');
});
