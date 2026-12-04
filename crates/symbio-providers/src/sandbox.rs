//! sandbox 域的**地址面**：沙箱地址的拼装与解段。
//!
//! 沙箱档案 id 是沙箱插件自己的概念；跨插件只传地址
//! （`<scheme>://sandbox/<名>`）。地址首段是**部署身份**（`PLUGIN_ID_SANDBOX`），
//! 只有装配侧的 providers 认得它（sdk 模块不得依赖 deploy 模块，`V-003`），所以拼装
//! 收口在这里，读方拿到地址后只按形状取段。

/// 沙箱地址：`<scheme>://sandbox/<名>`。
pub fn addr(sandbox_id: &str) -> String {
    symbio_platform::sdk::vdfs::join_addr(
        symbio_platform::sdk::address::VAP_SCHEME,
        &format!(
            "{}/{}",
            symbio_platform::deploy::PLUGIN_ID_SANDBOX,
            sandbox_id
        ),
    )
}

/// 从沙箱地址取档案名：`<scheme>://<沙箱段>/<名>[/…]` → `<名>`。
///
/// 只按**形状**判（方案前缀 + 沙箱段后的第一段），不比对段名也不要求 vdfs 根已声明：
/// 地址解析在没有 vdfs 装配的单测 / 子进程里同样要成立。档案名不含 `/`，故取首段。
pub fn id_of(addr: &str) -> Option<&str> {
    let trimmed = addr.trim_start_matches('/');
    if !trimmed
        .get(..symbio_platform::sdk::address::VAP_SCHEME.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(symbio_platform::sdk::address::VAP_SCHEME))
    {
        return None;
    }
    let rest = symbio_platform::sdk::address::strip_vap_scheme(addr);
    let mut segments = rest.split('/');
    segments.next()?;
    segments.next().filter(|id| !id.is_empty())
}
