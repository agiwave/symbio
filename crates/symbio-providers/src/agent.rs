//! agent 域的**会话身份面**：线上字段、形状校验、智能体地址与身份注入。
//!
//! 只有这一层认识「智能体 id」这个裸值：客户端在线路 `metadata` 里用
//! [`AGENT_ID_FIELD`] 声明它，形状由 [`validate_agent_id`] 判，地址由
//! [`agent_uri`] 拼。其余各层拿到的是**地址**（上下文 `AGENT_KEY` 的值）——
//! 它们不需要知道字段叫什么，更不需要知道 id 的合法形状。
//!
//! ## 为什么这个键不在平台的 `sdk::keys`
//!
//! 那一域收的是**通用词汇**的键：值类型没有原生域可回，机制是它唯一的家。本键的
//! 值类型虽是 `String`，语义却整个属 agent 域——留在平台等于宣布「每个插件都该
//! 认识智能体 id」，于是各插件分别判 id 形状、分别拼 `agent/<id>`，两份判断静默漂移。
//! 字段、形状、地址因此同住这里；平台只保留地址类型（`AgentHome`）与地址里的段
//! 解析，不认识裸 id 的合法形态。
//!
//! ## 为什么地址也在这里
//!
//! 地址首段是**部署身份**（`PLUGIN_ID_AGENT`）。sdk 模块不得依赖 deploy 模块
//! （`V-003`），装配侧的 providers 才是它的合法读者——这正是「地址由部署层生产、
//! sdk 只按形状读」那条分工的落点。

/// 线上字段名：客户端在请求 `metadata` 里用它声明「这次请求属于哪个会话」。
///
/// 这是**信封字段**，不是插件的会话身份——插件一律读 `AGENT_KEY`。外部协议保留它，
/// 因为客户端只可能报一个名字，报不了「地址 + 视图」。
pub const AGENT_URI_FIELD: &str = "agent_uri";

/// 智能体**地址**的上下文键：值与线上字段同名同形（`<方案>://agent/<名>`）。
///
/// 存在理由是入站展开这一段（宿主把 `metadata.agent_uri` 装进 ctx 再展开成
/// 会话作用域）。**插件不读它**：门面不转出，插件只认 `AGENT_KEY` / `AGENT_PRINCIPAL`
/// 里的地址，id 由 agent 插件按自己的规则从地址段里取。
pub struct AgentUriKey;
impl symbio_platform::kernel::keys::SymbioKey for AgentUriKey {
    type Value = String;

    fn name(&self) -> &'static str {
        AGENT_URI_FIELD
    }

    fn parse(&self, s: &str) -> Option<Self::Value> {
        Some(s.to_string())
    }

    fn format(&self, v: &Self::Value) -> String {
        v.clone()
    }
}
/// 智能体地址键的唯一实例。
pub const AGENT_URI: AgentUriKey = AgentUriKey;

/// 智能体 id 的字节上界：id 会成为一个地址段并落到路径上，不设限等于让客户端
/// 决定路径深度。
const MAX_AGENT_ID_BYTES: usize = 128;

/// 智能体 id 段的形状：单段、非空、不含分隔符与控制字符。
///
/// id 只在 agent 插件内部与**存储目录名**上存在；这里是它与地址互转时共用的
/// 形状判据，网关 / 运行时不自己另写一份。
pub fn validate_agent_id(agent_id: &str) -> Result<(), String> {
    if agent_id.is_empty()
        || agent_id.len() > MAX_AGENT_ID_BYTES
        || agent_id.contains(['/', '\\'])
        || agent_id.chars().any(char::is_control)
        || matches!(agent_id, "." | "..")
    {
        return Err("agent_id 形状不合法".to_string());
    }
    #[cfg(windows)]
    if agent_id.ends_with(['.', ' ']) {
        return Err("agent_id 形状不合法".to_string());
    }
    Ok(())
}

/// 智能体地址：`<scheme>://<会话插件段>/<id>`。
///
/// 插件段取部署身份（`PLUGIN_ID_AGENT`），方案取全局前缀（`VAP_SCHEME`）。全项目
/// 拼智能体地址都经这一个函数：段名换一次就够，别处不再写第二份。
pub fn agent_uri(agent_id: &str) -> String {
    symbio_platform::sdk::vdfs::join_addr(
        symbio_platform::sdk::address::VAP_SCHEME,
        &format!("{}/{}", symbio_platform::deploy::PLUGIN_ID_AGENT, agent_id),
    )
}

/// 校验一个**智能体地址**：方案前缀 + agent 归属段 + 合法 id 段。
///
/// 线上字段（`metadata.agent_uri`）的值必须是完整地址；「裸 id 出现在线上」
/// 从这一层起就是非法输入。
pub fn validate_agent_uri(addr: &str) -> Result<(), String> {
    if agent_id_of(addr).is_none() {
        return Err("agent_uri 必须是 <scheme>://agent/<名> 形态的完整地址".to_string());
    }
    Ok(())
}

/// 地址 → id 段的**唯一反向映射**：部署层用它把会话地址落到存储目录名
/// （`{agent_root}/<id>`）。与 [`agent_uri`] 互为逆运算，同住此处收口；
/// 插件解段走 agent 插件自己的 `identity`，不经这里。
pub fn agent_id_of(addr: &str) -> Option<&str> {
    let rest = addr.strip_prefix(symbio_platform::sdk::address::VAP_SCHEME)?;
    let prefix = format!("{}/", symbio_platform::deploy::PLUGIN_ID_AGENT);
    let id = rest.strip_prefix(&prefix)?;
    let id = id.split('/').next()?;
    if id.is_empty() || validate_agent_id(id).is_err() {
        return None;
    }
    Some(id)
}

/// 从线路 `metadata` 取智能体**地址**：缺省或形状不合法都返回 `None`。
///
/// 「没声明」与「声明了非法值」在这一层同形——两者都意味着这条请求没有可用的会话
/// 身份；需要区分错误消息的入口（网关的 400）自己调 [`validate_agent_uri`]。
pub fn inbound_agent_uri(metadata: &serde_json::Value) -> Option<&str> {
    metadata
        .get(AGENT_URI_FIELD)
        .and_then(serde_json::Value::as_str)
        .filter(|uri| validate_agent_uri(uri).is_ok())
}

/// 只绑身份的会话作用域：**地址 + 空视图**，用于「入站请求只声明了会话地址」的场合。
///
/// 与 [`crate::vdfs_service::attach_scope_providers`] 是同一条注入通道的薄壳：身份
/// 绑好之后，存储仍由宿主在驱动 / 收集时按真实目录补（`attach_scope_providers` /
/// `attach_round_providers`）。参数是**完整地址**（`<方案>://agent/<名>`）；存储目录名
/// 由 [`agent_id_of`] 在本层解析——那是部署层的目录映射，不出本模块。
pub fn attach_agent_identity(
    ctx: &dyn symbio_platform::sdk::plugin::PluginInvokeRequest,
    agent_addr: &str,
) {
    crate::vdfs_service::attach_scope_providers(
        ctx,
        Some(crate::vdfs_service::agent_home_from_addr(
            agent_addr, None, None,
        )),
    );
    // 入站地址格：宿主认识会话地址时原样落下（与线路 metadata 同键），供装配侧回读。
    if !agent_addr.trim().is_empty() {
        use symbio_platform::kernel::plugin::PluginInvokeRequestExt;
        ctx.set(AGENT_URI, agent_addr.to_string());
    }
    // **不在这里宣称主体**：这一格说的是「谁在跑」，不是「这条请求指向哪个智能体」。
    // 读别人的数时两者不同（槽里是目标、主体是请求方），由**发起方**（开轮 / 驱动 /
    // 入站网关）在知道自己是代表谁运行时写（[`attach_principal`]）。
}

/// 把主体**地址**写进请求上下文的唯一写入口（生产者是自己知道身份的那一侧）。
///
/// 主体就是地址：`agent_id` 非空 ⇒ [`agent_uri`]（`<scheme>://agent/<id>`）；缺省或空
/// ⇒ 本机主智能体 [`symbio_platform::sdk::authz::PRINCIPAL_MAIN`]。**没有「主体名」这一层**，
/// 这里也就是 id → 地址的换算唯一发生地（agent 域内部规则）。
pub fn attach_principal(
    ctx: &dyn symbio_platform::sdk::plugin::PluginInvokeRequest,
    agent_id: Option<&str>,
) {
    use symbio_platform::kernel::plugin::PluginInvokeRequestExt;
    let principal = match agent_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => agent_uri(id),
        None => symbio_platform::sdk::authz::PRINCIPAL_MAIN.to_string(),
    };
    ctx.set(symbio_plugin_api::AGENT_PRINCIPAL, principal);
}

/// 入站身份展开：线路 `metadata` 只声明 `agent_id`，地址由**部署层**补上。
///
/// 从前这一步写在 `PluginSimpleRequest::from_parts` 里（kernel 认识 sdk 的会话键、
/// 还得认识部署身份，`V-003` 两条都占）。入站上下文只有宿主会造，展开因此归宿主
/// 一侧：已有绑定就什么都不做（子树 ctx 的地址优先），没有才补地址 + 空视图。
pub fn adopt_inbound_agent(ctx: &dyn symbio_platform::sdk::plugin::PluginInvokeRequest) {
    use symbio_platform::kernel::plugin::PluginInvokeRequestExt;
    if ctx.get(symbio_plugin_api::AGENT_KEY).is_some() {
        return;
    }
    let Some(agent_addr) = ctx.get(AGENT_URI) else {
        return;
    };
    if agent_addr.trim().is_empty() {
        return;
    }
    attach_agent_identity(ctx, &agent_addr);
}
