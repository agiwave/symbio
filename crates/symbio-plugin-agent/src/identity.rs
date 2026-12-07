//! 会话身份取值：**地址 → id 的换算只住在 agent 域**。
//!
//! 「地址的哪一段是 id」「id 允许什么形状」是 agent 插件自己的规则，架构层与其它
//! 插件都不理解它（跨插件只传地址）。从前这段解析写在 `symbio-platform::sdk` 里
//! （`agent_id_of` / `agent_id_in`），于是架构层成了「智能体语义」的第二个 owner：
//! 段名换一次，架构层也得跟着改。现在**拼与解都收在这里**——拼与解同一个域，
//! 谁也别替对方认地址；架构层（platform / runtime / http / providers）不拼装、
//! 不解析，线上只传地址。

use symbio_platform::kernel::plugin::PluginInvokeRequest;
use symbio_plugin_api::PLUGIN_ID_AGENT;

/// 本请求的智能体 id（无会话作用域 / 地址段为空 ⇒ 空串）。
///
/// 只给**必须落 id 的域内面**用：事实源路径、审计字段、子智能体名。路径一律经
/// `AgentHome::store` 的相对地址走，不拿这个 id 拼目录。
pub(crate) fn agent_id_of_ctx(ctx: &dyn PluginInvokeRequest) -> String {
    id_of(&agent_adr_of_ctx(ctx))
        .unwrap_or_default()
        .to_string()
}

/// 本请求的会话地址，原样取自 AgentHome；缺省为空串。
pub(crate) fn agent_adr_of_ctx(ctx: &dyn PluginInvokeRequest) -> String {
    symbio_plugin_api::agent_home_of(ctx)
        .map(|home| home.addr().to_string())
        .unwrap_or_default()
}

/// 本请求的**主体地址**：`AGENT_PRINCIPAL` 里原样取（格子里的值就是地址）。
///
/// 不派生、不补缺省——要在缺席时回落到本机主智能体的调用方自己写
/// `PRINCIPAL_MAIN`，这里不替它猜。
pub(crate) fn principal_addr_in(ctx: &dyn PluginInvokeRequest) -> Option<String> {
    use symbio_plugin_api::PluginInvokeRequestExt;
    ctx.get(symbio_plugin_api::AGENT_PRINCIPAL)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// 从智能体地址取 id：`<scheme>://<智能体段>/<id>[/…]` → `<id>`。
///
/// 只按**形状**判（方案前缀 + 智能体段后的第一段），不比对段名，也不要求 vdfs 根已
/// 声明：地址解析在没有 vdfs 装配的单测 / 子进程里同样要成立。id 不含 `/`，取首段。
pub(crate) fn id_of(addr: &str) -> Option<&str> {
    // 调用方常见写法是 `Option<&str>.and_then(id_of)`；保持单层 Option，
    // 非法地址与缺席在跨模块边界都按未提供处理，错误由具体动作显式报告。
    let trimmed = addr.trim_start_matches('/');
    if !trimmed
        .get(..symbio_plugin_api::VAP_SCHEME.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(symbio_plugin_api::VAP_SCHEME))
    {
        return None;
    }
    let rest = symbio_plugin_api::strip_vap_scheme(addr);
    let mut segments = rest.split('/');
    segments.next()?; // 智能体段：部署身份，这里只跳过、不解释
    segments.next().filter(|id| !id.is_empty())
}

/// 本插件的**地址拼装**：名字 → `<方案>://agent/<名>`。
///
/// 名字只在本插件内部存在（存储目录名、子智能体名）；它到地址的换算是本域的
/// 规则，与 [`id_of`] 互为逆运算、同住此处。全插件拼地址只经这一个函数：
/// 段名换一次就够，别处不再写第二份。
pub(crate) fn agent_adr(name: &str) -> String {
    symbio_plugin_api::join_addr(
        symbio_plugin_api::VAP_SCHEME,
        &format!("{}/{}", PLUGIN_ID_AGENT, name),
    )
}

/// 是否是本插件的会话地址（只判 owner 自己的地址段，不解析 room_adr）。
pub(crate) fn is_agent_adr(addr: &str) -> bool {
    addr.strip_prefix(&agent_adr(""))
        .is_some_and(|id| !id.is_empty())
}
