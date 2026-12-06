// 真实群聊入口共用的收束判定。
//
// `progress=null` 只表示这个成员还没跑过，`working/streaming` 表示仍在执行；
// chat 的 stale 读投影会把超时 working 改写成 `idle + 上一轮已中断`，也不能算成功。
// 只有**确实运行过**的预期成员到达明确终态、水位覆盖末条，才允许进入静默窗口。

export function progressIssue(member) {
  const progress = member?.progress;
  if (!progress) return null; // 尚未参与；是否必须运行由 expected 集合另行要求。
  if (progress.text === '上一轮已中断') return 'interrupted';
  if (progress.status === 'idle' || progress.status === 'error') return null;
  return progress.status || 'unknown';
}

/**
 * 返回阻塞原因数组；空数组表示可以开始/继续计算静默窗口。
 *
 * @param {object} snapshot chat.snapshot
 * @param {Map<string, {ran:boolean, terminal:boolean}>} states 跨轮观察状态
 * @param {string[]} expected 本轮预期参与的 agent 地址
 * @param {Record<string, number>} watermarks 各成员已读到的水位
 * @param {number} lastSeq 房间末条 seq
 */
export function settlementIssues(snapshot, states, expected, watermarks, lastSeq) {
  const issues = [];
  for (const address of expected) {
    const member = snapshot.members.find((item) => item.principal.principal_adr === address);
    if (!member) {
      issues.push(`${address}:not-a-member`);
      continue;
    }
    const state = states.get(address) ?? { ran: false, terminal: false };
    const progress = member.progress;
    if (progress && progress.status !== 'idle') state.ran = true;
    if (progress && (progress.status === 'idle' || progress.status === 'error')) {
      state.ran = true;
      state.terminal = progress.text !== '上一轮已中断';
    }
    if (progressIssue(member)) state.terminal = false;
    states.set(address, state);
    if (!state.ran) {
      // 主控与人的消息之后应至少运行；其它预期角色由调用方在看到派活后加入 expected。
      issues.push(`${address}:not-started`);
    } else if (!state.terminal) {
      issues.push(`${address}:${progressIssue(member) ?? 'no-terminal-progress'}`);
    }
    if ((watermarks[address] ?? 0) < lastSeq) {
      issues.push(`${address}:watermark-${watermarks[address] ?? 0}<${lastSeq}`);
    }
  }
  return issues;
}

export function describeMembers(snapshot) {
  return snapshot.members.map((member) => ({
    address: member.principal.principal_adr,
    status: member.progress?.status ?? null,
    text: member.progress?.text ?? null,
    updatedAt: member.progress?.updated_at ?? null,
  }));
}
