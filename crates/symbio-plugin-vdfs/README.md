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
**它不是路由层**：地址就是路由，容器按地址首段把动作交给属主；调用方不需要额外
入口段。它不持有拓扑、不认识任何资源与挂载点。

机制规范（权威、跨模块）在 [`docs/003-design/009-资源树规范.md`](../../docs/003-design/009-资源树规范.md "DE-009-资源树规范")；
本文件只写插件自身的落位。

## 按协议分派，各自归谁

地址协议在 `src/protocols/` 判定一次，三条实现回答同一组 VDFS 动作形状：

| 协议 | 地址形态 | 落点（owner） |
|---|---|---|
| http | `http://` · `https://` | `protocols/http.rs`：只读 GET，SSRF / DNS / 重定向与 `web_search` 共用 `symbio_providers::net`；其它动作显式拒绝 |
| vap | `vap://` · `vap://<子挂载>/…` | `protocols/vap.rs` → parent（组合容器 `crates/symbio-plugin-composite/src/vdfs.rs`）：按首段分发、回答根、回填条目地址 |
| local（缺省） | `README.md`（工作目录相对） · `/docs`（文件系统绝对） · `<盘符>:/tmp/a.txt` | `protocols/local.rs` → `symbio-providers::disk`（磁盘读写 + 路径守卫），容器与工具链共用 |

`vap://` 下有什么由容器与 provider 注册决定；新增协议（ftp / s3 / …）加一个
`AddressKind` 分支和一个实现方并挂到 Router 上，工具层与前端链路不变。
URL 的 scheme 判定**早于** VDFS 路径规范化——`//`、query、fragment 对 URL 有意义，
不能被文件路径规则折叠或当成 `..` 穿越拒绝。

## 节点自述契约（`contract`）

节点契约是**节点自身 schema 的三个投影**，不是三份独立声明；它住在 `schema.contract`
（节点只有一个 `schema` 键，呈现定义与契约分区共存）：

| 面 | 在 `schema.contract` 里的位置 | 回答 | 能力位 |
|---|---|---|---|
| `own` | `contract.own`（自身属性 JSON Schema） | 这个节点**自身**允许有哪些可写属性 | 无（恒可读） |
| `body` | `contract.body`（正文 Schema 或 `$ref`） | 正文长什么样 | `r` / `w` |
| `children` | `contract.children`（子节点 Schema 或 `$ref`） | 子节点长什么样 | `l` |

`body` 与 `children` 在逻辑上都是 `own` 的属性（「这个节点有一条正文」「有一批子节点」）。
分面声明而不嵌套成一份完整 JSON Schema，是为了不重复机制的公共字段
（`name` / `access` / `size` / `updated_at` …——它们由 `VdfsNode` 一处定义、所有节点同形）、
让各面被各自的消费者按需取用（`children` 面只给面名，`body` 面给正文契约，`own` 面给写约束），
以及保住 `$ref` 的粒度。因此 **`own` 面只声明差异**：这个 provider 接受什么 `kind`、
什么 `ext`、有没有额外可写属性。

**`kind` 不是特殊字段**：它是 `own.properties.kind` 的一个 enum 值（`file` / `dir`），
写入时作为 `content.attrs.kind` 提交。建目录因此不需要独立动作——它是同一次
`vdfs.write` 的另一种载荷。

契约**从属于能力，不是能力的来源**：`VdfsAccess` 是权限门，契约是门牌。只读目录有
`children` 而无 `w`，盲写目录有 `body` 而无 `l`——机制因此不从契约推断访问位，只允许
审计判「声明了契约却没有对应访问位」这种自相矛盾。

**某一面可以是引用**：`{"$ref": "<地址>", "bytes": N}`。契约正文住在一个普通可读节点里
（约定段名 `_schema`，`hidden`——它是文档不是数据），模型需要时用 `vdfs_read` 取。
引用换来两件事：高频写入点不必每次读节点都付一遍正文的上下文费；地址恒指最新，
不会出现「模型手里是上一轮读到的旧副本」。内联还是引用由 **provider** 决定（它最懂
自己的契约多大），机制只透传并校验地址可解析；机制**不做超阈值截断**——残缺的 schema
会让模型按一半规则写对一半。

三处协同（缺一不可）：

- `vdfs_read` 的 **`children` 面**每项带 `access`（能力位 `r`/`w`/`l`/`t`，模型据此知道能改哪些项）、
  `description`（压成一行、80 字符截断）、`contract`（**只报面名** `["own","body","children"]`，
  绝不内联正文——children 是最热路径）；`title` 与 `name` 不同时另带，`deletable` 只在否定时出现；
- `vdfs_read` 的 **`node` 面**给完整节点：小契约内联，大契约是 `{"$ref": …}`（全文在
  `node.schema.contract`）；
- `vdfs_write` 的 `kind` 写进 `content.attrs.kind`（`file` 缺省 / `dir`），`dir` 不带正文。

**读只有一个工具。** `vdfs_stat` / `vdfs_list` / `vdfs_read` 曾各占一个：模型拿到一个地址时
并不知道它是「像文档一样有正文」还是「像目录一样有子项」，只能先猜一次、错了再换一个，
于是每读一个陌生地址平均两次往返。现在 `vdfs_read` 一次调用给三面——`node`（自述）、
`children`（子项）、`body`（正文）——缺省按访问位给（恒给 `node`、`l` 位给 `children`、
`r` 位给 `body`）。LLM 工具面只留常用参数（`path` / `offset` / `max_lines` / `ignore`）；
契约层的 `parts` 收窄与 `children` 窗口（`limit` / `before` / `with_hidden`）供前端与
内部调用使用，不展开成工具参数。

## 两条链路，同一批 provider

前端与 LLM 消费**同一批**注册的挂载 provider，因此不存在「前端支持而 LLM 不支持」的资源；
差异只在呈现——前端拿域响应原样渲染，工具在 `execute` 内封装。工具把资源树原语与访问层
组合操作投影给模型：递归树由调用层逐层读 `children` 组合（前端 `walkAdr`）；provider 自持
动作与实时订阅由前端按节点自述触发，不自动变成模型工具。

**操作与工具清单以 [docs/004-ref/006-当前事实表.md](../../docs/004-ref/006-当前事实表.md "RE-006-当前事实表") §3 为准**（动作闭集是
`crates/symbio-platform/src/contract` 各动作模块的 `ACTION_KEY`；工具集完整性由 `tools/mod.rs` 的
`tools_cover_all_ops` 测试锁死）——本 README 不抄那份会漂移的清单。

## 机制阈值（单一 owner）

三个数值口径各只有一个定义处，前端 / 工具 / 容器看到同一个答案：

| 阈值 | 值 | 唯一 owner | 作用 |
|---|---|---|---|
| `LIST_SEARCH_MIN_ITEMS` | 8 | `symbio-providers/src/vdfs_answer.rs` | 条目数达到才置 `node.search`（实现方可用节点自报覆盖） |
| `MAX_CHILDREN_ENTRIES` | 2000 | `src/limits.rs` | `vdfs_read` 的 `children` 面回显给模型的条目上限（超出即 `truncated=true`） |
| `MAX_SEARCH_RESULTS` | 1000 | `src/limits.rs` | `vdfs_search` 单次匹配上限（`search_via` 截断，回执再复核一次） |

物理层的读上限（10MB）与列目录上限（2000 项）是 `symbio-providers::disk` 的实现细节，不属于这三个投影口径。

## 模块分工

<!-- list:vdfs-files owner -->

| 文件 | 职责 |
|------|------|
| `protocols/` | 协议层：唯一分类入口 + Http / Vap / Local 三个实现 + Router；新增协议只改这里 |
| `fs.rs` | `UnifiedFs`——薄门面：规范化入口与协议 Router，前端与工具共用 |
| `actions.rs` | 动作实现：`vdfs.read` / `vdfs.write` / `vdfs.delete` 分发与 `edit` / `search` 组合（本插件被直接寻址时才由 `route` 用到） |
| `limits.rs` | 机制阈值（`MAX_CHILDREN_ENTRIES` / `MAX_SEARCH_RESULTS`）的唯一 owner |
| `physical`（别名） | 物理文件层已迁出：实现住 `symbio-providers/src/disk.rs`，容器与工具链共用 |
| `tools/fs.rs` | `ToolFs`：工具链路的权限闸、审计与统一 FS 调用 |
| `response.rs` | tree / edit / search 的组合响应与截断提示 |
| `plugin.rs` | 插件装配（`route` 分发 + `traverse` 注册工具） |
| `tools/` | LLM 工具端口执行体（表驱动同形工具 + 独立呈现工具） |

## 关键不变量

- **读回包收尾只有一份**：节点自述兜底、条目地址回填、`ext` / `title` 兜底、隐藏过滤、
  检索阈值住在共享实现 `symbio_providers::finish_read_response`（条目地址规则
  `vdfs_item_addr` 同处），直连路径与容器路径共用同一份——此前两处各写一份，容器侧
  曾漏掉节点自述兜底。
- **能力判据只认访问位**（`r`/`w`/`l`/`t`）；`is_dir` = `access.list`。
- **变更投递不经本插件**：provider 回调由访问层接到事件总线
 （`actions::event_bus_sink`），少一跳、少一个长驻任务。
- **隐藏是机制级**：`VdfsNode.hidden` —— 列表不出现、可达性不变。
- **路径守卫**：物理层默认限定当前工作区，黑名单与宿主保护根在读/列、自述和所有变更上
  统一拒绝；解析符号链接后复验（防链接逃逸）；写路径拒绝符号链接。绝对地址仍是合法语法，
  但不等于工作区外授权。Windows `canonicalize` 的 `\\?\` 前缀在比较前剥掉
  （`normalize_for_comparison`）。
- **物理层策略与形状**：`FsPolicy` = `forbidden_paths` 黑名单 + 默认开启的
  `workspace_only` / `allowed_roots`；LLM 链路对**工作目录之外的变更尝试**记一条告警
  （`tools/fs.rs::audit_outside_workdir`），默认由物理层拒绝；相对地址恒在工作目录内，不记读；
  读上限 10MB、列目录上限 2000 项、非 UTF-8 名称跳过；`children` 目录在前、各自按名
  升序，文件 `rw` / 目录 `wlt`；图片扩展名映射为 `binary = true` + MIME，正文面返回
  base64（多模态）。
- **组合操作只写一次**：资源提供方只实现原子动作，`edit` / `search`
  由访问层组合（`actions::edit_via` / `actions::search_via`），只经 LLM 工具链路直调——
  读改写、遍历过滤属组合逻辑，放资源侧会逼每个实现方重复实现；`VdfsEditResponse` /
  `VdfsSearchResult` 因此属于访问层响应。递归树由调用层逐层读 `children` 组合
  （前端 `walkAdr`），不进入 LLM 工具面。

## 关联

- 机制规范：[VDFS 规范](../../docs/003-design/009-资源树规范.md "DE-009")
- 前端页面规范：[ADR 前端页面规范](../../docs/003-design/010-ADR前端页面规范.md "DE-010")
- 纯接口（域类型 + 路径词法 + 错误）：`symbio_platform::kernel::vdfs`
- 动作调用与错误转换：`symbio_platform::sdk::vdfs::action`
- 变更订阅与广播：`symbio_platform::sdk::vdfs::changes`
- 虚拟层拓扑（容器聚合 + 注册为根）：`../composite/README.md`
