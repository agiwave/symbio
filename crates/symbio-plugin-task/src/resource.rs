//! 任务表资源面（`<根>/task/table`）：清单声明经通用 `vdfs_write` 落格。
//!
//! 写地址只有这一处；节点自描述给出 `todos[]` 契约，读正文是可改写的 JSON 模板。
//! 持久真相仍是 `task.*` 事实：本模块只校验载荷并应答，落格由
//! [`super::task::TaskTable`] 交出草稿。

use crate::PLUGIN_ID_TASK as OWNER;
use serde_json::{json, Value};
use std::sync::Arc;
use symbio_plugin_api::vdfs_delete;
use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::vdfs_write;
use symbio_plugin_api::{
    join_addr, respond, strip_vap_scheme, vdfs_notify_change, ActionRequest, PluginError,
    PluginInvokeRequest, PluginInvokeRequestExt, PluginInvokeResponse, PluginPayload, VdfsAccess,
    VdfsContent, VdfsError, VdfsItem, VdfsNode,
};

const SEG_TABLE: &str = "table";
const LABEL: &str = "任务";
const TABLE_LABEL: &str = "任务表";

/// 完整资源地址（变更通知按它匹配前缀）。
pub(crate) fn table_adr() -> String {
    let root = symbio_plugin_api::declared_addr_root().unwrap_or(symbio_plugin_api::VAP_SCHEME);
    join_addr(root, &format!("{OWNER}/{SEG_TABLE}"))
}

/// 这个 `vdfs_write` 调用是不是写任务表资源。
pub(crate) fn is_target(args: &Value) -> bool {
    args.get("path")
        .and_then(Value::as_str)
        .map(|path| strip_vap_scheme(path).trim_matches('/') == format!("{OWNER}/{SEG_TABLE}"))
        .unwrap_or(false)
}

/// 从 `vdfs_write` 参数里的 `text` 解析任务表 JSON 对象。
pub(crate) fn payload_of_args(args: &Value) -> Option<Value> {
    if !is_target(args) {
        return None;
    }
    let text = args.get("text")?.as_str()?;
    serde_json::from_str::<Value>(text).ok()
}

/// 任务表载荷的唯一校验点：必须有 `todos` 数组，且每项有非空 `content`。
pub(crate) fn validate_payload(payload: &Value) -> Result<(), PluginError> {
    let todos = payload
        .get("todos")
        .and_then(Value::as_array)
        .ok_or_else(|| PluginError::ValidationError("缺少 'todos' 数组参数".to_string()))?;
    for (i, t) in todos.iter().enumerate() {
        let content = t
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if content.is_empty() {
            return Err(PluginError::ValidationError(format!(
                "第 {} 项任务缺少 content",
                i + 1
            )));
        }
    }
    Ok(())
}

fn schema_contract() -> Value {
    json!({
        "own": {
            "type": "object",
            "description": "任务表资源：通过 vdfs_write 写入的 JSON 对象",
            "properties": {
                "todos": {
                    "type": "array",
                    "description": "任务项数组；每项声明 content（必填）与可选 id/status/priority/depends_on",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string", "description": "任务唯一标识（省略则自动生成 task_N）" },
                            "content": { "type": "string", "description": "任务描述" },
                            "status": { "type": "string", "enum": ["pending", "in_progress", "completed"], "description": "状态" },
                            "priority": { "type": "string", "enum": ["high", "medium", "low"], "description": "优先级" },
                            "depends_on": { "type": "array", "items": { "type": "string" }, "description": "依赖的任务 id（默认 []）" }
                        },
                        "required": ["content"]
                    }
                },
                "merge": { "type": "boolean", "description": "保留兼容字段；事实源只按声明到的项折状态" },
                "summary": { "type": "string", "description": "可选摘要（不落事实）" }
            },
            "required": ["todos"]
        },
        "body": {
            "type": "string",
            "contentMediaType": "application/json",
            "description": "提交模板（示例任务不是已存清单）：{\"todos\":[{\"content\":\"...\",\"status\":\"pending\"}]}。vdfs_write 整篇覆盖提交给调度，不回显已存任务。"
        }
    })
}

fn table_node() -> VdfsNode {
    VdfsNode::file(SEG_TABLE, TABLE_LABEL, VdfsAccess::READ_WRITE)
        .with_description("任务清单声明；写后按 task.* 事实驱动调度与返工")
        // 单例资源：`vdfs_delete` 恒被拒绝（见本模块 `handle_actions`），
        // 关掉机制默认的删除入口，别摆一个注定失败的按钮。
        .undeletable()
        .with_schema_contract(schema_contract())
}

impl super::plugin::TaskPlugin {
    /// 动作分发：插件根列资源，`table` 读写 JSON 清单；任务表不可删除。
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
                        .with_description("任务能力：清单声明、依赖调度与返工"),
                    SEG_TABLE => table_node(),
                    other => {
                        return Err(VdfsError::not_found(format!("[task] 未知路径：{other}")).into())
                    }
                };
                let out = vdfs_read::Response::at(path, node)
                    .with_children(&req, || async {
                        Ok::<_, VdfsError>(vec![VdfsItem::new(table_node())])
                    })
                    .await?
                    .with_body(&req, || async {
                        if path != SEG_TABLE {
                            return Err(VdfsError::invalid("任务根没有正文；请读取 table"));
                        }
                        Ok(VdfsContent::text(
                            json!({
                                "todos": [
                                    { "content": "任务描述", "status": "pending", "priority": "medium" }
                                ]
                            })
                            .to_string(),
                        ))
                    })
                    .await?;
                respond(&out)
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                if path != SEG_TABLE {
                    return Err(VdfsError::not_found(format!(
                        "[task] 只有 {SEG_TABLE} 可写：{path}"
                    ))
                    .into());
                }
                let req: vdfs_write::Request = ctx.payload()?;
                let content = &req.content;
                if content.is_dir_write() {
                    return Err(
                        VdfsError::invalid("任务表 table 是文本资源，不接受目录写入").into(),
                    );
                }
                if content.binary {
                    return Err(
                        VdfsError::invalid("任务表 table 是文本资源，不接受二进制内容").into(),
                    );
                }
                let text = content.as_text().unwrap_or_default();
                let payload: Value = serde_json::from_str(text)
                    .map_err(|e| VdfsError::invalid(format!("任务表 JSON 解析失败：{e}")))?;
                validate_payload(&payload).map_err(|e| VdfsError::invalid(e.to_string()))?;
                vdfs_notify_change(&table_adr());
                respond(&vdfs_write::Response {
                    adr: None,
                    name: None,
                    created: false,
                })
            }
            Some(vdfs_delete::ACTION_KEY) => {
                Err(VdfsError::Forbidden("任务表不可删除；请写入新的清单声明".into()).into())
            }
            _ => Err(VdfsError::NotImplemented.into()),
        }
    }
}

#[cfg(test)]
#[path = "resource.test.rs"]
mod tests;
