import './_selfrun.mjs';
// T125 真实群聊收束判定的纯函数夹具：水位没覆盖末条就不得当成完成。
import {
  assert, assertEq, defineCase,
} from '../helpers.mjs';
import { settlementIssues } from '../real-group-observe.mjs';

const LEAD = 'vap://agent/lead';
const DESIGNER = 'vap://agent/designer';

const member = (address) => ({ principal: { principal_adr: address } });
const snapshot = (addresses) => ({ members: addresses.map(member) });
const states = () => new Map();

export default defineCase('T125 真实群聊严格收束判定', async () => {
  const notStarted = settlementIssues(snapshot([LEAD]), states(), [LEAD], {}, 9);
  assert(notStarted.some((issue) => issue.includes('watermark-0<9')), '未覆盖水位不能算已运行');

  const running = settlementIssues(snapshot([LEAD]), states(), [LEAD], { [LEAD]: 7 }, 9);
  assert(running.some((issue) => issue.includes('watermark-7<9')), '水位落后必须阻塞收束');

  const settled = settlementIssues(snapshot([LEAD]), states(), [LEAD], { [LEAD]: 9 }, 9);
  assertEq(settled.length, 0, '水位覆盖末条后应可进入静默窗口');

  const missing = settlementIssues(snapshot([]), states(), [LEAD], { [LEAD]: 9 }, 9);
  assert(missing.some((issue) => issue.includes('not-a-member')), '预期成员不在房间必须阻塞');

  const active = snapshot([LEAD, DESIGNER]);
  const observed = states();
  const first = settlementIssues(active, observed, [LEAD, DESIGNER], { [LEAD]: 9, [DESIGNER]: 7 }, 9);
  assert(first.some((issue) => issue.includes(DESIGNER)), '运行中的设计师必须阻塞');
  const second = settlementIssues(active, observed, [LEAD, DESIGNER], { [LEAD]: 9, [DESIGNER]: 9 }, 9);
  assertEq(second.length, 0, '水位覆盖后应可进入静默窗口');
});
