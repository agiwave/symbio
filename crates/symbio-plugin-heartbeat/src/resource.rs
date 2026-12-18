//! 心跳配置资源面（`<根>/heartbeat/config`）：经通用 `vdfs_write` 设置当前智能体的心跳。
//!
//! ## 它读写的是**别人的存储**，走的是地址面
//!
//! 配置真源仍是 `Agent.metadata.heartbeat`：`stat(agent)` 读旧值、`write(agent)` 写
//! `{metadata:{heartbeat:{…}}}`，浅合并由智能体侧写窗口完成。
//!
//! ## 为什么读配置也要求智能体上下文
//!
//! 心跳是**每个智能体**的属性；没有智能体作用域就无从回答「哪一份配置」。
//! 根目录列表与节点自描述不需要智能体上下文，只有读正文 / 写配置需要。
//!
//! ## 校验留在这里
//!
//! 间隔下限与非空提示词是设置判据，不是存储判据；写进存储的必须已经是合法配置。

use super::plugin::HeartbeatPlugin;
use super::setting::HeartbeatConfig;
use serde_json::{json, Value};
use std::sync::Arc;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    action_call, descend_addr, join_addr, plugin_error_as_vdfs, respond, strip_vap_scheme,
    vdfs_node_of, vdfs_notify_change, ActionRequest, Plugin, PluginError, PluginInvokeRequest,
    PluginInvokeRequestExt, PluginInvokeResponse, PluginMessageWire, PluginPayload, VdfsAccess,
    VdfsCaller, VdfsContent, VdfsError, VdfsItem, VdfsNode,
};

const SEG_CONFIG: &str = "config";
const LABEL: &str = "心跳任务";
const CONFIG_LABEL: &str = "心跳配置";

/// 心跳间隔下限（秒）：调度器扫描周期 15s + 抖动 0-30s，低于 10s 的间隔
/// 没有可观测意义，只会制造密集空转。
///
/// **注入时随调度节奏一起收紧**（[`super::scheduler::min_interval_secs`]）：e2e 把
/// tick 压到 1s 后，「低于 10s 无意义」的前提不再成立——1s 间隔配 1s tick 恰好是
/// 「到点即触发」的最小可观测粒度。不收紧的话，e2e 只能装 10s 间隔、真等 10s 空闲，
/// tick 注入的收益被间隔门槛吃掉。生产路径不注入，下限仍是 10s。
const MIN_INTERVAL_SECS: u64 = 10;

/// 当前生效的间隔下限（注入值优先，否则出厂值）。
fn min_interval_secs() -> u64 {
    super::scheduler::min_interval_secs().unwrap_or(MIN_INTERVAL_SECS)
}

/// 完整资源地址（变更通知按它匹配前缀）。
pub(crate) fn config_adr() -> String {
    let root = symbio_plugin_api::declared_addr_root().unwrap_or(symbio_plugin_api::VAP_SCHEME);
    join_addr(
        root,
        &format!("{}/{SEG_CONFIG}", crate::PLUGIN_ID_HEARTBEAT),
    )
}

/// 读写同名字段：`enabled` 是契约主字段（读面就返回它），写面再给 `action`
/// 只是保留旧写法。两者同给时 action 优先，避免既有调用漂移。
fn action_of_payload(payload: &Value) -> String {
    payload
        .get("action")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            payload
                .get("enabled")
                .and_then(Value::as_bool)
                .map(|on| if on { "set" } else { "cancel" }.to_string())
        })
        .unwrap_or_else(|| "set".to_string())
}

fn schema_contract() -> Value {
    json!({
        "own": {
            "type": "object",
            "description": "心跳配置资源：写入 JSON 对象设置当前智能体的心跳任务",
            "properties": {
                "enabled": {
                    "type": "boolean",
                    "description": "与读面同名字段：true=启用并更新参数，false=停用（配置保留，可再次启用）"
                },
                "action": {
                    "type": "string",
                    "enum": ["set", "cancel"],
                    "description": "旧写法，与 enabled 同义；两者都给时以 action 为准"
                },
                "interval_seconds": {
                    "type": "integer",
                    "description": "空闲多少秒后触发（set 可选，默认 300，最小 10）"
                },
                "prompt": {
                    "type": "string",
                    "description": "心跳触发时发送的提示词（set 可选；启用时必须非空——沿用已有值或本次提供）"
                },
                "include_history": {
                    "type": "boolean",
                    "description": "触发时是否携带智能体历史（默认 true；false 为无上下文心跳）"
                }
            }
        },
        "body": {
            "type": "string",
            "contentMediaType": "application/json",
            "description": "当前心跳配置 JSON：{\"enabled\":bool,\"interval_seconds\":整数,\"prompt\":\"...\",\"include_history\":bool}。原样写回即可；enabled=false 表示停用，配置仍保留。"
        }
    })
}

fn config_node() -> VdfsNode {
    VdfsNode::file(SEG_CONFIG, CONFIG_LABEL, VdfsAccess::READ_WRITE)
        .with_description("当前智能体的心跳任务配置；空闲达到间隔后自动发送提示词触发一轮工作")
        // 单例资源：不可删除（停用走 `action = "cancel"`，见契约 `body`）。
        .undeletable()
        .with_schema_contract(schema_contract())
}

/// 本请求的**智能体地址**（跨插件唯一的身份形态）；无智能体作用域 ⇒ `None`。
fn agent_adr(ctx: &dyn PluginInvokeRequest) -> Option<String> {
    symbio_plugin_api::agent_home_of(ctx).map(|home| home.addr().to_string())
}

/// 读智能体的 metadata 整块（`stat` 的 `attributes.metadata`，与清单同一投影口径）。
async fn read_metadata(
    parent: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    agent: &str,
) -> Result<Value, PluginError> {
    let rel = strip_vap_scheme(agent);
    let resp = action_call(parent, rel, vdfs_read::Request::node_only(), ctx).await?;
    let node = vdfs_node_of(resp).map_err(|e| PluginError::InternalError(e.to_string()))?;
    Ok(node
        .attributes
        .get("metadata")
        .cloned()
        .unwrap_or_else(|| json!({})))
}

/// 写回整块 `heartbeat` 配置（浅合并按顶层键替换）。
async fn save(
    parent: &Arc<dyn Plugin>,
    ctx: &Arc<dyn PluginInvokeRequest>,
    agent: &str,
    hb: &HeartbeatConfig,
) -> Result<(), PluginError> {
    let body = json!({ "metadata": { "heartbeat": hb.view() } });
    let addr = join_addr(&descend_addr("", ""), strip_vap_scheme(agent));
    let mut metadata = json!({ "path": &addr });
    metadata[symbio_plugin_api::PLUGIN_ACTION_KEY] = json!(vdfs_write::Request::ACTION_KEY);
    let invoke = PluginMessageWire {
        metadata,
        payload: json!({
            "content": { "text": body.to_string() },
        }),
    };
    // 写入目标与切片由资源代码固定，经可信分发桥执行，不把 Manager 身份暴露给 Model。
    if let Some(result) = symbio_http::dispatch_agent_invoke(invoke, VdfsCaller::Manager).await {
        return result.map(|_| ()).map_err(PluginError::InternalError);
    }
    action_call(
        parent,
        strip_vap_scheme(agent),
        vdfs_write::Request {
            content: VdfsContent::text(body.to_string()),
        },
        ctx,
    )
    .await
    .map_err(plugin_error_as_vdfs)?;
    Ok(())
}

fn internal_vdfs(e: PluginError) -> VdfsError {
    match e {
        PluginError::NotFound(m) => VdfsError::not_found(m),
        PluginError::Forbidden(m) => VdfsError::Forbidden(m),
        PluginError::ValidationError(m) => VdfsError::invalid(m),
        other => VdfsError::internal(other.to_string()),
    }
}

impl HeartbeatPlugin {
    /// 读取当前作用域的心跳配置（需要智能体上下文与父容器）。
    async fn current_config(
        &self,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> Result<(String, HeartbeatConfig), VdfsError> {
        let parent = self
            .parent_plugin()
            .ok_or_else(|| VdfsError::internal("无法取得本作用域的 VDFS 视图"))?;
        let agent = agent_adr(ctx.as_ref())
            .ok_or_else(|| VdfsError::invalid("心跳配置需要智能体上下文（智能体地址）"))?;
        let metadata = read_metadata(&parent, ctx, &agent)
            .await
            .map_err(internal_vdfs)?;
        Ok((agent, HeartbeatConfig::from_metadata(&metadata)))
    }

    /// 动作分发：插件根列资源，`config` 读当前配置 / 写 `action=set|cancel`。
    pub(crate) async fn handle_actions(
        &self,
        path: &str,
        ctx: &Arc<dyn PluginInvokeRequest>,
    ) -> PluginInvokeResponse<PluginPayload> {
        let path = path.trim_matches('/');
        match ctx.payload_key().as_deref() {
            Some(vdfs_read::Request::ACTION_KEY) => {
                let req: vdfs_read::Request = ctx.payload().unwrap_or_default();
                let node = match path {
                    "" => VdfsNode::dir("", LABEL, VdfsAccess::LIST_TRAVERSE)
                        .with_description("心跳任务：智能体空闲后自动开轮调度"),
                    SEG_CONFIG => config_node(),
                    other => {
                        return Err(
                            VdfsError::not_found(format!("[heartbeat] 未知路径：{other}")).into(),
                        )
                    }
                };
                let current = if path == SEG_CONFIG {
                    Some(self.current_config(ctx).await?)
                } else {
                    None
                };
                let out = vdfs_read::Response::at(path, node)
                    .with_children(&req, || async {
                        Ok::<_, VdfsError>(vec![VdfsItem::new(config_node())])
                    })
                    .await?
                    .with_body(&req, || async {
                        let Some((_, hb)) = &current else {
                            return Err(VdfsError::invalid("心跳根没有正文；请读取 config"));
                        };
                        Ok(VdfsContent::text(hb.view().to_string()))
                    })
                    .await?;
                respond(&out)
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                if path != SEG_CONFIG {
                    return Err(VdfsError::not_found(format!(
                        "[heartbeat] 只有 {SEG_CONFIG} 可写：{path}"
                    ))
                    .into());
                }
                let req: vdfs_write::Request = ctx.payload()?;
                let content = &req.content;
                if content.is_dir_write() {
                    return Err(
                        VdfsError::invalid("心跳配置 config 是文本资源，不接受目录写入").into(),
                    );
                }
                if content.binary {
                    return Err(
                        VdfsError::invalid("心跳配置 config 是文本资源，不接受二进制内容").into(),
                    );
                }
                let text = content.as_text().unwrap_or_default();
                let payload: Value = serde_json::from_str(text)
                    .map_err(|e| VdfsError::invalid(format!("心跳配置 JSON 解析失败：{e}")))?;
                if !payload.is_object() {
                    return Err(VdfsError::invalid("心跳配置必须是 JSON 对象").into());
                }

                let parent = self
                    .parent_plugin()
                    .ok_or_else(|| VdfsError::internal("无法取得本作用域的 VDFS 视图"))?;
                let agent = agent_adr(ctx.as_ref())
                    .ok_or_else(|| VdfsError::invalid("心跳配置需要智能体上下文（智能体地址）"))?;
                let metadata = read_metadata(&parent, ctx, &agent)
                    .await
                    .map_err(internal_vdfs)?;
                let mut hb = HeartbeatConfig::from_metadata(&metadata);
                let action = action_of_payload(&payload);
                match action.as_str() {
                    "set" => {
                        if let Some(v) = payload.get("interval_seconds").and_then(Value::as_u64) {
                            let min = min_interval_secs();
                            if v < min {
                                return Err(VdfsError::invalid(format!(
                                    "interval_seconds 不能小于 {min}（调度器扫描周期 15s）"
                                ))
                                .into());
                            }
                            hb.interval_seconds = v;
                        }
                        if let Some(v) = payload.get("prompt").and_then(Value::as_str) {
                            hb.prompt = v.trim().to_string();
                        }
                        if let Some(v) = payload.get("include_history").and_then(Value::as_bool) {
                            hb.include_history = v;
                        }
                        if hb.prompt.is_empty() {
                            return Err(VdfsError::invalid(
                                "心跳任务需要非空 prompt（本次提供，或此前已设置）",
                            )
                            .into());
                        }
                        hb.enabled = true;
                    }
                    "cancel" => {
                        hb.enabled = false;
                    }
                    other => {
                        return Err(VdfsError::invalid(format!(
                            "未知 action: {other}（可选 set/cancel；查看配置请读取该资源）"
                        ))
                        .into());
                    }
                }
                save(&parent, ctx, &agent, &hb)
                    .await
                    .map_err(internal_vdfs)?;
                vdfs_notify_change(&config_adr());
                respond(&vdfs_write::Response {
                    adr: None,
                    name: None,
                    created: false,
                })
            }
            Some(vdfs_delete::ACTION_KEY) => Err(VdfsError::Forbidden(
                "心跳配置不可删除；请写入 action=cancel 停用".into(),
            )
            .into()),
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

#[cfg(test)]
#[path = "resource.test.rs"]
mod tests;
