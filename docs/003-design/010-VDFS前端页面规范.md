---
kind: design
id: DE-010-VDFS前端页面规范
title: VDFS 前端页面规范
status: active
created: 2026-09-13
lists: [vdfs-frontend-files=owner]
impl: done
deps: [DE-009-VDFS规范]
---

# VDFS 前端页面规范

范围：Symbio 前端的「三栏资源页」——一套 `vdfs` 动作驱动全部资源页的呈现
关联：
`docs/003-design/009-VDFS规范.md`（**机制规范，权威**：调用形状、访问位、协议动作、分层）、
`crates/symbio-platform/src/kernel/vdfs/`（域类型与路径工具）、
`crates/symbio-platform/src/contract/vdfs_*.rs`（动作契约）、
`crates/symbio-plugin-vdfs/src/response.rs`（组合动作响应形状）、
`packages/ui/src/schemas/vdfs.ts`（前端数据契约 + 动作常量）、
`packages/ui/src/services/vdfs.ts`（地址 + 动作 → 请求的机械翻译）、
`packages/ui/src/composables/useVdfs.ts`（页面逻辑）、
`packages/ui/src/views/VdfsView.vue`（页面装配）

> 本文件只写**前端页面规范**与**现行装配形态**（§7）。机制（调用形状、访问位、协议动作）
> 一律以 `009-VDFS规范.md` 为准，本文件不重复、不覆盖。凡与本文件冲突，以 `009-VDFS规范.md`
> 的机制条款为准。

---

## 1. 目标

**一个调用形状、一个页面、一处注册**——把「项目里所有的资源与数据」收敛为同一棵
虚拟树上的节点，让**前端与大语言模型用同一组动作、同一种寻址方式**访问，
从而让整个前端收敛为「通用资源状态查看 / 管理工具」：新增一类资源只需后端
新增一个在 `route` 上应答 vdfs 动作的插件，前端零页面开发。

**已达成**：`entities/*` 无任何路由——前后端只剩 `vdfs/<地址>` + 动作这一个资源协议，
新能力一律接入 VDFS。

不变量（承 `009-VDFS规范.md` §1，前端侧重申）：

1. **路径是唯一地址**：节点地址 = `<根>/<子目录>/<相对路径>`（前端口径，
 见 §3）。
2. **能力只看访问位**：前端**不得**按 `kind` 判定能力，只能依据 `access`（`r/w/l/t`）。
3. **ext 决定详情**：节点 `ext` 是前端选择详情渲染器的**唯一键**。
4. **前端零资源知识**：前端只持有 `ext → 渲染器` 这一张纯 UI 映射；**不得**硬编码
 资源类型清单、标签、**图标**、路径模板、能力开关。图标是后端主动注册的（§4.6）：
 挂载点与树的每一层都自带 `plugin_icon`，前端没有任何「名字 / `kind` → 图」的字典。
5. **实时靠订阅，禁止轮询**：列表刷新一律经事件总线 `vdfs` 频道 + `vdfs.watch`。

---

## 2. 分层与落点

### 2.1 后端

| 层 | 落点 | 说明 |
|---|---|---|
| 纯接口 | `crates/symbio-platform/src/kernel/vdfs/` | 域类型 + 路径工具 + 错误（无 trait） |
| SDK 动作服务 | `crates/symbio-platform/src/sdk/vdfs/action.rs` | 动作调用、响应解析与错误转换 |
| 变更服务 | `crates/symbio-platform/src/sdk/vdfs/changes.rs` | 订阅计数、变更广播与最长前缀匹配 |
| 动作契约 | `crates/symbio-platform/src/contract/vdfs_*.rs` | 一动作一模块；无参动作只保留模块的 `ACTION_KEY` 常量，不定义空结构体 |
| 组合响应 | `crates/symbio-plugin-vdfs/src/response.rs` | tree / edit / search 的响应形状与截断提示 |
| 动作与分流 | `crates/symbio-plugin-vdfs/src/actions.rs` + `fs.rs` | 按 ctx 动作分发、`<根>`/物理分流（UnifiedFs）+ 树遍历 + 事件投递 |
| 拓扑 | `crates/symbio-plugin-composite/src/vdfs.rs` | 容器在 `route` 上应答根语义：列表 = 对子插件发 `vdfs.stat` 探测（应答即暴露）→ 组合目录；`traverse` 中经根行 `put(CapabilityRow::mount_root(…))` 登记供 LLM 工具取根，并按同一判据为子插件派生挂载行（插件不自行注册） |
| LLM 工具 | `crates/symbio-plugin-vdfs/src/tools/*` | `vdfs_*` 工具 + `ToolFs`（权限闸、审计与统一 FS 调用） |
| 物理 / 虚拟实现 | `crates/symbio-plugin-vdfs/src/physical.rs`、各自持插件 | 物理磁盘（含路径守卫）、设置分区、会话等 |

### 2.2 前端

<!-- list:vdfs-frontend-files owner -->

| 文件 | 职责 |
|---|---|
| `schemas/vdfs.ts` | 数据契约 + 路径代数 |
| `services/vdfs.ts` | 地址 + 动作 → 请求的机械翻译（`callPlugin(vdfsRouteOf(addr), body, timeout, { metadata: { action } })`） |
| `composables/useVdfs.ts` | 页面逻辑（目录 / 选中 / 详情 / 实时）；**动作执行与后续效果单点**（`runAction` + `applyEffects`） |
| `registry/vdfsTypes.ts` | `ext → 渲染器标识`（零组件导入） |
| `registry/vdfsRenderers.ts` | `标识 → 组件`（唯一装配点） |
| `registry/messageTypes.ts` | 消息域的**入口名**（只做转发）：消费方与机制审计文案都指它，判定不住在这里 |
| `registry/messageFacts.ts` / `messagePresentation.ts` / `messageRouting.ts` | 消息域按职责分到的三块：`节点 → facets`（摊平与谓词）/ `facets → 呈现取值`（文案与折叠策略）/ `标识 → 组件`的登记表 |
| `registry/messageRenderers.ts` | `标识 → 组件`（唯一装配点，登记具体组件） |
| `registry/factory.ts` | 「标识 → 组件 + 兜底」注册表机制（上列两域各声明一次，机制只有一份） |
| `registry/vdfsIcons.ts` | 节点图标**只**读节点自报的 `plugin_icon`（SVG 白名单剪枝后渲染）+ 动作 / 字段图标的语义名映射（机制词汇，非资源词汇） |
| `components/common/Workbench.vue` | **三栏容器原语**（纯插槽装配，无数据逻辑）：左导航 + 中列表 + 右详情 |
| `components/common/VdfsCard.vue` | 资源卡片（中栏列表项的呈现件） |
| `components/vdfs/DetailShell.vue` | 详情渲染器公共外壳（标题 + 动作区 + 错误条） |
| `components/vdfs/rendererContract.ts` | 渲染器统一契约（所有渲染器共用的 props 一份接口） |
| `components/vdfs/*.vue` | form / text / agent / room / agent / message 等详情渲染器 |
| `components/vdfs/VdfsWorkbench.vue` | **VDFS 三栏工作台（全 App 唯一）**：绑定数据地址，自取左栏 / 中栏 / 详情 |
| `views/VdfsView.vue` | 路由宿主：浏览器地址 ↔ 数据地址换算 + 宿主件注入（返回键 / logo / 数据位置） |
| `router/index.ts` | `/vdfs/:dir(.*)*`（`MainLayout` 子路由；深链/返回键多级地址） |

**实时面只有一条通道**：`event_bus` 的 `vdfs` 频道 + `vdfs.watch` 登记（§6）。
消息是 `<根>/agent/<id>/message` 目录里的**文件**，流式输出 = 该文件内容的
**增长**（`updated` + `delta`）；会话运行态是会话节点 `<根>/agent/<id>` 的
`status`（`updated`，无 `delta` ⇒ 回读）。判据与推导见
[DE-005-协议规范](005-协议规范.md "DE-005-协议规范")
与 `crates/symbio-plugin-agent/src/docs/105-node-state-streaming.md`。

---

## 3. 地址模型：`<根>`

> **`<根>` 是运行期锚点，不是常量**：根名是后端 vdfs 插件的挂载规则，前端不写死
> （审计规则 S-010 强制）。启动期 `main.ts` 挂载前对裸 `vdfs` 发 `vdfs.root` 拿根地址
> 登记进 `schemas/vdfsRoot`（全前端唯一持有地），路径代数与换算一律读锚点。
> 后端改挂载名，前端零改动。未引导（引导失败）时锚点为空串——判虚拟恒假，
> 页面降级为只剩物理半，可诊断而不报错。

### 3.1 前端口径

前端以 **`<根>` 为虚拟根**，地址形如：

```
<根> # 首页地址：子目录清单（左栏导航同源）
<根>/agent # 会话目录的列表（下一级）
<根>/agent/<id> # 会话详情
<根>/plugin_manager/appearance # 设置分区
```

这与大语言模型侧 `ToolFs` 的**虚拟地址根**（`UnifiedFs` 的 `VDFS_ADDR_ROOT`，
方案前缀 `<根>`）**同源**：前端与 LLM 因此使用**同一种寻址方式**（`009-VDFS规范.md`
不变量 5 的落地）。

### 3.2 与调用形状的关系（关键）

**地址口径前后端同源**：`vdfs/<地址>` 的地址段就是**展示地址**本身——`<根>/...` 打头的
是虚拟层，其余是物理层（`009-VDFS规范.md` §3.1、不变量 3）。动作不进路径，走请求
metadata 的 `action`（前端 `schemas/vdfs.ts` 的 `VDFS_ACT_*`）：
判别规则只有一条，且唯一实现在后端门面 `crates/symbio-plugin-vdfs/src/fs.rs::UnifiedFs`：

```text
前端 / LLM 地址 <根>/agent/abc ──vdfsRouteOf──▶ route path = "vdfs/<根>/agent/abc"
动作                          ──metadata.action──▶ ctx.payload_key()（如 "vdfs.stat"）
回包节点 path "<根>/agent/abc" ──原样使用──▶ 前端直接寻址 / 比对
```

- **前端服务层不做任何地址翻译**：`services/vdfs.ts` 只把地址拼成 route 路径、把动作
 写进 metadata（`vdfsRouteOf` + `VDFS_ACT_*`），没有 `toWirePath` / `toVdfsPath`
 （后端 `normalize_addr` 不强加前导 `/`，也**不剥掉**调用方带来的那个 `/`——它是操作系统
 的绝对锚点，见 [DE-009-VDFS规范](009-VDFS规范.md "DE-009-VDFS规范")）。
- 页面逻辑、渲染器、路径代数**只认 `<根>` 口径**。
- **口径翻译唯一在后端一处**：`<根>/agent/x` ↔ 树内 `agent/x`
 （`UnifiedFs` 进出两处各一次）。实现方永远只见自己子树内的相对路径。

### 3.3 路径代数

`schemas/vdfs.ts` 的路径工具（`vdfsJoin` / `vdfsParent` / `vdfsBase`）是
**全部路径运算的唯一来源**，统一以 `<根>` 为根。
子目录名 = 根名之后的首段（方案根的 `//` 属于根名，不另算一段）。

---

## 4. 三栏页面规范

沿用三栏结构（**左栏导航 / 中栏列表·树 / 右栏详情**），数据源与协议按本节调整。

### 4.1 左栏：导航（绑定地址的子目录清单）

- **数据源**：对绑定地址发 `vdfs.list` 得到的目录内容——绑定
 `<根>` 时由访问层**合成**（见 [VDFS 插件](../../crates/symbio-plugin-vdfs/README.md "crates/symbio-plugin-vdfs/README")），
 返回普通目录节点集合（`kind = dir`），前端只做形状映射，
 **没有**独立的挂载清单端点（根目录的 `vdfs.list` 就是子目录清单）。
- **每一项携带**：`name`（子目录名）、`title`（展示标题）、`plugin_icon`（后端声明的
 SVG 图元，见 §4.6）、`description`
 （语义说明）、`new_type`（可新建的那一种东西，§5）。
- **渲染**：图标 + 标题为主，`description` 作 tooltip；高亮 = 当前选中的子目录。
- **点击**：**就地切换**当前目录（中栏显示其列表），**不是路由跳转**。
 **挂载层例外**（见下条）。
- **左栏项的形态是闭集**：只有「图标 + 标题 + 说明 + 新建类型」四样，**没有「另开一条
 路由」这类旁路**。曾有过一个 `home_route`（插件自报 `/chat` 这种整页专用工作区、
  前端据它 push），它让「某个类别」可以有第二套界面与第二套数据入口——群聊正是唯一
  使用方，结果长出了一个与三栏工作台完全不同构的整页界面。该机制已整体下线：群聊
  改回**工作区资源**（`ext = room`，见 §4.3），左栏项恒为普通数据节点。**新增类别
  也不得再引入直达路由**——界面随 `ext` 分发，落点恒为 `/vdfs/<挂载名>`。
- **挂载层例外：绑定地址是 `<根>` 的直接子节点（`<根>/<挂载名>`）时，左栏是
 *类别清单***（根的子目录，当前挂载高亮），点击 = **换到那个类别的地址页**
 （宿主 push），而不是就地切换。冷启动落点 `/vdfs/agent` 正是这一形态。
 判据纯从地址结构导出（`useVdfs.atMountLevel`），前端仍不持有类别清单。
 之所以必须例外：挂载层的成员大多是**叶子**（会话节点 `access = rw`，没有
 `l` 位），照「左栏 = 绑定地址的子目录」直译会得到一个**空左栏**——用户打开
 应用看不到任何类别，也没有入口去别处。
- 子目录集合、顺序、标签**全部由后端下发**，前端零硬编码。
- **装配（控件自包含）**：三栏结构封装为唯一控件
 `components/vdfs/VdfsWorkbench.vue`——绑定一个**数据地址**（`addr`）自包含
 渲染：左栏 = 绑定地址的子目录清单、中栏 = 选中子目录内容、右栏 = 详情。
 **没有独立的导航数据层**，`useVdfs.ts` 是唯一数据层，
 首页与内部管理页只有绑定地址不同：
 - 首页绑 `<根>`（路由 `/vdfs`），左下角注入数据位置入口；
- 有 push 来源的**子地址页**绑 `<根>/<dir…>`（如会话内部 `<根>/agent/<id>`），
  左上角注入返回键（回 **push 来源页** = 浏览器历史 back）。判据是「深地址 +
  有来源 + 深过一级类别页」三件事：`shouldShowBack`（`schemas/vdfsAddress`）
  唯一实现。冷启动落点（会话目录）虽是深地址，却是守卫 `replace` 进去的、
  无来源页可返，**不显示**；深链直开同理；左栏切类别得到的一级页
  （`/vdfs/<挂载名>`，如 `/vdfs/model`）虽有来源也是**平级导航**，不显示。
  控件的 `rail-header` / `rail-footer` 插槽即宿主件注入点。
- **默认选中**：左栏缺省选中第一个子目录（缺省会话），首页中栏因此显示
 会话列表而非 `<根>` 自身的子目录清单（与左栏零重复）；每个数据地址的
 选中项有记忆（往返 push / 返回后恢复）。**深链到达时例外**（`?select=` 把当前
 目录定在绑定地址自身，见 §4.5）。

### 4.2 中栏：列表 / 树

- **数据源**：当前目录地址 `<根>/<…>` 的目录内容（`vdfs.list`）。列表形态只读当前层；
  树形态也只把当前层的 `items` 作为顶层，目录首次展开时再按该目录地址调用一次
  `vdfs.list`，把直接子项挂到该节点下。不得在进入目录时预取整棵子树，也不得用
  `vdfs.tree` 的深度 / 数量截断代替按需加载。
- **树节点状态**：未加载、加载中、已加载与加载失败是四种不同事实。加载成功才缓存
  直接子项；收起不丢缓存，失败保留节点并允许重试。同目录并发展开只发一个请求，
  换目录后迟到响应不得挂回旧树。尚未加载的分支不能据“没找到”判定条目已删除。
- **树的刷新**：当前层重拉时保留已加载分支；实时变更只刷新实际受影响的已加载目录，
  不重新预取整棵树。键盘右键先展开 / 加载，加载完成后才进入首个已加载子项。
- **每一项**：`name` / `title` / `description` / `ext` / `access` / `status` / `new_type`。
- **呈现口径（用户语义优先）**：列表项只渲染**用户语义**——`title`（缺省 `name`）、
 `description`、`status`、`meta_tags`、更新时间；**不渲染机制字段**：`ext`
 （渲染器键）、`access`（访问位 = 能力判据）、`path`、`kind`。徽标只给**目录**
 （子项数），文件不给徽标；「可写」这类由访问位派生的标签不出现——能不能保存 /
 删除，在详情页的动作上自会体现。机制字段只在**详情**保留（尤其只读兜底
 `VdfsReadonlyDetail`，它是结构浏览器 / 调试视图）。
- **状态点**：只有**声明了** `status` 的节点才画（`VdfsCard` 的 `showStatus`）。
 节点 `status` 的缺省值是 `active`，所以后端要用 `VDFS_STATUS_NONE`（空串）**显式
 声明**「本资源没有运行态」（设置分区 / 配置条目这类静态文档即是），列表据此不画点。
 状态点是**真实状态**的指示器，不是装饰——没有状态可言时画一个点等于凭空造信息。
 hover 提示走**文案映射**（`working` → 「进行中」），不把后端枚举漏给用户。
- **形态**：目录（`access` 含 `l`）→ 点击进入；文件 → 点击选中（右栏出详情）。
- **列表头**：按当前节点的 `new_type` 显示**新建按钮**（§5）。
 **不再显示「新建目录」按钮**——「新建」就是新建那一种资源；该类型若声明了两条
 入口（主入口 + 整包导入），用户在右栏详情区先选入口（选完**直接进入该类型的
 详情页**或**选文件**，没有命名输入）。
 目录结构由实现方内部维护，前端不暴露 mkdir 入口。
- **导航**：**列表顶部不出现面包屑**。路径即导航：层级靠左栏就地切
 子目录、中栏点目录钻入（push 新地址页）或左上角返回键（回 push 来源页）；
 「浏览内部」（§4.4）是 push 进容器目录地址的页面。

### 4.3 右栏：详情（按 ext 分发）

- **唯一分发键**：节点 `ext`（缺省由 `name` 推导）。分层不变：
 `schemas/vdfs.ts`（契约）→ `registry/vdfsTypes.ts`（ext → 渲染器标识，零组件）
 → `registry/vdfsRenderers.ts`（标识 → 组件，唯一装配点）。
- **既有渲染器**：`form`（定义驱动表单，解析 `node.schema`）、`agent`（会话工作区）、
 `room`（群聊房间工作区——与 `agent` 同构：一次读全的消息流 + 成员抽屉 + 输入面，
 差别只在成员那点细节）、`agent`（智能体对话工作区——与 `room` 同构：一次读全的
 节点流（会话转写同一模型）+ 输入面，配置退到右上角动作里；成员固定为
 「我 + 这个智能体」）、`markdown` / `json` / `text`（文本类编辑器）、
 `appearance` / `about`（前端状态自持的专属面板）、`dir` / `fallback`（只读兜底）。
- **工作区资源 ≠ 表单**：`agent` / `room` / `agent` 这类渲染器自己按地址读一份
  **整份载荷**、
  自管加载态 / 失败重试 / 变更订阅（`rendererReadsNodeText === false`），因此它们的
  `schema` 里只有**动作**、没有字段；`form` 的字段值来自正文，两类不能混用。
- **校验错误消费**：`write` 失败时按 `parseVdfsValidation` 还原字段级错误，
 逐字段高亮（`009-VDFS规范.md` §8）。

### 4.4 「浏览内部」= push 页面

- **触发**：详情定义声明 `open-container` 动作（如会话「浏览内部」、
 agent 概览「管理内部实体」）。访问层把它标成**纯前端动作**——在节点自述的
 `schema.client_action_effects` 里给出声明式副作用 `[{kind: "open"}]`；
 点击后 **push 进容器同名目录的地址页**（`/vdfs/<容器>/<id>`），由**同一个
 VdfsView** 承接——全 App 只有一份三栏实现，没有浮层组件。纯导航不需要后端
 往返，也不要求实现方实现一个动作。
- **形态**：与首页完全一致（同一个控件 `VdfsWorkbench`，只是绑定的数据地址
 不同）：左栏 = **绑定地址**（`<根>/<容器>/<id>`）的子目录导航、
 中栏 = 选中子目录内容、右栏 = 按 `ext` 分发的详情渲染器。
- **返回**：左上角返回键（宿主页在 `rail-header` 注入，**深地址、有 push 来源、
  且深过一级类别页**才可见）——冷启动落点与深链直开无来源，左栏切类别得到的
  一级页是平级导航，三者都让左上角空着。点击回 **push 来源页**（浏览器历史
  back，不是父目录）。
 浏览器/WebView 历史同样可回退（钻入是 `router.push`）。
- **嵌套**：详情里再遇 `open-container` → 继续 push 更深的目录地址，返回键
 逐级回到出发点。
- **不做**：不提供 `mkdir` / 面包屑——与 §4.2 的约定一致。

### 4.5 打开一个文件 = 父目录页 + `?select=`

文件没有自己的地址页（详情就是三栏的右栏，见 §4.3），因此「打开某个文件」的
地址形态只有一种：**它所在的目录页 + `?select=<末段名>`**。

- **谁发起**：详情渲染器只上报后续动作 `effect({kind: 'reveal', address})`（渲染器
 不导航）；三栏控件用路径代数拆成「父目录 + 末段名」并 `emit('open', parent, select)`；
 宿主 `VdfsView` push `{ path: 父目录, query: { select } }`。渲染器不认识路由，也不
 需要知道目标是不是文件——它只是请求「打开这个地址」。
- **到达后的落位**（`useVdfs`）：`?select=` 把当前目录**定在绑定地址自身**。三栏的
 缺省是「选第一个子目录」，否则文件所在的那一层根本不在中栏；随后在本页条目里
 选中它，不在本页（有界列表只取最新一页）就按地址 `stat` 一次。
- **只应用一次**：落位只在「地址 + 选中项」真的变化时重放。用户随后点左栏 / 点
  目录即离开定住态；之后的重同步 / 刷新收敛不得把路由里那次到达的选择抢回来。
- **形状不对不猜**：带分隔符 / `..` / 空值的选中项一律当作「没选中」，落到目录页
 （不拿一个能拼出界外地址的字符串去做 join）。

### 4.6 插件图标的信任契约

- **插件只声明图元，不获得 HTML / SVG 执行能力**：`PluginMeta.icon` 与 manifest 的
  `plugin_icon` 都是 SVG 片段。后端统一用 XML 解析器严格校验并重建，只允许
  `path/circle/ellipse/rect/line/polyline/polygon` 及逐标签几何属性；外壳、命名空间、
  文本、注释、CDATA、DOCTYPE、事件属性、引用与样式属性均拒绝。输入上限为 16KiB、
  64 个元素、深度 4。
- **两条发射链同一口径**：manifest 身份经规范化后进入 `PluginEntry`，挂载点直接从
  `PluginMeta.icon` 发射时也调用同一函数；插件管理投影不得绕过。非法值一律视为
  **未声明图标**，不插入 `plugin_icon`，前端便不画图标——**不存在名字 / `kind`
  登记链**：图标只有后端节点这一个 owner（挂载点读 `plugin_icon`，子区段与树节点
  读实现方在节点上自报的同名属性）。
- **前端纵深剪枝**：`iconFromSvg` 用 `DOMParser` 再按同一标签 / 属性白名单检查，
  从白名单元素重建规范片段后才进入 `innerHTML`；解析失败或不支持该环境同样回退。
  内置 `svgIcon` 常量属于可信前端资产，不经这条插件数据通道。
- **独立 CSP 层**：图标白名单不是 CSP 的替代品。桌面 WebView、CLI 静态响应与 Vite
  预览响应统一使用 `script-src 'self'`、`style-src 'self'`，不允许 `unsafe-inline` /
  `unsafe-eval`；首屏主题脚本必须保持同源外置。Vite / Tauri 开发态仅因样式热更新
  注入而允许 `style-src 'unsafe-inline'`，脚本策略不变。图片与远端连接按产品能力分别
  放行 `data:` / `blob:` / HTTP(S) 与 WS(S)，插件与工具数据仍须各自执行输入校验。

---

## 5. 可新建的那一种东西（`new_type`）

### 5.1 语义

一个**目录节点**（含 `<根>` 的一级子目录）可以声明「**本目录可新建的那一种
东西**」——**至多一个**，缺省 = 不可新建：

- 声明了 → 中栏列表头显示**添加按钮**；
- 未声明 → 不显示添加按钮（该目录由系统管理）。

**为什么是「一个」而不是「清单」**：一个实现方 = 一棵子树 = 一种资源，
「本目录可建的东西」自然只有一类。清单形态下，每个目录都要为「我到底能建几种」
维持一份判据，而使用方（前端）拿到清单后仍要按 `ext` 反查渲染器——两处知识必然
漂移。收敛为一个之后，「能不能建」是一个 `Option`，判据只有一个。

**「新建」只有一条路：进入该类型的详情页**（草稿态）。

这也是本机制与「选中一项」共用一条通道的原因：

- **同一个渲染器**：草稿节点的 `ext` 与落成后**完全一致**；
- **同一张详情**：草稿用类型声明的 `schema` 渲染出同一张表单；
- **差别只有内容**：草稿**没有 id、也没有名字**（它还没落盘），选中一项则有；
- 于是点添加与选中一项进入的是**同一个详情页**，只有有没有内容之差。

**整包导入不在这条路上**：它是详情页上的一条**动作**（`VDFS_ACTION_IMPORT`），
与「导出」「删除」同级——不是第二种新建入口（见
[设计总览](README.md "DE-000-设计总览") 的创建入口边界）。

名字**不由前端先问**：它是实现方的私有知识（`id 归实现方`）。名字要么在
详情页里产生（会话由**最后一条用户消息**派生标题——列表名跟随「最近在聊什么」，
不是被第一句话钉住），要么在保存时由实现方生成（写目录自身，见 §5.3）。

**两条键：`ext` 与 `node_ext`**。类型里的 `ext` 是**呈现扩展名**（地址末段
后缀，实现方用 `id_of` 按它剥条目 id），它**不**决定详情怎么渲染：配置型资源
（model / mcp / skill）落成后统一是 `ext = form`。所以类型必须另声明
`node_ext`（落成后的渲染器键，缺省 = `ext`）与 `schema`（表单定义）。漏了
`node_ext` 草稿会落到通用兜底，漏了 `schema` 会渲染出空表单。

**「怎么把它造出来」不在这份声明里**：`VdfsNewType` 只回答「落成后长什么样」，
它**没有** `source` 之类的字段——创建语义归实现方（见 §5.3），整包导入是
详情页上的一条动作。

### 5.2 域类型（后端）

```rust
/// 目录可新建的**那一种**元素类型（至多一个；`None` = 不可新建）。
///
/// **纯呈现定义**：只说「落成后长什么样」，不说「怎么把它造出来」——
/// 后者是详情页上的一条动作（`VDFS_ACTION_IMPORT`），不是这里的一个字段。
pub struct VdfsNewType {
 /// 新元素**呈现扩展名**（地址末段后缀；id_of 按它剥 id，**不是**渲染器键）
 pub ext: String,
 /// 展示标题
 pub title: String,
 /// 语义说明（缺省不显示）
 pub description: Option<String>,
 /// 图标名（纯 UI 映射）
 pub icon: Option<String>,
 /// 新元素落成后的节点 ext（**渲染器键**）；缺省 = 与 ext 相同
 pub node_ext: Option<String>,
 /// 新元素的呈现描述（与 VdfsNode.schema 同义）——草稿详情页据此渲染
 pub schema: Option<Value>,
}
```

- 挂在 `VdfsNode.new_type`（目录节点；缺省不序列化）。
- 实现方 **根**的类型挂在**根节点自己的自述**上（`vdfs.stat` 于空地址的回包里的
 `VdfsNode.new_type`），由容器合成**子目录节点**时现场取——与「更深层节点在
 自己的 `list` 结果里带 `new_type`」是**同一条通道**，使用方不必先知道某个节点
 是不是根。它是挂载点自述里唯一动态的部分（agent 的 schema 需运行期汇流，
 故不在同步的 `PluginMeta` 上）。

### 5.3 创建动作（协议不变）

新建 = **对目录地址的一次 `vdfs.write` 动作**（`create: true`，不给名字）：

```
新建类型 ext 的新元素，于当前目录 dir：
 目标地址 = dir // 目录自身：使用方不说叫什么
 vdfs.write { content: { text: <详情页填好的字段>, create: true } }
 → 实现方生成 id，并在 `vdfs_write::Response.name` 里给出新条目的名字
 （地址由调用方用 dir + name 拼）
 → 使用方刷新后选中那一项（详情页从草稿态变成带内容的那一页）

整包导入（详情页的 import 动作）：条目名由实现方从**文件名**推导
 动作地址 = dir // 同样是目录自身
 vdfs.action { action: "import", payload: {filename, b64} }
 → 实现方解包，按 pack_name_of(file.name) 定条目 id
```

- **创建语义由实现方自持**：文件系统实现方落为文件；会话实现方落为
 会话；设置实现方可拒绝（无 `w` 位 / 无类型声明）。
- **`create` 只回答「目标不存在时怎么办」**：`true` → 建；`false` → `NotFound`。
 它**不改变内容的处理方式**——详情页填好的字段原样落盘。唯一例外是内容为空
 （「先建一个，随后再填」），此时实现方落一份最小合法内容。
- **具名写**（`path` 指向具体名字，如 LLM 直接写 `<根>/model/foo`）：名字就是
 那个名字，**不存在则创建**——这就是「有名字但文件不存在则自动创建」。
- 前端**不**认识任何具体类型——只负责「选入口 + 进入草稿详情（或选文件）+
 组装地址 + 发写请求」。
- 目录（无扩展名的结构节点）不属于「新建类型」，仍走 `vdfs.mkdir`。

### 5.4 前端职责

| 层 | 职责 |
|---|---|
| `schemas/vdfs.ts` | `VdfsNewType`（含 `node_ext` / `schema`）+ `new_type` 字段 + 动作常量（`VDFS_ACTION_IMPORT` / `VDFS_ACTION_EXPORT`）+ `actionFileOf`（认「结果里带文件」这个形状） |
| `composables/useVdfs.ts` | `creatableType` / `canCreate`；新建 = `startNew` 选中一张**草稿节点**（`path === ''`）；`write` 对草稿打到 `cwd` 并带 `create: true`；`runPackAction(action, file, payload?)` 把声明 payload 与本地文件编码 `{filename, b64}` 合并，实际文件字段优先；`draftSeq` 是草稿的临时身份（`:key` 用） |
| `components/vdfs/DetailForm.vue` | 保存分别交出字段值与动作 payload，测试上交当前草稿；动作声明 `pack` 时唤起原生文件选择器，把声明 payload 与 `File` 分别上抛（载荷编码归机制层） |
| `components/vdfs/VdfsWorkbench.vue` | 添加按钮可见性 + 动作转发（按**载荷形状**分流：带 `File` → `runPackAction`，否则 → `runAction`）；表单保存另接动作 payload，普通 option 保存仍只写字段值 |

**草稿节点**的形状（`draftNodeOf`）：`path: ''`、`name: ''`、`access: 'w'`，
加上 `ext = type.node_ext ?? type.ext`、`schema = type.schema`、`kind = type.ext`
（图标键）。其余呈现字段留空——「还没有的东西」不假装有内容。

两条配套约束：

- `select` 对草稿**直接返回**（没有内容可读，去读只会落到目录地址上）；
- `refresh` 清理选中态时**跳过草稿**（它本来就不在清单里）。

### 5.5 表单动作与草稿载荷

- `DetailForm` 的保存事件分别交出**字段值**与**动作 payload**，两种绑定都不把二者合并。
  页面在没有动作 payload 时走 `vdfs.write`；有 payload 时把字段值放入 `fields`，与动作
  payload 一起交给 `vdfs.action` 的 `save` 动作，实际字段值优先于声明 payload 中的同名字段。
  中间层不解释具体控制键。
- 「测试连接」等自检动作上抛当前表单草稿。页面把它作为动作 payload 发送；实现方先按
  自身更新语义合并草稿再验证，验证不落盘、不改运行期状态。
- 动作结果与保存结果走同一条忙态、错误与焦点恢复通道；动作失败不得伪装成保存成功。
- 非创建动作（如测试连接）成功只更新反馈，不得清空草稿；创建动作成功并回传新 id 时，
  刷新后优先选中该落点；当前列表未命中时也必须退出草稿，明确提示已保存但暂未定位，
  避免再次提交造成重复新建。

---

## 6. 实时性

- **列表刷新靠订阅，非轮询**：视图订阅总线 `vdfs` 频道（`kind = "vdfs"`），
 按**路径**精确刷新；订阅范围与当前目录严格绑定
 （切目录 = 解旧订阅 + 登新订阅）。
- **订阅地址用前端口径**（`<根>/agent`），服务层拼成 route 路径 `vdfs/<根>/agent`，地址段原样保留。
- 后端对无实时能力的实现方默认 no-op，前端无需按实现方分流。
- 细粒度帧**不得**触发全量刷新。两域分流：**消息域**（会话流式，
 `stores/agentTranscriptSync.ts`）走**增量零回读**（`delta` 追加、48ms 合帧）；
 **资源域**（列表 / 资源清单）防抖重拉当前目录收敛。

---

## 7. 现行形态（前端装配）

> 迁移过程（S1–S17 每一步的改动、验收与提交号）只在 `git log`。
> 本节只写**现在是什么**。

- **一个三栏控件**：`components/vdfs/VdfsWorkbench.vue` 是**全 App 唯一**的三栏实现，
 绑定一个**数据地址**（`addr` prop）自包含渲染；钻入只 `emit('open', addr)`，
 呈现方式由宿主决定（`rail-header` / `rail-footer` 插槽是宿主件注入点）。
- **页面 = 路由宿主**：`views/VdfsView.vue` 只做「浏览器地址 ↔ 数据地址」换算与宿主件
 注入，不持三栏结构；`views/MainLayout.vue` 只剩 `RouterView` + 全局 Toast + 全局初始化。
- **数据地址 ≠ 浏览器地址**：控件与数据层（`composables/useVdfs.ts`）只认数据地址；
 换算只发生在页面层**一处**（§3.1）。**首页与内部管理页零差别**——同一个控件、同一份
 数据逻辑，唯一区别是绑定的地址（`<根>` / `<根>/agent/<id>` / `<根>/agent/<id>`）。
- **左栏属于控件**：外壳不持有导航数据层，左栏为**绑定地址**的子目录清单
 （挂载层回到类别清单，判据与理由见 §4.1）。
- **路由**：`/` 重定向到 `/vdfs`（= 地址 `<根>`）；`vdfs/:dir(.*)*` 承接 `<根>` 之下的
 多级深链。每个地址是一个**可回退的页面**——「浏览内部」= push 进容器目录地址，不是浮层。
- **后端**：资源存储只有 `providers/vdfs_service` 的三个存储实现
 （单文件 / 目录 / 内存）；`EntityProvider` / `EntityVdfsAdapter` / `EntityStore` /
 `StorageService` 一套实体与存储抽象**已不存在**（见本文 §8 一致性要求）。

---

## 8. 一致性要求

- 前端**不得**出现 `/` 口径的地址常量或拼接——一切路径运算经 `schemas/vdfs.ts`
 的路径代数，口径恒为 `<根>`。
- 地址翻译**只允许**出现在 `services/vdfs.ts` 一处；页面与渲染器不得感知路由路径口径。
- 前端**不得**硬编码资源类型、标签、图标、能力或路径模板；只允许 `ext → 渲染器`
 这一张纯 UI 映射。图标、标题、说明、可删除性都由节点自述（`plugin_icon` /
 `title` / `deletable`），前端不登记、不兜底、不按名字猜。
- 新建入口**只能**由节点声明的 `new_type` 驱动（点添加 = 进该类型的详情页）；
 前端不得凭 `kind` 或写死的类型表推断可新建性，也不得为「新建」另立第二种入口。
- 新建类型的**详情呈现只能**由类型自己声明的 `node_ext` / `schema` 决定；前端不得
 按 `ext` 猜渲染器（`ext` 是地址后缀，不是渲染器键），也不得为某类资源写死表单。
- 草稿节点（`path === ''`）与已落盘节点走**同一条详情通道**：同一个 `ext` 解析出
 同一个渲染器。前端不得为「新建」另立第二种详情形态。
- 动作入口**只能**由详情定义声明的 `actions` 驱动；前端只认**载荷形状**
 （如文件载荷 `filename` + `b64`），不认具体动作标识。
- 列表项**不得**渲染机制字段（`ext` / `access` / `path` / `kind`）：它们是分发键、
 能力判据与寻址信息，由机制消费，不是给用户的类型名或权限标签。用户可见的呈现
 只来自 `title` / `description` / `status` / `meta_tags` / 时间（§4.2）。
- ⚠️ **不得为了列表好看而在后端删这些字段**：详情渲染、能力判据与渲染器分发都要
 用它们；该收敛的地方是**渲染层**，不是数据源。同理，实现方也**不要**把机制
 说明写进 `description`——那个字段只出现在用户看的列表里。
- 机制条款（调用形状、访问位、协议动作、分层）一律以 `009-VDFS规范.md` 为准，本文件不得
 与之冲突。
