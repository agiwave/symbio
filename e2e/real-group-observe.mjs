// 真实群聊入口共用的收束判定。
//
// 群聊不上报成员进度：一轮是否结束只看**水位**。水位覆盖房间末条 ⇒ 该成员已处理
// 到最新消息；落后 ⇒ 尚未开始或仍在处理，都阻塞收束。水位是成员自己的读数，与
// 任务进度（`task.progress`）是两件事，不在这里混用。

/**
 * 返回阻塞原因数组；空数组表示可以开始/继续计算静默窗口。
 *
 * @param {object} snapshot 房间快照（`vdfs.read <room>` 的工作区投影）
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
    const watermark = watermarks[address] ?? 0;
    if (lastSeq === 0 || watermark >= lastSeq) {
      state.ran = true;
      state.terminal = true;
    } else {
      state.terminal = false;
      if (watermark > 0) state.ran = true;
      issues.push(`${address}:watermark-${watermark}<${lastSeq}`);
    }
    states.set(address, state);
  }
  return issues;
}

export function describeMembers(snapshot) {
  return snapshot.members.map((member) => ({ address: member.principal.principal_adr }));
}
