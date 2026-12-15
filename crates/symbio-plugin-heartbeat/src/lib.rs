//! Heartbeat 插件 —— 智能体空闲后的**自主开轮调度**
//!
//! ## 它是什么
//!
//! 「智能体空闲达到间隔之后，自动把一条提示词交进这个智能体的收件箱」。本插件只回答
//! 「**什么时候**该开一轮」：间隔、按智能体 id 的确定性错峰、空闲基线、常驻扫描循环，
//! 加上配置的两个入口（VDFS 资源 `heartbeat/config` + 智能体选项栏那一行）。
//!
//! 「这次开轮是系统自己发起的」在事实源里的样子（触发 / 自检 / 欲 / 闸门四格）与
//! 运行参数的推导**不在本插件**：那是智能体存储所有者的写窗口纪律，住在
//! `crates/symbio-plugin-agent/src/transcript/autonomous.rs`，经收件箱写路径进入。
//!
//! ## 为什么是一个独立插件（而不是 agent 里的一个模块）
//!
//! 判据是  裁决一的三条，缺一都不成立：
//!
//! 1. **卸载单位**：能被运行期停用的东西才谈得上「可独立卸载」，而容器注册表的启停动词
//!    只认**一层插件目录**；拆出独立插件之前，它是 agent 里的一个模块，只能随 agent 整体启停。
//! 2. **第二个消费单位**：写标记的一方（本插件）与识别标记的一方（智能体写路径）分属两个
//!    插件，`meta.trigger` 这套词汇才是**共享**词汇，它的单点定义才住在 core。
//! 3. **分形**：清单里逐项进每一棵子树，故每个智能体各有一条自己的调度循环——与切片前
//!    「每个 `AgentPlugin` 实例各跑一条」数量相等。
//!
//! ## 它对世界只说三句话，全部走地址面
//!
//! | 一句 | 地址 | 用途 |
//! |---|---|---|
//! | 读清单 | `vdfs.read(agent, parts=[children])` | 智能体的 `status` / `updated_at` / `metadata`（含 `heartbeat` 子对象） |
//! | 开一轮 | `message.post(agent/<id>)` | 触发声明放信封 metadata 的 `trigger` 键，落格与入队由智能体侧完成 |
//! | 存设置 | `vdfs.write(agent/<id>)` | `metadata.heartbeat` 整块替换（浅合并按键） |
//!
//! 它不持有智能体插件实例，不认识事实源，也不认识智能体的运行时状态表（E-007 / E-009）。
//!
//! ## 域内分工
//!
//! | 文件 | 职责 |
//! |---|---|
//! | [`plugin`] | 插件本体：选项行贡献、配置资源路由、常驻循环的启动与停机 |
//! | [`scheduler`] | 扫描循环：tick、错峰、空闲基线、触发一次写入 |
//! | [`setting`] | `Agent.metadata.heartbeat` 那块数据的形状（本片写、智能体侧透传） |
//! | [`resource`] | `<根>/heartbeat/config` 的 VDFS 读写与校验（set / cancel） |
//! | [`option`] | 智能体选项栏那一行的声明（字段 + 子表单定义） |

mod option;
mod plugin;
mod resource;
mod scheduler;
mod setting;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
pub(crate) const PLUGIN_ID_HEARTBEAT: &str = "heartbeat";

// 装配声明：装在第几位、能不能被停用 / 卸载、是不是市场可选。
// 读侧是 `symbio_platform::deploy` 的投影函数；本 crate 是这条事实的唯一 owner。
symbio_plugin_api::submit_plugin_decl!(id: "heartbeat", order: 50, optional);
