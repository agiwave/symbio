use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_list;
use symbio_plugin_api::vdfs_mkdir;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_root;
use symbio_plugin_api::vdfs_stat;
use symbio_plugin_api::vdfs_unwatch;
use symbio_plugin_api::vdfs_watch;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    plugin_dir_from_ctx, respond, respond_empty, vdfs_notify_change, vdfs_unwatch_changes,
    vdfs_watch_changes, ActionRequest, DetailDefinition, DetailField, Plugin, PluginDir,
    PluginError, PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta,
    PluginPayload, VdfsAccess, VdfsChange, VdfsChangeSink, VdfsContent, VdfsError, VdfsItem,
    VdfsNode, VdfsResult, VDFS_SINK,
};
use tokio::sync::Mutex;

const PLUGIN_ID: &str = "profile";
const PROFILE_FILE: &str = "profile.json";
const MAX_AVATAR_BYTES: usize = 2 * 1024 * 1024;
/// 动作：上传当前用户头像（只作用于 `me/avatar`）。
const ACTION_AVATAR_UPLOAD: &str = "profile.avatar_upload";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct AvatarUploadRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    payload: Option<Value>,
}

impl ActionRequest for AvatarUploadRequest {
    const ACTION_KEY: &'static str = ACTION_AVATAR_UPLOAD;
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Profile {
    name: String,
    #[serde(default)]
    bio: String,
    #[serde(default)]
    avatar_ext: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Participant {
    principal: Principal,
    source_plugin: String,
    description: String,
    detail_ref: String,
    membership: Membership,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Principal {
    principal_adr: String,
    title: String,
    /// 头像地址；**没设置头像时为 `None`**
    ///
    /// 不能无条件给地址：前端拿到地址就会去读，读到「尚未设置头像」就是一次
    /// 必然失败的请求（控制台里满屏 400）。「有没有头像」只有 provider 知道，
    /// 所以由这里如实回答。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    avatar_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Membership {
    auto_join: bool,
    required: bool,
    removable: bool,
}

pub struct ProfilePlugin {
    dir: PluginDir,
    router: Option<Weak<dyn Plugin>>,
    mutation: Mutex<()>,
}

impl ProfilePlugin {
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID);
        let plugin = Self {
            dir,
            router: ctx.parent(),
            mutation: Mutex::new(()),
        };
        if let Err(error) = plugin.ensure_default_sync() {
            symbio_plugin_api::plugin_warn!("profile", "初始化用户资料失败：{error}");
        }
        Arc::new(plugin) as Arc<dyn Plugin>
    }

    pub fn metadata() -> PluginMeta {
        PluginMeta::new("profile", "我的")
            .with_description("当前用户资料与群聊固定成员")
            .with_version("0.1.0")
            // 单人头像：当前用户在群聊里的身份与资料。
            .with_icon(r#"<circle cx="12" cy="7.5" r="4.5"/><path d="M3 21v-1a9 9 0 0 1 18 0v1"/>"#)
            .with_root_access(VdfsAccess::LIST_TRAVERSE)
    }

    fn profile_path(&self) -> PathBuf {
        self.dir.dir().join("me").join(PROFILE_FILE)
    }

    fn ensure_default_sync(&self) -> Result<(), String> {
        if self.profile_path().exists() {
            return Ok(());
        }
        if let Some(parent) = self.profile_path().parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let profile = Profile {
            name: "我".to_string(),
            ..Default::default()
        };
        let text = serde_json::to_vec_pretty(&profile).map_err(|e| e.to_string())?;
        std::fs::write(self.profile_path(), text).map_err(|e| e.to_string())
    }

    async fn load(&self) -> Result<Profile, String> {
        let text = tokio::fs::read_to_string(self.profile_path())
            .await
            .map_err(|e| format!("读取用户资料失败：{e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("解析用户资料失败：{e}"))
    }

    async fn save(&self, profile: &Profile) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(profile).map_err(|e| e.to_string())?;
        let tmp = self.profile_path().with_extension("tmp");
        tokio::fs::write(&tmp, text)
            .await
            .map_err(|e| format!("写入用户资料失败：{e}"))?;
        tokio::fs::rename(tmp, self.profile_path())
            .await
            .map_err(|e| format!("替换用户资料失败：{e}"))
    }

    async fn participant(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> Result<Participant, PluginError> {
        let profile = self.load().await.map_err(PluginError::InternalError)?;
        let root = self.root_addr(ctx).await?;
        Ok(Participant {
            principal: Principal {
                principal_adr: symbio_plugin_api::PRINCIPAL_USER.to_string(),
                title: profile.name,
                avatar_ref: (!profile.avatar_ext.trim().is_empty())
                    .then(|| format!("{root}/{PLUGIN_ID}/me/avatar")),
            },
            source_plugin: PLUGIN_ID.to_string(),
            description: profile.bio,
            // 资料条目本身就是表单资源：`me` 即详情地址（`me/profile.json` 仍可读，
            // 但那是兼容形态，UI 打开父目录 + 选中 `me` 才落在表单上）。
            detail_ref: format!("{root}/{PLUGIN_ID}/me"),
            membership: Membership {
                auto_join: true,
                required: true,
                removable: false,
            },
        })
    }

    async fn upload_avatar(&self, payload: &Value) -> VdfsResult<()> {
        let b64 = payload
            .get("b64")
            .and_then(Value::as_str)
            .ok_or_else(|| VdfsError::invalid("头像缺少 b64 内容"))?;
        let mime = payload
            .get("mime")
            .and_then(Value::as_str)
            .unwrap_or("image/png");
        let bytes = BASE64
            .decode(b64)
            .map_err(|e| VdfsError::invalid(format!("头像 base64 非法：{e}")))?;
        if bytes.is_empty() || bytes.len() > MAX_AVATAR_BYTES {
            return Err(VdfsError::invalid("头像必须小于 2 MiB"));
        }
        let ext = match (mime, &bytes[..4]) {
            ("image/png", [0x89, b'P', b'N', b'G']) => "png",
            ("image/jpeg", [0xff, 0xd8, 0xff, _]) => "jpg",
            ("image/gif", b"GIF8") => "gif",
            ("image/webp", _) if bytes.len() > 12 && &bytes[8..12] == b"WEBP" => "webp",
            _ => return Err(VdfsError::invalid("头像仅支持 PNG、JPEG、GIF 或 WebP")),
        };
        let mut profile = self.load().await.map_err(VdfsError::internal)?;
        if !profile.avatar_ext.is_empty() && profile.avatar_ext != ext {
            let old = self
                .dir
                .dir()
                .join("me")
                .join(format!("avatar.{}", profile.avatar_ext));
            if let Err(error) = tokio::fs::remove_file(old).await {
                if error.kind() != std::io::ErrorKind::NotFound {
                    symbio_plugin_api::plugin_warn!("profile", "删除旧头像失败：{error}");
                }
            }
        }
        tokio::fs::write(
            self.dir.dir().join("me").join(format!("avatar.{ext}")),
            bytes,
        )
        .await
        .map_err(|e| VdfsError::internal(format!("保存头像失败：{e}")))?;
        profile.avatar_ext = ext.to_string();
        self.save(&profile).await.map_err(VdfsError::internal)?;
        vdfs_notify_change(PLUGIN_ID, "me/avatar");
        Ok(())
    }

    async fn root_addr(&self, ctx: &Arc<dyn PluginInvokeRequest>) -> Result<String, PluginError> {
        let router = self
            .router
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or_else(|| PluginError::InternalError("缺少父容器路由".into()))?;
        let call = ctx.fork();
        let _ = call.set_payload(vdfs_root::ACTION_KEY);
        // 裸 `vdfs` = 进入地址空间（动作 `vdfs.root`）：route 路径取插件目录名常量，
        // 改名会编译失败，不在调用点手写字符串。
        let response = router
            .route(symbio_plugin_api::PLUGIN_ID_VDFS.to_string(), call)
            .await?;
        let value = response
            .get::<vdfs_list::Response>()
            .map_err(PluginError::InternalError)?;
        // 归一化保留方案根（`<scheme>://` 的 `//` 不是尾斜杠），其余尾斜杠折掉。
        let path = symbio_plugin_api::vdfs_normalize_path(&value.path);
        if path.is_empty() {
            return Err(PluginError::InternalError("vdfs/root 未返回根地址".into()));
        }
        Ok(path)
    }
}

impl ProfilePlugin {
    /// 动作分发：route 按动作标识转入（`path` 是地址参数）；各分支自旧
    /// `VdfsProvider::dispatch` 原样搬迁，信封换成契约 + `respond` / `respond_empty`。
    async fn handle_actions(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let path = path.trim_matches('/');
        match ctx.payload_key().as_deref() {
            // 跨插件动作：成员发现。地址是本插件根，动词在动作标识上——和资源动作
            // 一样走这张表，不再在 route 入口按名字先分流。
            Some(symbio_plugin_api::participants_list::ACTION_KEY) => {
                respond(&vec![self.participant(ctx).await?])
            }
            Some(vdfs_list::Request::ACTION_KEY) => {
                let items = match path {
                    // 「我的」= 一张资料表：条目本身是表单资源，点一下就能改，
                    // 不必先进入目录再点 `profile.json`。
                    "" => vec![VdfsItem::new(profile_node())],
                    // 兼容旧地址：`me/profile.json` 与 `me/avatar` 仍可寻址。
                    "me" => vec![
                        VdfsItem::new(
                            VdfsNode::file(PROFILE_FILE, "个人资料", VdfsAccess::READ_WRITE)
                                .with_ext("form"),
                        ),
                        VdfsItem::new(
                            VdfsNode::file("avatar", "头像", VdfsAccess::READ).with_ext("image"),
                        ),
                    ],
                    _ => return Err(VdfsError::not_found(format!("路径不存在：{path}")).into()),
                };
                respond(&items)
            }
            Some(vdfs_stat::ACTION_KEY) => {
                let node = match path {
                    "" => VdfsNode::dir("", "我的", VdfsAccess::LIST_TRAVERSE),
                    "me" => profile_node(),
                    "me/profile.json" => {
                        let mut node =
                            VdfsNode::file(PROFILE_FILE, "个人资料", VdfsAccess::READ_WRITE)
                                .with_ext("form");
                        node.schema = serde_json::to_value(profile_definition()).ok();
                        node
                    }
                    "me/avatar" => {
                        VdfsNode::file("avatar", "头像", VdfsAccess::READ).with_ext("image")
                    }
                    _ => return Err(VdfsError::not_found(format!("路径不存在：{path}")).into()),
                };
                respond(&node)
            }
            Some(vdfs_read::ACTION_KEY) => match path {
                "me" | "me/profile.json" => {
                    let profile = self.load().await.map_err(VdfsError::internal)?;
                    respond(
                        &VdfsContent::text(
                            serde_json::to_string_pretty(&profile)
                                .map_err(|e| VdfsError::internal(e.to_string()))?,
                        )
                        .with_mime("application/json"),
                    )
                }
                "me/avatar" => {
                    let profile = self.load().await.map_err(VdfsError::internal)?;
                    if profile.avatar_ext.is_empty() {
                        return Err(VdfsError::not_found("尚未设置头像").into());
                    }
                    let bytes = tokio::fs::read(
                        self.dir
                            .dir()
                            .join("me")
                            .join(format!("avatar.{}", profile.avatar_ext)),
                    )
                    .await
                    .map_err(|e| VdfsError::internal(format!("读取头像失败：{e}")))?;
                    let mime = match profile.avatar_ext.as_str() {
                        "jpg" => "image/jpeg",
                        "gif" => "image/gif",
                        "webp" => "image/webp",
                        _ => "image/png",
                    };
                    let len = bytes.len() as u64;
                    let encoded = BASE64.encode(bytes);
                    respond(&VdfsContent::binary(encoded, len).with_mime(mime))
                }
                _ => Err(VdfsError::invalid("该路径不是可读文件").into()),
            },
            Some(vdfs_write::Request::ACTION_KEY) => {
                let req: vdfs_write::Request = ctx.payload()?;
                let _guard = self.mutation.lock().await;
                if path != "me" && path != "me/profile.json" {
                    return Err(forbidden("头像必须通过 upload 动作更新").into());
                }
                let mut profile: Profile = serde_json::from_slice(
                    req.content.text.as_deref().unwrap_or_default().as_bytes(),
                )
                .map_err(|e| VdfsError::invalid(format!("个人资料格式错误：{e}")))?;
                profile.name = profile
                    .name
                    .trim()
                    .chars()
                    .take(40)
                    .collect::<String>()
                    .trim()
                    .to_string();
                if profile.name.is_empty() {
                    return Err(VdfsError::invalid("名称不能为空").into());
                }
                if profile.bio.chars().count() > 300 {
                    return Err(VdfsError::invalid("介绍不能超过 300 个字符").into());
                }
                let current = self.load().await.map_err(VdfsError::internal)?;
                profile.avatar_ext = current.avatar_ext;
                self.save(&profile).await.map_err(VdfsError::internal)?;
                drop(_guard);
                vdfs_notify_change(PLUGIN_ID, "me/profile.json");
                respond(&vdfs_write::Response {
                    adr: None,
                    name: None,
                    created: false,
                })
            }
            // 「我的」是单例（`profile_node().undeletable()`）：删除恒被拒绝
            Some(vdfs_delete::Request::ACTION_KEY) => Err(forbidden("个人资料不可删除").into()),
            Some(vdfs_mkdir::ACTION_KEY) => Err(forbidden("资料目录由系统管理").into()),
            Some(AvatarUploadRequest::ACTION_KEY) => {
                let req: AvatarUploadRequest = ctx.payload()?;
                if path != "me/avatar" {
                    return Err(
                        VdfsError::not_found(format!("动作只对头像地址可用：{path}")).into(),
                    );
                }
                let _guard = self.mutation.lock().await;
                self.upload_avatar(req.payload.as_ref().unwrap_or(&json!({})))
                    .await?;
                respond(&symbio_plugin_api::action::Outcome {
                    ok: true,
                    message: "头像已更新".into(),
                    data: None,
                })
            }
            Some(vdfs_watch::ACTION_KEY) => {
                // sink 缺席即静默：订阅登记照记，变更无处投递（无编排方的 watch）
                let sink: VdfsChangeSink = ctx
                    .get(VDFS_SINK)
                    .unwrap_or_else(|| Arc::new(|_: VdfsChange| {}) as VdfsChangeSink);
                vdfs_watch_changes(PLUGIN_ID, path, sink).await?;
                respond_empty()
            }
            Some(vdfs_unwatch::ACTION_KEY) => {
                vdfs_unwatch_changes(PLUGIN_ID, path).await?;
                respond_empty()
            }
            _ => Err(VdfsError::not_found(format!("未知动作：{path}")).into()),
        }
    }
}

#[async_trait]
impl Plugin for ProfilePlugin {
    fn meta(&self) -> PluginMeta {
        Self::metadata()
    }

    async fn route(
        self: Arc<Self>,
        path: String,
        ctx: Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let path = path.strip_prefix('/').unwrap_or(&path);
        // 统一入口：带动作标识的调用交动作表按标识分派（`path` 是地址参数）——
        // 本插件地址面的动作（`vdfs.*`）与私有动作（`profile.avatar_upload`）、
        // 以及跨插件动作（`participants.list`）都在同一张表里；未知动作在那里
        // 报 `NotImplemented`，不在这里用路径前缀猜。
        if ctx.payload_key().is_some() {
            return self.handle_actions(path, &ctx).await;
        }
        Err(PluginError::NotFound("[profile] 未知路由".into()))
    }
}

symbio_plugin_api::submit_object_creator!(PLUGIN_ID, ProfilePlugin::build, dyn Plugin);

/// 「我的」条目节点：个人资料表单（后端下发定义，前端只按 `ext = form` 渲染）。
fn profile_node() -> VdfsNode {
    // `undeletable`：「我的」是**单例**——删除它既没有语义（下一个 `read` 又会
    // 落回默认资料），`Delete` 也恒被本插件拒绝。由 provider 声明不可删，
    // 机制便不再补那个注定失败的按钮。
    let mut node = VdfsNode::file("me", "个人资料", VdfsAccess::READ_WRITE)
        .with_ext("form")
        .undeletable();
    node.description = Some("群聊中显示的名称与介绍".to_string());
    node.schema = serde_json::to_value(profile_definition()).ok();
    node
}

fn profile_definition() -> DetailDefinition {
    DetailDefinition::form(
        "个人资料",
        vec![
            DetailField::text("name", "名称", "群聊中显示的名称"),
            DetailField {
                widget: "textarea".into(),
                ..DetailField::text("bio", "介绍", "一句话介绍你自己")
            },
        ],
    )
}

fn forbidden(message: &str) -> VdfsError {
    VdfsError::Forbidden(message.to_string())
}

#[cfg(test)]
#[path = "plugin.test.rs"]
mod tests;
