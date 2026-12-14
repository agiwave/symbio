---
kind: guide
id: GU-005-PLUGIN_DEVELOPMENT
title: Symbio 插件开发指南
status: active
created: 2026-09-07
---

# Symbio 插件开发指南

> **文档类型：操作指南** — 从零编写一个业务插件。

## 插件类型

| 类型 | 用途 | 示例 |
|------|------|------|
| **容器插件** | 包含子插件，按目录名分发 | `home`, `composite` |
| **叶子插件** | 执行业务逻辑 | `agent`, `model`, `local` |

两者实现**完全相同**的 `Plugin` trait（`crates/symbio-platform/src/kernel/plugin/mod.rs`）：
容器与叶子的差别只在 `route` 里是否把路径转发给子插件。

---

## 开发流程

### 1. 建 crate（一插件一 crate）

```bash
mkdir -p crates/symbio-plugin-my_plugin/src
```

`crates/symbio-plugin-my_plugin/Cargo.toml`：

```toml
[package]
name = "symbio-plugin-my_plugin" # 目录名 = 插件 id = 路由前缀，三者逐字一致
version = "0.1.0"
edition = "2021"
rust-version = "1.91"

[dependencies]
# **只依赖门面**：`symbio-plugin-api` 已经转出语法（kernel）、ABI 形状（contract）与
# 机制（sdk）三模块，装配声明的提交宏也经它转出（平台 `deploy` 模块的
# `submit_plugin_decl!` 与投影函数）。直接写
# kernel / contract / sdk / deploy 四行会被 `plugin-surface-audit`（HS-001）判红——
# 那不是风格问题，它决定「插件依赖几个架构模块」由边界决定还是由某段代码顺手写了哪个前缀决定。
symbio-plugin-api = { path = "../symbio-plugin-api" }
async-trait = { workspace = true }
serde = { workspace = true, features = ["derive"] }
serde_json = { workspace = true }
tokio = { workspace = true, features = ["full"] }
tracing = { workspace = true }
```

**外部依赖只写 `{ workspace = true }`**，版本唯一源在根 `[workspace.dependencies]`。
根清单的 `members = ["crates/*", …]` 会自动收进新目录，不用改 `Cargo.toml`。

`PLUGIN.yml` 是**插件清单**（`scripts/facts/` 读取，供路由 / 授权 / 事件名等运行期事实）：

```yaml
plugin_id: my_plugin # 必须等于目录名，否则审计报错
plugin_comment: 我的插件
plugin_routes: root, watch # 本插件的路由分支（生成 routes.rs）
# 授权行 / 跨插件事件名等按需追加
```

**装配位不在清单里，在代码里**：装第几位、能不能被停用 / 卸载、是不是市场可选，
由插件在 `src/lib.rs` 里自报一条装配声明：

```rust
// 普通子树插件：order 必填（正整数），决定挂载与补目录的顺序
symbio_plugin_api::submit_plugin_decl!(id: "my_plugin", order: 300);

// 带属性：旗标名就是 `PluginDecl` 上的 builder 方法（拼错是编译错误）
symbio_plugin_api::submit_plugin_decl!(id: "my_plugin", order: 300, optional);
//                                   也可以 , undisablable   界面底座，拒绝停用
//                                   也可以 , required        必装，拒绝卸载

// 装配角色：只有当**别人**要按角色找你时才声明（它是兄弟之间的接口，不是自封的头衔）
symbio_plugin_api::submit_plugin_decl!(id: "my_plugin", order: 300, roles: [Container]);

// 宿主插件（目录即根，不参与容器扫描）
symbio_plugin_api::submit_plugin_decl!(id: "my_plugin", assembly: none);
```

角色（`Root` / `Container` / `SystemProvider` / `ManagerEntry` / `PrefsOwner`）解决的是
「装配方怎么在不认识你名字的前提下找到你」：`home` 问「谁是容器」，`plugin_manager` 问
「谁提供界面偏好入口」。除 `SystemProvider` 外都是**单例**——两个插件声明同一个角色是
装配期错误（`deploy::validate` 停住）。**普通插件不需要角色**：没有别人按角色找你，就
别给自己封一个。

**加插件 = 建目录 + 写 `PLUGIN.yml` + 写 `submit_plugin_decl!` + 写代码。** 装配清单、
`symbio` 的依赖行与 `pub use` 行都由生成器从目录投影（门禁自动重生成），**两侧都不手改**；
手改生成区会被 `gen-facts --check` 判红。

声明为什么在 Rust 而不是 YAML：改装配位要跟插件的其余代码一起被编译、被审，而 YAML 里
的布尔值改动不会被任何编译器看见。代价写在明处——**必装是插件自报**，于是任何插件都能
把自己标成不可删；救济是让扩张可见：`crates/symbio/src/assembly_acceptance.test.rs` 的
`required_set_only_shrinks` 对一份显式期望值判精确相等，加一笔必装必须出现在 diff 里
并说明理由。

**插件 id 自己持有。** 部署身份是插件的自述，不是 core 的字典：在 `src/lib.rs` 写一条
`pub(crate) const PLUGIN_ID_MY_PLUGIN: &str = "my_plugin";`（值必须等于目录名，E-001 守）。
平台 `deploy` 只留「别人必须认识」的那一个——ingress 判加载点子树用的 `agent`；其余
装配拓扑（`home` / `composite` / `plugin_manager` / `ui_prefs` 等）都问角色。你的插件
不在其中时，门面里**没有**它的 `PLUGIN_ID_*`，别去那里找。

### 2. 实现 `Plugin`

```rust
// crates/symbio-plugin-my_plugin/src/lib.rs
pub mod plugin;

/// 本插件的部署身份：目录名即实例名（E-001 守），字面量只此一处。
///
/// 插件 crate 的导出根不得有 `pub` 项（E-014），故为 `pub(crate)`。
pub(crate) const PLUGIN_ID_MY_PLUGIN: &str = "my_plugin";
```

```rust
// crates/symbio-plugin-my_plugin/src/plugin.rs
use async_trait::async_trait;
use std::sync::Arc;
use symbio_plugin_api::{
    CapabilityRow, Plugin, PluginError, PluginInvokeRequest, PluginInvokeRequestExt,
    PluginInvokeResponse, PluginMeta, PluginPayload, CAPABILITY_VISITOR,
    TRAVERSE_AVAILABLE_TOOLS,
};
use crate::PLUGIN_ID_MY_PLUGIN;

pub struct MyPlugin;

impl MyPlugin {
    /// 工厂方法（满足 `submit_object_creator!` 协议）
    pub fn build(_ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        Arc::new(MyPlugin) as Arc<dyn Plugin>
    }

    pub fn metadata() -> PluginMeta {
        // 首参 = 插件目录名（E-001）：目录名才是路由前缀
        PluginMeta::new(PLUGIN_ID_MY_PLUGIN, "我的插件")
            .with_description("演示插件")
            .with_version("0.1.0")
    }
}

#[async_trait]
impl Plugin for MyPlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 容器已剥掉插件前缀，`path` 是**相对地址**
        match path.as_str() {
            "greet" => {
                let name = ctx.get(NAME).unwrap_or_default();
                Ok(PluginPayload::new(
                    &serde_json::json!({ "message": format!("Hello, {name}!") }),
                ))
            }
            _ => Err(PluginError::NotFound(format!("[my_plugin] 未知路径: {path}"))),
        }
    }

    async fn traverse(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        // 遍历端点就是 `path` 参数（宿主以 `traverse(TRAVERSE_*.to_string(), ctx)` 调用）
        if path == TRAVERSE_AVAILABLE_TOOLS {
            if let Some(visitor) = ctx.get(CAPABILITY_VISITOR) {
                // 工具由**实例**提供：停用 ⇒ 不构造 ⇒ 工具从模型工具面消失。
                // `register_tool` 是工具注册的唯一收口：一次写两条行——
                // 裹了审批闸的端口行（执行面）与纯元数据的工具行（目录面）。
                let tool = MyTool;
                let meta = tool.meta();
                symbio_plugin_api::collectors::register_tool(visitor.as_ref(), meta, None, Arc::new(tool))
                    .await;
            }
        }
        Ok(PluginPayload::new(&Vec::<serde_json::Value>::new()))
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID_MY_PLUGIN, MyPlugin::build, dyn Plugin);

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
```

**跨插件调用只走地址**（`ctx.parent()` + `route`），**不要**依赖兄弟插件的 crate
（E-009 判清单 / 源码 / `include!` 五条通路）——插件之间互不可见是架构公理。

### 3. 工具（`PortExecutor`）

工具不是 `traverse` 里返回的 JSON，而是一个实现 `PortExecutor` 的类型（工具即端口），由 `traverse` 经 `register_tool` 装进收集器：

```rust
// crates/symbio-plugin-my_plugin/src/tool.rs
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use symbio_plugin_api::{
    port_result, CapabilityCategory, CapabilityMeta, CapabilityRiskLevel, ExecEnv, PluginError,
    PluginInvokeRequest, PortErrorClass, PortExecContext, PortExecutor, PortInput, PortOutcome,
};

pub(crate) struct MyTool;

impl MyTool {
    pub fn meta(&self) -> CapabilityMeta {
        CapabilityMeta {
            name: "my_greet".to_string(),
            description: "向某人打招呼".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": { "name": { "type": "string" } },
                "required": ["name"]
            }),
            category: Some(CapabilityCategory::Other),
            risk: Some(CapabilityRiskLevel::Low),
            examples: None,
            behaviors: &[], // 产出哪些效果由能力自己声明（DE-025）
        }
    }

}

#[async_trait]
impl PortExecutor for MyTool {
    async fn execute(&self, exec: PortExecContext, input: PortInput) -> PortOutcome {
        // 端口外壳：调用方上下文缺席 = 无法拆信封，诚实失败
        let Some(ctx) = exec.ctx else {
            return PortOutcome::failed(
                PortErrorClass::NonRetryable,
                "工具端口没有调用方上下文，无法拆信封".to_string(),
            );
        };
        let env = ExecEnv::from_request(&*ctx);
        port_result(self.run(input.payload, &env, ctx).await)
    }
}

impl MyTool {
    async fn run(
        &self,
        args: Value,
        _env: &ExecEnv,
        _ctx: Arc<dyn PluginInvokeRequest>,
    ) -> Result<Value, PluginError> {
        let name = args.get("name").and_then(Value::as_str).unwrap_or_default();
        Ok(json!({ "message": format!("Hello, {name}!") }))
    }
}
```

`execute` 期间的事件与中止走**执行期环境** `ExecEnv`（`env.sink` / `env.abort`），
不要用 `PluginPayload::Agent` 回传——那条通道是**跨进程传输原语**（前端实时面 / CLI / 网关）；
出口 / 中止 / 帧序的唯一落点见 [DE-018 的 `exec` 行](../003-design/018-模块架构.md "DE-018-模块架构")。

### 4. 让它被装配

**不需要在任何地方登记**：容器扫描自己的目录（= 系统根，其下一层目录即一个插件），
逐目录读 `PLUGIN.yml`，`plugin_provider` 指向已注册的工厂（`creator_has`）即实例化，
并把该目录经 ctx 键 `PLUGIN_DIR` 告知插件。标准树挂哪些插件由各插件自己 `src/lib.rs` 的
`submit_plugin_decl!` 决定——声明链接期进 `inventory`，`symbio_platform::deploy` 的
`core_plugins()` 把「非 optional 的那批」投影出来（`home` 的 `system_plugins()` 只是
调这个投影，没有第二处要同步）。

> ⚠️ **插件不要推导自己的目录。** 目录一律用 `PLUGIN_DIR` 给的 `PluginDir`
> （`plugin_dir_from_ctx(ctx, PLUGIN_X)` / `self.dir`），**不要**按插件名反推落位
> （`HomedirRegistry::get` 再 `join(...)` 之类）——那等于把「装配决策」写死进插件，
> 挪个位置就全错。按 id 派生路径的自由函数请让调用方把根当入参传进来（见
> `crates/symbio-plugin-agent/src/paths.rs`）。注释里写「本插件自己的目录」，
> 不要写 `<homedir>/…` 具体路径。

```yaml
# ~/.symbio/my_plugin/PLUGIN.yml
plugin_provider: my_plugin # 工厂 id（submit_object_creator! 的第一个参数）
plugin_name: my_plugin # 实例名，缺省 = 目录名
# ↓ 以下四个是**身份**保留键，由装配期从 Plugin::meta 一次性投影
plugin_title: 我的插件 # 展示标题 / 挂载点标题
plugin_description: 演示插件 # 语义描述
plugin_version: 0.1.0 # 版本
plugin_author: me # 作者
# ↓ 以下即本插件自己的配置字段，随你定义
```

**身份不用手写**：装配期容器构造出插件后，会把 `Plugin::meta` 里的身份**投影**
进 manifest（键已存在则不动，因此你改过的值不会被覆盖）。此后 manifest 是权威——
运行期的插件列表、挂载点目录标题都读它，所以**停用的插件也有身份**（它只是不被
构造，不是不存在）。`meta` 的另一半（`order` / `icon` / `hidden` / `root_access`）
是**挂载点呈现**，只在运行期读，不投影——没有挂载点就没有这些属性。

> 配置读写走门面的 `PluginDir` + `PluginConfigFile`（实现住在平台 `sdk` 模块的 `plugin::dir`）：插件持有自己的
> `PluginConfigFile`，读 / 写**自己**的 `PLUGIN.yml`（`PluginConfigFile::apply` = 校验 → 落内存 →
> 落自己的文件 → 广播）。纯配置挂载点的 `route` 动作直接委托 `PluginConfigFile::handle_actions`
> （根列配置文档、文档读写、Manager 正文权限闸与广播由它统一负责；需要写后副作用的插件只传回调）。
> 对外地址自动是 `<根>/my_plugin/PLUGIN.yml`，无需写任何路由。
> 要出现在设置页，只需在 `traverse` 里 `capability_announce_configurable(&ctx, &self.config_file)`——
> 设置页列的就是各插件自己交出来的配置文档。

---

## Trait 方法详解

`Plugin` 的分形寻址入口只有两个（其余方法都有默认实现）：`route` 与 `traverse`。
`start`（装配后同步调用一次）与 `stop`（停用 / 卸载 / 收尾前异步调用）按需覆盖；
`route` 与 `traverse` 默认不暴露 VDFS；自身要在资源树里占一格的插件，在 `route` 里按
`payload_key()` 以 `vdfs.` 打头转入自己的 vdfs 动作分发（契约类型经 `symbio_plugin_api` 转出）。

### route

```rust
async fn route(
    self: Arc<Self>,
    path: String,
    ctx: Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload>
```

**参数**：
- `path` - 目标路径（容器已剥掉插件前缀，是**相对地址**）

**上下文键**：
- `PLUGIN_PAYLOAD_KEY` - 请求数据（`plugin_payload::<T>(&ctx)` 取）
- `WORKDIR` - 工作区路径
- `AGENT_KEY` - 智能体作用域：智能体地址 + 存储视图（`AgentHome`）
- `AGENT_PRINCIPAL` - 本轮主体地址（`<scheme>://<归属>/<名>`，缺省 `PRINCIPAL_MAIN`）。主体就是地址：读方原样用，不拼、不拆
- `SANDBOX_ADR` - 本轮沙箱档案的完整地址，原样保存、透传和授权，不由消费方解析或拼接

**返回**：
- `Ok(PluginPayload::Data(...))` - 一次性数据
- `Ok(PluginPayload::Empty)` - 成功但无返回值
- `Ok(PluginPayload::Agent(channel))` - 流式智能体（**跨进程传输**）
- `Err(PluginError)` - 错误；未知分支一律 `PluginError::NotFound`

### traverse

```rust
async fn traverse(
    self: Arc<Self>,
    path: String,
    ctx: Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload>
```

**用途**：`TRAVERSE_AVAILABLE_TOOLS` 广播时把工具 / 上下文段装进 `CAPABILITY_VISITOR`；
`TRAVERSE_AVAILABLE_OPTIONS` 走平行的 `OPTION_VISITOR`。协议端点只有这两个常量，
写别的字符串由 E-004 判红。端点值就是第一个参数 `path`：宿主以
`traverse(TRAVERSE_AVAILABLE_*.to_string(), ctx)` 调用，插件直接比对参数。

---

## 容器插件实现

```rust
#[async_trait]
impl Plugin for MyContainer {
    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let (current, sub_path) = path.split_once('/').unwrap_or((path.as_str(), ""));

        match current {
            "config" => handle_config(ctx).await,
            _ => {
                let children = self.children.read().await;
                if let Some(child) = children.get(current) {
                    // 容器剥掉本层前缀后，把余段作路径参数转发给下一跳
                    child.clone().route(sub_path.to_string(), ctx).await
                } else {
                    Err(PluginError::NotFound(format!("子插件不存在: {current}")))
                }
            }
        }
    }
}
```

---

## 流式智能体实现

```rust
use symbio_platform::kernel::exec::PluginChannel;

async fn route(
    self: Arc<Self>,
    path: String,
    ctx: Arc<dyn PluginInvokeRequest>,
) -> PluginInvokeResponse<PluginPayload> {
    let (my_channel, peer_channel) = PluginChannel::pair(64);

    tokio::spawn(async move {
        for i in 0..10 {
            let frame = PluginFrame::Data(serde_json::json!({
                "type": "progress",
                "value": i * 10
            }));
            if my_channel.tx.send(frame).await.is_err() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    });

    Ok(PluginPayload::Agent(peer_channel))
}
```

---

## 前端集成

新增一条控制面路由**不需要在前端登记**：`packages/ui/src/constants/routes.gen.ts` 是后端
`route` 的 `match` 分支的**生成物**（`scripts/facts/routes-ts.mjs`，门禁自动重跑并暂存），
加一条路由就多一个同名常量 `ROUTE_<插件目录名>_<操作>`。在前端别处写死同一条地址，
由 `mechanism-audit` 的 M-008 判红。

### 创建服务客户端

出站请求一律经 `services/`（M-003：组件不得直接 `invoke`）：

```typescript
// packages/ui/src/services/myPlugin.ts
import { callPlugin } from './plugin'
import { ROUTE_MY_PLUGIN_GREET } from '@/constants/routes.gen'

export async function greet(name: string) {
  return callPlugin<GreetResponse>(ROUTE_MY_PLUGIN_GREET, { name })
}
```

---

## 测试

测试跟着实现文件走（`node scripts/audits/test-layout-audit.mjs` 判定）：一个实现文件一个
`<名字>.test.rs`，用 `#[path]` 挂到同一模块下——与 `plugin.rs` 末尾那三行一致。

```rust
// crates/symbio-plugin-my_plugin/src/plugin.test.rs
use super::*;
use symbio_platform::kernel::plugin::PluginSimpleRequest;

#[tokio::test]
async fn greet_returns_message() {
    let plugin = MyPlugin::build(Arc::new(PluginSimpleRequest::new(None, None)));
    let ctx = Arc::new(PluginSimpleRequest::new(None, None));
    ctx.set(NAME, "World".to_string());

    let payload = plugin
        .route("greet".to_string(), ctx)
        .await
        .expect("greet 应当成功");
    let data: serde_json::Value = payload.get().expect("应当是可序列化数据");
    assert_eq!(data["message"], "Hello, World!");
}
```

---

> **维护原则**：插件接口变更必须保持向后兼容，并在 `docs/003-design/` 记一条决策。
