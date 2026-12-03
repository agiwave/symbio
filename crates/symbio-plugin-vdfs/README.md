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

**文件系统本身**——对前端、对大模型的统一资源与数据访问层（Virtual Dynamic File System）。
本插件不含任何资源语义、不持有拓扑：不认识会话/模型/设置，不认识挂载点，
只认识「根 provider + 全路径」。虚拟根归组合容器所有（见 `../composite/README.md`）。

机制规范（权威、跨模块）在 [`docs/003-design/009-VDFS规范.md`](../../docs/003-design/010-VDFS前端页面规范.md "DE-010-VDFS前端页面规范")；
本文件只写插件自身的落位。

## 一棵树的两半

判别只有一条：**规范化后的地址是否以 `.vdfsv2` 打头**。除此之外没有任何分流规则。

| 层 | 地址形态 | 落点 |
|----|----------|------|
| 虚拟层 | `.vdfsv2` · `.vdfsv2/<子目录>/…` | 容器注册的各 provider 组合视图 |
| 物理层 | `README.md`（工作目录相对） · `/docs`（文件系统绝对：POSIX 根 / Windows 盘根） · `<盘符>:/tmp/a.txt`（绝对） | 磁盘真实文件（`physical.rs`） |

`.vdfsv2` 下有多少子目录、叫什么，由容器与各 provider 的注册决定——新增一类资源
不需要改动本插件任何一行。

## 两条链路，同一批 provider

前端与 LLM 消费**同一批**注册的挂载 provider，因此不存在「前端支持而 LLM 不支持」的资源；
差异只在呈现——前端拿域响应原样渲染，工具在 `execute` 内封装。工具集是操作的**子集**：
递归 `tree` 只保留宿主协议供命令面板等组合查询使用；`watch` / `unwatch` / `action` 不经 LLM 工具暴露，
实时订阅归宿主前端，动作由详情 `actions` 声明后按需触发。

**操作与工具清单以 [docs/004-ref/006-当前事实表.md](../../docs/004-ref/006-当前事实表.md "RE-006-当前事实表") §3 为准**（动作闭集是
`crates/symbio-platform/src/contract/mod.rs` 的 `ACTION_VDFS_*` 常量；工具集完整性由 `tools/mod.rs` 的
`tools_cover_all_ops` 测试锁死）——本 README 不抄那份会漂移的清单。

## 模块分工

<!-- list:vdfs-files owner -->

| 文件 | 职责 |
|------|------|
| `fs.rs` | `UnifiedFs`——**唯一的地址翻译点**，`.vdfsv2`/物理分流 |
| `host.rs` | 访问层：取根 / 翻译操作 / 树遍历 / 事件投递 |
| `physical.rs` | 物理文件层（磁盘读写 + 路径守卫） |
| `provider.rs` | `ToolVdfs` 封装 provider（工具链路） |
| `protocol.rs` | 线路信封（`vdfs/*` 请求响应 + `VDFS_OPS`） |
| `plugin.rs` | 插件装配（`route` 分发 + `traverse` 注册工具） |
| `tools/` | LLM 工具端口执行体（表驱动同形工具 + 独立呈现工具） |

## 关键不变量

- **能力判据只认访问位**（`r`/`w`/`l`/`t`）；`is_dir` = `access.list`。
- **变更投递不经本插件**：provider 回调由访问层接到事件总线
 （`host::event_bus_sink`），少一跳、少一个长驻任务。
- **隐藏是机制级**：`VdfsNode.hidden` —— 列表不出现、可达性不变。
- **路径守卫**：物理层默认限定当前工作区，黑名单与宿主保护根在读、列、`stat` 和所有变更上
  统一拒绝；解析符号链接后复验（防链接逃逸）；写路径拒绝符号链接。绝对地址仍是合法语法，
   但不等于工作区外授权。Windows `canonicalize` 的 `\\?\` 前缀在比较前剥掉
  （`normalize_for_comparison`）。
- **物理层策略与形状**：`FsPolicy` = `forbidden_paths` 黑名单 + 默认开启的
  `workspace_only` / `allowed_roots`；LLM 链路对**工作目录之外的变更尝试**记一条告警
  （`provider.rs::audit_outside_workdir`），默认由物理层拒绝；相对地址恒在工作目录内，不记读；
 读上限 10MB、列目录上限 2000 项、非 UTF-8 名称跳过；`list` 目录在前、各自按名
 升序，文件 `rw` / 目录 `wlt`；图片扩展名映射为 `binary = true` + MIME，`read`
 返回 base64（多模态）。
- **组合操作只写一次**：`VdfsProvider` 只含原子操作，`edit` / `search`
 由访问层组合（`host::edit_via` / `host::search_via`）——读改写、遍历过滤属组合
 逻辑，放 trait 里会逼每个实现方重复实现；前端协议入口与 LLM 工具链路共用同一份
 实现，`VdfsEditResponse` / `VdfsSearchResult` 因此属于访问层形状。递归 `tree` 的 BFS
 只保留宿主协议，不进入 LLM 工具面。

## 关联

- 机制规范：[`docs/003-design/009-VDFS规范.md`](../../docs/003-design/010-VDFS前端页面规范.md "DE-010-VDFS前端页面规范")
- 前端页面规范：[`docs/003-design/010-VDFS前端页面规范.md`](../../docs/003-design/010-VDFS前端页面规范.md "DE-010-VDFS前端页面规范")
- 纯接口（trait + 域类型）：`symbio_platform::kernel::vdfs`
- symbio 桥（上下文注入 / 错误翻译）：`symbio_platform::kernel::vdfs::host`
- 虚拟层拓扑（容器聚合 + 注册为根）：`../composite/README.md`
