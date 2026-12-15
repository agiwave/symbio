use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_read;

use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    plugin_dir_from_ctx, plugin_error_as_vdfs, respond, vdfs_notify_change, ActionRequest,
    DetailDefinition, DetailField, Plugin, PluginDir, PluginError, PluginInvokeRequest,
    PluginInvokeRequestExt, PluginInvokeResponse, PluginMeta, PluginPayload, VdfsAccess,
    VdfsContent, VdfsError, VdfsItem, VdfsNode, VdfsResult,
};
use tokio::sync::Mutex;

const PLUGIN_ID: &str = "profile";
const PROFILE_FILE: &str = "profile.json";
const MAX_AVATAR_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Profile {
    name: String,
    #[serde(default)]
    bio: String,
    #[serde(default)]
    avatar_ext: String,
}

use symbio_plugin_api::participant::{Membership, Participant};

pub struct ProfilePlugin {
    dir: PluginDir,
    mutation: Mutex<()>,
}

impl ProfilePlugin {
    pub fn build(ctx: Arc<dyn PluginInvokeRequest>) -> Arc<dyn Plugin> {
        let dir = plugin_dir_from_ctx(&*ctx, PLUGIN_ID);
        let plugin = Self {
            dir,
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
        _ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> Result<Participant, PluginError> {
        let profile = self.load().await.map_err(PluginError::InternalError)?;
        let root = root_addr();
        Ok(Participant {
            name: "me".to_string(),
            principal_adr: symbio_plugin_api::PRINCIPAL_USER.to_string(),
            title: profile.name,
            description: profile.bio,
            // 头像地址；**没设置头像时为 `None`**
            //
            // 不能无条件给地址：前端拿到地址就会去读，读到「尚未设置头像」就是一次
            // 必然失败的请求（控制台里满屏 400）。「有没有头像」只有 provider 知道，
            // 所以由这里如实回答。
            avatar_ref: (!profile.avatar_ext.trim().is_empty())
                .then(|| symbio_plugin_api::join_addr(&root, &format!("{PLUGIN_ID}/me/avatar"))),
            // 资料条目本身就是表单资源：`me` 即详情地址（`me/profile.json` 仍可读，
            // 但那是兼容形态，UI 打开父目录 + 选中 `me` 才落在表单上）。
            detail_ref: symbio_plugin_api::join_addr(&root, &format!("{PLUGIN_ID}/me")),
            source_plugin: PLUGIN_ID.to_string(),
            membership: Membership {
                auto_join: true,
                required: true,
                removable: false,
            },
        })
    }

    async fn upload_avatar(&self, b64: &str, mime: &str) -> VdfsResult<()> {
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
        vdfs_notify_change(&me_adr("avatar"));
        Ok(())
    }
}

/// 体系根地址：静态声明的 `AddrRootDecl`，装配前即可读，不需要问任何插件。
fn root_addr() -> String {
    symbio_plugin_api::declared_addr_root()
        .unwrap_or(symbio_plugin_api::VAP_SCHEME)
        .to_string()
}

/// `me` 下资源的完整展示地址（变更帧路径必须完整，裸相对地址谁也匹配不上）。
fn me_adr(rel: &str) -> String {
    symbio_plugin_api::join_addr(&root_addr(), &format!("{PLUGIN_ID}/me/{rel}"))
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
            // 读一次给齐三面。根是目录（只给 `children`），其余是叶子（只给 `body`）。
            Some(vdfs_read::Request::ACTION_KEY) => {
                let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                let node = match path {
                    "" => VdfsNode::dir("", "我的", VdfsAccess::LIST_TRAVERSE),
                    // 参与方是根的**只读投影**：chat 读它拿到「我」这名固定成员。
                    symbio_plugin_api::participant::SEG => VdfsNode::dir(
                        symbio_plugin_api::participant::SEG,
                        "群聊参与方",
                        VdfsAccess::LIST_TRAVERSE,
                    ),
                    "me" => profile_node(),
                    "me/profile.json" => {
                        // 兼容别名：与 `me` 同一份资料，单例不可删（删除恒被拒绝）。
                        let mut node =
                            VdfsNode::file(PROFILE_FILE, "个人资料", VdfsAccess::READ_WRITE)
                                .with_ext("form")
                                .undeletable();
                        node.schema = serde_json::to_value(profile_definition()).ok();
                        node
                    }
                    "me/avatar" => VdfsNode::file("avatar", "头像", VdfsAccess::READ_WRITE)
                        .with_ext("image")
                        .undeletable(),
                    _ => return Err(VdfsError::not_found(format!("路径不存在：{path}")).into()),
                };
                let out = vdfs_read::Response::at(path, node)
                    .with_children(&req, || async {
                        // 只有根和参与方集合是导航结构：「我的」= 一张资料表，条目本身
                        // 是表单资源，点一下就能改，不必先进入目录再点 `profile.json`。
                        //
                        // `me` 是**文件**节点（表单），访问位里没有 `l`，所以它不给子项面
                        // ——它的旧子地址（`me/profile.json` / `me/avatar`）是兼容别名，
                        // 按地址仍可达，但不作为导航结构出现。
                        Ok::<_, VdfsError>(if path == symbio_plugin_api::participant::SEG {
                            vec![VdfsItem::new(
                                self.participant(ctx)
                                    .await
                                    .map_err(plugin_error_as_vdfs)?
                                    .node(),
                            )]
                        } else {
                            vec![VdfsItem::new(profile_node())]
                        })
                    })
                    .await?
                    .with_body(&req, || async {
                        let content = match path {
                            "me" | "me/profile.json" => {
                                let profile = self.load().await.map_err(VdfsError::internal)?;
                                VdfsContent::text(
                                    serde_json::to_string_pretty(&profile)
                                        .map_err(|e| VdfsError::internal(e.to_string()))?,
                                )
                                .with_mime("application/json")
                            }
                            "me/avatar" => {
                                let profile = self.load().await.map_err(VdfsError::internal)?;
                                if profile.avatar_ext.is_empty() {
                                    return Err(VdfsError::not_found("尚未设置头像"));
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
                                VdfsContent::binary(BASE64.encode(bytes), len).with_mime(mime)
                            }
                            _ => return Err(VdfsError::invalid("该路径不是可读文件")),
                        };
                        Ok(content)
                    })
                    .await?;
                respond(&out)
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                let req: vdfs_write::Request = ctx.payload()?;
                if req.content.is_dir_write() {
                    return Err(forbidden("资料目录由系统管理").into());
                }
                let _guard = self.mutation.lock().await;
                // 头像是二进制资源：内容就是这次写入的 b64 + mime（标准 `vdfs.write`）。
                if path == "me/avatar" {
                    let b64 = req
                        .content
                        .b64
                        .as_deref()
                        .ok_or_else(|| VdfsError::invalid("头像缺少 b64 内容"))?;
                    let mime = req.content.mime.as_deref().unwrap_or("image/png");
                    self.upload_avatar(b64, mime).await?;
                    drop(_guard);
                    return respond(&vdfs_write::Response {
                        adr: None,
                        name: None,
                        created: false,
                    });
                }
                if path != "me" && path != "me/profile.json" {
                    return Err(forbidden("资料目录由系统管理").into());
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
                vdfs_notify_change(&me_adr("profile.json"));
                respond(&vdfs_write::Response {
                    adr: None,
                    name: None,
                    created: false,
                })
            }
            // 「我的」是单例（`profile_node().undeletable()`）：删除恒被拒绝
            Some(vdfs_delete::ACTION_KEY) => Err(forbidden("个人资料不可删除").into()),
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
        // 本插件地址面的动作（`vdfs.*`，含头像的标准写）都在同一张表里；
        // 未知动作在那里报 `Unknown`，不在这里用路径前缀猜。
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
    // 头像归 me/avatar 独占：一句归属说明即可，不展开读写面差异。
    node.description = Some("群聊中显示的名称与介绍；头像走 me/avatar".to_string());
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
            // 正文有这一格，表单就以只读形态展示它：一个字段一处声明，
            // 不再出现「正文有、表单无」的错位；写入仍由 me/avatar 独占。
            DetailField {
                key: "avatar_ext".into(),
                label: "头像格式".into(),
                widget: "static".into(),
                description: Some("头像格式由 me/avatar 写入，此处只读".into()),
                ..Default::default()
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
