---
kind: design
id: crates/symbio-plugin-vdfs/README
title: VDFS 插件
status: active
created: 2026-09-16
lists: [vdfs-files=owner]
impl: done
---

# VDFS 插件

**大模型的地址工具包**——把地址空间上的那组动作用 `vdfs_*` 工具交给模型。
**它不是路由层**：地址就是路由，容器按地址首段把动作交给属主，中间没有转发层，
因此全仓没有 `vdfs/<地址>` 这条入口段；它也不持有拓扑、不认识任何资源与挂载点。

机制规范（权威、跨模块）在 [`docs/003-design/009-VDFS规范.md`](../../docs/003-design/009-VDFS规范.md "DE-009-VDFS规范")；
本文件只写插件自身的落位。

## 一棵树的两半，各自归谁

判别只有一条：**地址是否落在方案根之下**（`vap://…`）。但是判别与落地**都不在本插件**：

| 半 | 地址形态 | 落点（owner） |
|----|----------|------|
| 虚拟半 | `vap://` · `vap://<子挂载>/…` | 组合容器（`crates/symbio-plugin-composite/src/vdfs.rs`）：按首段分发、回答根、统一回填条目地址 |
| 物理半 | `README.md`（工作目录相对） · `/docs`（文件系统绝对：POSIX 根 / Windows 盘根） · `<盘符>:/tmp/a.txt`（绝对） | `symbio-providers::disk`（磁盘读写 + 路径守卫），容器与工具链**共用同一份实现** |

`vap://` 下有多少子目录、叫什么，由容器与各 provider 的注册决定——新增一类资源
不需要改动本插件任何一行。

## 两条链路，同一批 provider

前端与 LLM 消费**同一批**注册的挂载 provider，因此不存在「前端支持而 LLM 不支持」的资源；
差异只在呈现——前端拿域响应原样渲染，工具在 `execute` 内封装。工具集是动作的**子集**：
递归 `tree` 只保留宿主协议供命令面板等组合查询使用；`watch` / `unwatch` 不经 LLM 工具暴露，
实时订阅归宿主前端，其它动作由详情 `actions` 声明后按需触发。

**操作与工具清单以 [docs/004-ref/006-当前事实表.md](../../docs/004-ref/006-当前事实表.md "RE-006-当前事实表") §3 为准**（动作闭集是
`crates/symbio-platform/src/contract` 各动作模块的 `ACTION_KEY`；工具集完整性由 `tools/mod.rs` 的
`tools_cover_all_ops` 测试锁死）——本 README 不抄那份会漂移的清单。

## 模块分工

<!-- list:vdfs-files owner -->

| 文件 | 职责 |
|------|------|
| `fs.rs` | `UnifiedFs`——工具链路的门面：按「是否落在方案根之下」分流，虚拟半交容器、物理半交 `providers::disk` |
| `actions.rs` | 动作实现：`list` / `tree` / `edit` / `search` 等组合与事件投递（本插件被直接寻址时才由 `route` 用到） |
| `physical`（别名） | 物理文件层已迁出：实现住 `symbio-providers/src/disk.rs`，容器与工具链共用 |
| `tools/fs.rs` | `ToolFs`：工具链路的权限闸、审计与统一 FS 调用 |
| `response.rs` | tree / edit / search 的组合响应与截断提示 |
| `plugin.rs` | 插件装配（`route` 分发 + `traverse` 注册工具） |
| `tools/` | LLM 工具端口执行体（表驱动同形工具 + 独立呈现工具） |

## 关键不变量

- **能力判据只认访问位**（`r`/`w`/`l`/`t`）；`is_dir` = `access.list`。
- **变更投递不经本插件**：provider 回调由访问层接到事件总线
 （`actions::event_bus_sink`），少一跳、少一个长驻任务。
- **隐藏是机制级**：`VdfsNode.hidden` —— 列表不出现、可达性不变。
- **路径守卫**：物理层默认限定当前工作区，黑名单与宿主保护根在读、列、`stat` 和所有变更上
  统一拒绝；解析符号链接后复验（防链接逃逸）；写路径拒绝符号链接。绝对地址仍是合法语法，
   但不等于工作区外授权。Windows `canonicalize` 的 `\\?\` 前缀在比较前剥掉
  （`normalize_for_comparison`）。
- **物理层策略与形状**：`FsPolicy` = `forbidden_paths` 黑名单 + 默认开启的
  `workspace_only` / `allowed_roots`；LLM 链路对**工作目录之外的变更尝试**记一条告警
  （`tools/fs.rs::audit_outside_workdir`），默认由物理层拒绝；相对地址恒在工作目录内，不记读；
 读上限 10MB、列目录上限 2000 项、非 UTF-8 名称跳过；`list` 目录在前、各自按名
 升序，文件 `rw` / 目录 `wlt`；图片扩展名映射为 `binary = true` + MIME，`read`
 返回 base64（多模态）。
- **组合操作只写一次**：资源提供方只实现原子动作，`edit` / `search`
 由访问层组合（`actions::edit_via` / `actions::search_via`）——读改写、遍历过滤属组合
 逻辑，放资源侧会逼每个实现方重复实现；前端协议入口与 LLM 工具链路共用同一份
 实现，`VdfsEditResponse` / `VdfsSearchResult` 因此属于访问层响应。递归 `tree` 的 BFS
 只保留宿主协议，不进入 LLM 工具面。

## 关联

- 机制规范：[VDFS 规范](../../docs/003-design/009-VDFS规范.md "DE-009")
- 前端页面规范：[ADR 前端页面规范](../../docs/003-design/010-ADR前端页面规范.md "DE-010")
- 纯接口（域类型 + 路径词法 + 错误）：`symbio_platform::kernel::vdfs`
- 动作调用与错误转换：`symbio_platform::sdk::vdfs::action`
- 变更订阅与广播：`symbio_platform::sdk::vdfs::changes`
- 虚拟层拓扑（容器聚合 + 注册为根）：`../composite/README.md`
