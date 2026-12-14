// T27 审批与恢复（原 `ask_user` 回填）—— **已退役**（结构化提问工具已物理删除）。
//
// 原判据：`ask_user` 在 interactive 模式返回 `needs_interaction` + `prompt`，
// 本轮停在 `user_prompt(waiting_user_action)`；用户经 `agent.answer` 回填，
// 续写同一轮且不重开用户格，答案出现在第二次模型请求的工具结果里。
//
// 退役原因：唯一生产触发点 `ask_user` 已随工具面精简整体移除（实现、端口绑定、
// 能力行与声明基线一并删除）。该用例无法改成等价断言而不制造一个测试专用工具
// ——那会把「能力已退场」掩盖成「仍有一条提问判据」。
//
// 现由谁承接：
// - 审批卡（同样产出 `user_prompt(waiting_user_action)`）与节点动作恢复路径由
//   `t78-approval-gate-vdfs.mjs` 覆盖：`approve` 后真实执行、同一轮续写、事实落格；
// - 子智能体冒泡 `needs_interaction` 的覆盖留在 agent 插件单测与多智能体用例里。
//
// 文件名以下划线开头 ⇒ 不被 `e2e/run-tests.mjs` 发现（与 `_retired-t41-*` 同一条
// 发现规则）。保留此文件只为把退役事实留在「该用例处」；不要恢复，也不要改成
// 更弱的断言。
