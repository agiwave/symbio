//! Agent 包的**权限声明**与它的执行方（`DE-011` §5.3 / ）。
//!
//! ## 这个模块为什么在 core
//!
//! 写侧只有一个——Agent 目录的 owner 插件（它扫描 Agent 目录、读 manifest，是唯一能把
//! `agent_id` 解析成一份声明的地方）；读侧是**一堆互不相认的宿主工具**
//! （`web` 的三个出站工具、`vdfs` 的九个路径工具）。插件之间互相不可见
//! （判据 `plugin-entry-audit` E-009），所以「声明长什么样、怎么判」必须作为
//! 共享设施住 core，与能力收集期错误通道（`capability::error`）同一条归属规则。
//!
//! ## 语义：grant，不是 ceiling
//!
//! 四个字段（`network` / `fs.read` / `fs.write` / `limits`）是**授权清单**：
//! 列了才能用，没列就是没有。空清单 = 一律拒（fail-closed），与授权表
//! （`authz` 域的授权表）同一条纪律——「不声明就有」的边界不是边界，
//! 那正是「不声明就有」这种坏形状。完整裁决（含被否候选）见
//!
//! ## 执行面与边界（哪些地方真的在守）
//!
//! | 字段 | 执行方 | 判据 |
//! |---|---|---|
//! | `network.domains` | `web` 三工具出站前 | [`AgentPermissions::host_allowed`] |
//! | `fs.read` / `fs.write` | `vdfs` 路径入口（LLM 链路） | [`AgentPermissions::path_allowed`] |
//!
//! **不在守的范围**（写在这里，省得下一个人以为漏了）：shell 的整条命令是**不透明**
//! 的，按参数字符串做 glob 判定是安全表演（命令可以 `cat`、可以 `python -c`、可以
//! 软链接）；MCP 服务器自己发的请求同样出不了一层；模型 API 往返不是工具出站，
//! 不该被 Agent 声明闸住（否则没有任何 Agent 能说话）。这三类的既有控制
//! （命令白名单 + 审批闸 / MCP 授权 / 模型选择）各归其位。
//!
//! ## glob 的管辖范围：**自己的包**
//!
//! `fs` 的 glob 相对 **Agent 目录根**判定（规范 §4.3），管的是 Agent 访问
//! **它自己那个目录**（`<根>/agent/<id>/…`，含它子树里的 `memory/AGENTS.md`）。
//! 用户工作目录里的文件不归它管——那是宿主策略（工作区闸 + 审批）的地界；
//! **别的** Agent 的包也不归它管（没有谁的 manifest 能描述别人的树）。

use crate::kernel::keys::SymbioKey;
use crate::kernel::plugin::{PluginInvokeRequest, PluginInvokeRequestExt};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

// ═══════════════════════════════════════════════════════════════════════════
// 声明形状（线格式 = manifest.yaml 的 `permissions`）
// ═══════════════════════════════════════════════════════════════════════════

/// Agent 包的权限声明（manifest `permissions` 四字段）。
///
/// 线格式由规范 §5.3 定；Rust 侧曾叫 `declared_permissions`（当时的中间态没有
/// 执行方），四字段同批落地后改回 [`Self`] 本名（两态之名）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentPermissions {
    /// 宿主 API 名清单——**仍然只是声明**（四字段之外，没有执行方）。
    ///
    /// 不接判据的理由不是懒：宿主侧没有一张可枚举的「host API」注册表可对照，
    /// 此时接一个恒空 / 恒真的判定就是死旋钮（DE-016 批的形态）。字段留在形状里
    /// 是为了**线格式兼容**——包作者今天写着它，不能被静默吞掉。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub host_apis: Vec<String>,
    /// 网络权限：出站域名白名单（`web` 三工具的全部出站主机）
    #[serde(skip_serializing_if = "NetworkPermissions::is_empty")]
    pub network: NetworkPermissions,
    /// 文件系统权限：相对 Agent 目录根的 glob（读 / 写分开）
    #[serde(skip_serializing_if = "FsPermissions::is_empty")]
    pub fs: FsPermissions,
}

impl AgentPermissions {
    /// 没有任何**授权**声明（manifest 里整个 `permissions` 块缺席时的形状）。
    ///
    /// `limits` 不参与判定：它恒有缺省值（32 / 65536），是「上限」不是「授权」——
    /// 把缺省值算成「声明过」会让 `permissions:` 块在只写 limits 时也照样输出。
    ///
    /// **空 = 三族授权都没有**（不是「不限制」）——判据见
    /// [`Self::host_allowed`] / [`Self::path_allowed`] 各自对空清单的处理。
    pub fn is_empty(&self) -> bool {
        self.host_apis.is_empty() && self.network.is_empty() && self.fs.is_empty()
    }

    /// 出站主机是否在声明范围内（**空清单 = 拒**）。
    ///
    /// 匹配规则与 `http_allowed_domains` 的宿主白名单同源：`*` 放行全部、
    /// `*.example.com` = 裸域名本身或任一子域（按**标签边界**比，不是字符串后缀——
    /// `evil-example.com` 必须不中）。
    pub fn host_allowed(&self, host: &str) -> bool {
        self.network.allows(host)
    }

    /// Agent 目录内的相对路径是否放行（`write` 区分读 / 写两个清单）。
    ///
    /// `rel` 是**相对 Agent 根**的路径（`memory/AGENTS.md`）；空串 = 根本身。
    pub fn path_allowed(&self, rel: &str, write: bool) -> bool {
        let globs = if write { &self.fs.write } else { &self.fs.read };
        if globs.is_empty() {
            return false;
        }
        globs.iter().any(|g| glob_matches(g, rel))
    }
}

/// 网络权限：出站域名白名单。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkPermissions {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<String>,
}

impl NetworkPermissions {
    /// 域名清单为空（= 没有任何出站授权）。
    pub fn is_empty(&self) -> bool {
        self.domains.is_empty()
    }

    /// 域名匹配（标签边界，大小写不敏感）。
    fn allows(&self, host: &str) -> bool {
        if self.domains.is_empty() {
            return false;
        }
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        self.domains.iter().any(|allowed| {
            let allowed = allowed.trim().to_ascii_lowercase();
            if allowed == "*" {
                return true;
            }
            match allowed.strip_prefix("*.") {
                Some(suffix) => host == suffix || host.ends_with(&format!(".{suffix}")),
                None => host == allowed,
            }
        })
    }
}

/// 文件系统权限：相对 Agent 目录根的 glob 清单（读 / 写分开）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FsPermissions {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub read: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub write: Vec<String>,
}

impl FsPermissions {
    /// 读 / 写两个清单都为空（= 对自己的包零授权）。
    pub fn is_empty(&self) -> bool {
        self.read.is_empty() && self.write.is_empty()
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// glob（manifest 的 `fs.read` / `fs.write` 语义）
// ═══════════════════════════════════════════════════════════════════════════

/// manifest glob 匹配：`*` 不跨段、`**` 跨任意段、`?` 单字符；段按 `/` 分。
///
/// 特例：**空路径**（Agent 根本身）只被 `**` 与 `.` 命中——`.` 是规范里
/// 「相对 Agent 根」的写法（§4.3），不是通配符。
///
/// glob 语义（匹配 + 合法性）只此一份，全在域内：运行期判定走
/// [`AgentPermissions::path_allowed`]，装载期校验走
/// [`AgentPermissions::check_globs`]，不各写一半。
fn glob_matches(pattern: &str, path: &str) -> bool {
    let pat = normalize_glob(pattern);
    let segs: Vec<&str> = if path.is_empty() {
        Vec::new()
    } else {
        path.split('/').collect()
    };
    match_segments(&pat, &segs)
}

/// 模式归一：去空白与首尾 `/`，`.` → 空（根本身）。
fn normalize_glob(pattern: &str) -> Vec<String> {
    let p = pattern.trim().trim_matches('/');
    if p == "." || p.is_empty() {
        return Vec::new();
    }
    p.split('/').map(|s| s.trim().to_string()).collect()
}
fn match_segments(pat: &[String], segs: &[&str]) -> bool {
    match pat.split_first() {
        None => segs.is_empty(),
        Some((head, rest)) => {
            if head == "**" {
                // `**` 吃掉 0..n 段：逐个尝试切点。
                (0..=segs.len()).any(|i| match_segments(rest, &segs[i..]))
            } else if segs.is_empty() {
                false
            } else {
                seg_matches(head, segs[0]) && match_segments(rest, &segs[1..])
            }
        }
    }
}

/// 段内匹配（`*` / `?`，不跨段）。
fn seg_matches(pat: &str, s: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = s.chars().collect();
    seg_rec(&p, &t)
}

fn seg_rec(p: &[char], t: &[char]) -> bool {
    match p.split_first() {
        None => t.is_empty(),
        Some((&'*', rest)) => (0..=t.len()).any(|i| seg_rec(rest, &t[i..])),
        Some((&'?', rest)) => !t.is_empty() && seg_rec(rest, &t[1..]),
        Some((&c, rest)) => !t.is_empty() && t[0] == c && seg_rec(rest, &t[1..]),
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// 运行期作用域（解析后的那一份，住 ctx）
// ═══════════════════════════════════════════════════════════════════════════

/// 已解析的权限作用域：**哪个** Agent、它的**目录在哪**、它**声明了什么**。
///
/// 与 [`AgentPermissions`] 分开是因为两者寿命不同：声明是 manifest 的一部分
/// （可序列化、随包走），作用域是「这一次会话以谁的身份跑」的运行期事实
/// （带目录根，因为文件闸要判物理路径）。
#[derive(Debug, Clone)]
pub struct AgentScope {
    /// Agent id（= 会话 `metadata.agent_id`，也是 `<根>/agent/<id>` 的那一段）
    pub id: String,
    /// Agent 目录根（`{homedir}/agent/<id>`）
    pub root: PathBuf,
    /// 它的声明
    pub permissions: AgentPermissions,
}

impl AgentScope {
    /// 目标是否落在**本 Agent 自己的目录**内；是则给出目录内相对路径。
    ///
    /// 两种形态都认（漏一个就是一条能绕过的旁路）：
    /// 1. 虚拟地址 `<根>/agent/<id>` 或 `<根>/agent/<id>/<rel>`——模型从提示词里
    ///    拿到的可编辑地址；
    /// 2. 物理绝对路径落在 [`Self::root`] 下——模型从 `vdfs_list` 的 `dir`
    ///    属性里看得见真实目录（`agent_dir_info` 把它印在概览里），
    ///    因此这条不是理论上的。
    ///
    /// `addr` 须已归一（`vdfs::fs::normalize_addr`：无 `..`、无空段；首部的 `/` 是
    /// **绝对锚点**，会原样保留——POSIX 下它因此落进形态 2）。
    pub fn own_rel(&self, root_name: &str, addr: &str) -> Option<String> {
        // 形态 1：虚拟地址。root_name 由 vdfs 插件经静态声明给出（core 对根名零知识），
        // 拼接规则用 `join_addr`：根可以是路径段（`@root`）或方案前缀（`<scheme>://`）。
        // 会话挂载段就是本作用域自己的名字（`agent/<id>`），不是 deploy 的依赖。
        let base = crate::sdk::vdfs::join_addr(root_name, &format!("agent/{}", self.id));
        if addr == base {
            return Some(String::new());
        }
        if let Some(rel) = addr.strip_prefix(&format!("{base}/")) {
            return Some(rel.trim_matches('/').to_string());
        }
        // 形态 2：物理绝对路径。相对地址恒在工作目录内，与 Agent 目录无关
        // （工作目录是用户的地界，不归 manifest 管）。
        let target = Path::new(addr);
        if !target.is_absolute() {
            return None;
        }
        let key_target = path_key(target);
        let key_root = path_key(&self.root);
        if key_target == key_root {
            return Some(String::new());
        }
        // 段边界：`<root>-evil/x` 不是 `<root>` 的里面——按字符串前缀切会把
        // 兄弟目录当成自己的子树（与域名按标签边界比同一条教训）。
        let rel = key_target.strip_prefix(&key_root)?.strip_prefix('/')?;
        Some(rel.trim_matches('/').to_string())
    }

    /// 路径闸：不在自己目录内 ⇒ 放行（不归本声明管）；在 ⇒ 按清单判。
    pub fn path_allowed_addr(&self, root_name: &str, addr: &str, write: bool) -> bool {
        match self.own_rel(root_name, addr) {
            Some(rel) => self.permissions.path_allowed(&rel, write),
            None => true,
        }
    }

    /// 把本作用域发布进收集期的共享槽（[`AGENT_PERMS`]）。
    ///
    /// **先到先得**：一次收集只应有一个 Agent 被选中（会话级单选），第二个
    /// 发布被忽略并留下日志——静默覆盖会让「以谁的身份跑」取决于插件遍历顺序。
    ///
    /// 自备槽：没有槽就地建一个。收集方的 pre-init（[`agent_perms_init_slot`]）
    /// 负责把槽放进**它的**那条 ctx lineage——容器对每个子插件各 fork 一份，
    /// 插件写在自己那份上，兄弟与收集方都看不见，可变的共享槽因此是必需的
    /// （与能力收集期错误桶同一条路）。发布方的自备只保证「自己这份上有」，
    /// 与 `capability_report_error` 自备错误桶同一条纪律。
    pub fn publish(&self, ctx: &Arc<dyn PluginInvokeRequest>) {
        agent_perms_init_slot(ctx);
        if let Some(slot) = ctx.get(AGENT_PERMS) {
            if slot.set(self.clone()).is_err() {
                crate::sdk::plugin_warn!(
                    "agent",
                    "权限作用域重复发布（同一趟收集里两个 Agent？）——保留先到的那一份"
                );
            }
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// 会话作用域：地址即身份（AGENT_KEY）
// ═══════════════════════════════════════════════════════════════════════════

/// 会话作用域的上下文值：**VAP 地址** + 该地址下的两个存储视图。
///
/// 实例 id、物理目录、会话视图、工作区视图都描述同一件事：这个会话在地址空间
/// 里的位置。本类型把它们收成一份——地址是身份，视图是它在该地址上的可寻址面，
/// 于是插件不必再分别取「id」「目录」「provider」，也不会各自拼物理路径。
///
/// - [`Self::addr`] 是**对外身份**，形如 `<scheme>://<会话插件段>/<id>`；别的插件
///   拿它寻址，不需要一个单独的「目录」或「provider」键。
/// - [`Self::id`] 只给**必须落 id 的内部面**用（事实源路径、审计字段、授权矩阵的
///   绑定行）。它不是第二个身份，是地址段里的那一段——不得拿它拼路径。
/// - [`Self::store`] 是该地址树的根视图（实现 `Plugin`，答 vdfs 动作）；没有会话
///   目录时为空：作用域不存在是正常降级，不是故障。
/// - [`Self::work_store`] 是 `work/` 段的工作区视图，相对根是 workdir 本身——读方
///   因此不必知道段名。
#[derive(Clone)]
pub struct AgentHome {
    addr: String,
    store: Option<Arc<dyn crate::kernel::plugin::Plugin>>,
    work: Option<Arc<dyn crate::kernel::plugin::Plugin>>,
}

impl AgentHome {
    pub fn new(
        addr: impl Into<String>,
        store: Option<Arc<dyn crate::kernel::plugin::Plugin>>,
    ) -> Self {
        Self {
            addr: addr.into(),
            store,
            work: None,
        }
    }

    /// 带工作区视图的构造：`store` 是会话地址树（含 `work/` 段），`work` 是工作区
    /// 自己的相对根（地址相对 workdir，消费方不必自己拼段名）。
    pub fn with_work(
        addr: impl Into<String>,
        store: Option<Arc<dyn crate::kernel::plugin::Plugin>>,
        work: Option<Arc<dyn crate::kernel::plugin::Plugin>>,
    ) -> Self {
        Self {
            addr: addr.into(),
            store,
            work,
        }
    }

    /// 会话的 VAP 地址（`<scheme>://agent/<id>`）——跨插件可见的唯一身份。
    pub fn addr(&self) -> &str {
        &self.addr
    }

    /// 地址段里的会话 id。**只给内部身份面用**（事实源 / 审计 / 授权绑定），
    /// 不拿它拼路径——路径一律经 [`Self::store`] 的相对地址走。
    pub fn id(&self) -> &str {
        agent_id_of(&self.addr).unwrap_or("")
    }

    /// 该地址下的存储视图（会话数据根）；无会话目录时为 `None`（作用域不存在）。
    pub fn store(&self) -> Option<Arc<dyn crate::kernel::plugin::Plugin>> {
        self.store.clone()
    }

    /// 工作区视图（相对根 = workdir）；没选工作区时为 `None`。
    ///
    /// 它与 [`Self::store`] 是同一会话地址树上的两个根，但地址都按**各自的相对根**
    /// 给——读工作区的插件不必知道 `work/` 这一段叫什么。
    pub fn work_store(&self) -> Option<Arc<dyn crate::kernel::plugin::Plugin>> {
        self.work.clone()
    }
}

/// 会话地址里工作区的段名：`<scheme>://agent/<id>/work/**` 解析到工作区根。
///
/// 工作区不再是独立的上下文键——它就是会话地址下的这一段。读者（memory /
/// setting / tool）拼相对地址时只认这一个常量，不各自写 `"work"`。
pub const AGENT_WORK_SEGMENT: &str = "work";

/// 从会话地址里取 id：`<scheme>://<插件段>/<id>[/…]` → `<id>`。
///
/// 只按**形状**判（方案前缀 + 插件段后的第一段），不比对插件段名：段名是部署
/// 身份，sdk 不认识它（`V-003`），地址由部署层生产（`providers::agent_session_addr`）。
/// 会话 id 本身不含 `/`，故只取首段；不是本方案地址时返回 `None`。
///
/// 判前缀用的是字面比较而不是 [`crate::sdk::address::is_virtual_addr`]：后者要求
/// vdfs 插件已把根名静态声明进构建（`inventory`），而会话地址的解析在**没有 vdfs
/// 装配**的测试 / 子进程里同样必须成立。
pub fn agent_id_of(addr: &str) -> Option<&str> {
    let trimmed = addr.trim_start_matches('/');
    if !trimmed
        .get(..crate::sdk::address::VAP_SCHEME.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(crate::sdk::address::VAP_SCHEME))
    {
        return None;
    }
    let rest = crate::sdk::address::strip_vap_scheme(addr);
    let mut segments = rest.split('/');
    segments.next()?; // 插件段：部署身份，这里只跳过、不解释
    segments.next().filter(|id| !id.is_empty())
}

/// 会话作用域 Key —— **键与值同住**（值是 [`AgentHome`]，本域类型）。
///
/// 进程内专用：值里带存储视图（trait object），没有进程外形态。线上表达（URI）
/// 由 [`AgentHome::addr`] 给出，跨进程链路由 route 的地址参数承载。
pub struct AgentKeyKey;
impl SymbioKey for AgentKeyKey {
    type Value = AgentHome;
    const WIRE: bool = false;
    fn name(&self) -> &'static str {
        "agent_key"
    }
    fn parse(&self, _s: &str) -> Option<Self::Value> {
        None
    }
    fn format(&self, v: &Self::Value) -> String {
        v.addr().to_string()
    }
}
pub const AGENT_KEY: AgentKeyKey = AgentKeyKey;

/// 读会话 id（无会话 / 地址段为空 ⇒ 空串）。
///
/// 只给**必须落 id 的内部面**用：事实源路径、审计字段、授权绑定行。路径一律经
/// [`AgentHome::store`] 的相对地址走，不拿这个 id 拼目录。
pub fn agent_id_in(ctx: &dyn crate::kernel::plugin::PluginInvokeRequest) -> String {
    agent_home_of(ctx)
        .map(|home| home.id().to_string())
        .unwrap_or_default()
}

/// 读会话作用域（无会话 ⇒ `None`）。
pub fn agent_home_of(ctx: &dyn crate::kernel::plugin::PluginInvokeRequest) -> Option<AgentHome> {
    use crate::kernel::plugin::PluginInvokeRequestExt;
    ctx.get(AGENT_KEY)
}

/// 路径比较键：分隔符归一 + Windows 大小写不敏感（与 `local/policy` 同口径，
/// 但那是插件内的工具，core 不反向依赖插件）。
fn path_key(p: &Path) -> String {
    let mut s = p.to_string_lossy().replace('\\', "/");
    if let Some(rest) = s.strip_prefix("//?/") {
        s = rest.to_string();
    }
    if cfg!(windows) {
        s.make_ascii_lowercase();
    }
    s
}

// ═══════════════════════════════════════════════════════════════════════════
// ctx 通道（收集期槽 → 轮 ctx → 工具 ctx）
// ═══════════════════════════════════════════════════════════════════════════

/// Agent 权限作用域 Key —— **键与值同住**。
///
/// 值类型带 [`AgentScope`]（本域类型），故键住本域。键名（`agent_perms`）是 ctx
/// 上的内部协议面。
///
/// ## 为什么值是 `Arc<OnceLock<..>>` 而不是 `AgentScope`
///
/// 解析方（owner 插件）与消费方（web / vdfs 工具）在**同一次 traverse 里根本
/// 见不到彼此的 ctx**：容器对每个子插件各 fork 一份（`Composite::traverse`），
/// 插件写在自己那份上，兄弟与收集方都看不见。可变的共享槽因此是必需的——
/// 与能力收集期错误桶（`CAPABILITY_ERRORS`）同一条路，差别只在那边是
/// `Arc<Mutex<Vec<_>>>`（可多次追加），这边是 `Arc<OnceLock<_>>`（一次解析）。
///
/// 收集方（agent 的 `collect_capabilities`）在 traverse **之前**建槽、
/// **之后**把同一个 `Arc` 挂回轮 ctx——于是工具执行期从 ctx 读到的就是它。
pub struct AgentPermsKey;
impl SymbioKey for AgentPermsKey {
    type Value = Arc<OnceLock<AgentScope>>;
    /// 进程内专用：`Arc<OnceLock<..>>` 无字符串 / JSON 形态
    const WIRE: bool = false;
    fn name(&self) -> &'static str {
        "agent_perms"
    }
    fn parse(&self, _s: &str) -> Option<Self::Value> {
        None
    }
    fn format(&self, _v: &Self::Value) -> String {
        "agent_perms".to_string()
    }
}
pub const AGENT_PERMS: AgentPermsKey = AgentPermsKey;

/// 收集方在 traverse 前建槽（重复调用无副作用——已有槽就复用）。
///
/// 发布方（[`AgentScope::publish`]）也自备一遍：两个入口共用一个幂等建槽，
/// 与 `capability` 错误桶（`capability_init_error_bucket` /
/// `capability_report_error`）同一条形态。
pub fn agent_perms_init_slot(ctx: &Arc<dyn PluginInvokeRequest>) {
    if ctx.get(AGENT_PERMS).is_none() {
        ctx.set(AGENT_PERMS, Arc::new(OnceLock::new()));
    }
}

/// 消费方（工具）读作用域。**没有槽 / 槽是空的 = 本会话没有选中 Agent**
/// ⇒ 宿主态（`agent:main`，无 manifest 可声明），不做 Agent 级过滤。
pub fn agent_perms_of(ctx: &dyn PluginInvokeRequest) -> Option<AgentScope> {
    ctx.get(AGENT_PERMS).and_then(|slot| slot.get().cloned())
}

#[cfg(test)]
mod tests;
