//! 术语表资源面（`<根>/glossary/define`）：定义术语经通用 `vdfs_write` 落格。
//!
//! 写地址只有这一处；节点自描述给出字段契约，读正文是可直接改写的 JSON 模板。
//! 落格仍由 [`super::behavior::GlossaryRecord`] 交草稿，本模块只做入参校验与回执。

use super::decl::{MAX_DEFINITION_CHARS, MAX_TERM_CHARS, OWNER};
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

const SEG_DEFINE: &str = "define";
const LABEL: &str = "术语表";
const DEFINE_LABEL: &str = "定义术语";

/// 完整资源地址（变更通知按它匹配前缀）。
pub(crate) fn define_adr() -> String {
    let root = symbio_plugin_api::declared_addr_root().unwrap_or(symbio_plugin_api::VAP_SCHEME);
    join_addr(root, &format!("{OWNER}/{SEG_DEFINE}"))
}

/// 入参唯一校验点：两个字段都必须是非空字符串，且长度在声明上界内。
pub(crate) fn extract_pair(args: &Value) -> Result<(&str, &str), PluginError> {
    Ok((
        extract_field(args, "term", MAX_TERM_CHARS)?,
        extract_field(args, "definition", MAX_DEFINITION_CHARS)?,
    ))
}

fn extract_field<'a>(
    args: &'a Value,
    field: &str,
    max_chars: usize,
) -> Result<&'a str, PluginError> {
    let raw = args
        .get(field)
        .and_then(|v| v.as_str())
        .ok_or_else(|| PluginError::ValidationError(format!("{field} 必须是字符串")))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PluginError::ValidationError(format!("{field} 不能为空")));
    }
    if trimmed.chars().count() > max_chars {
        return Err(PluginError::ValidationError(format!(
            "{field} 不能超过 {max_chars} 个字符"
        )));
    }
    Ok(trimmed)
}

/// 这个 `vdfs_write` 调用是不是写术语表资源。
pub(crate) fn is_target(args: &Value) -> bool {
    args.get("path")
        .and_then(Value::as_str)
        .map(|path| strip_vap_scheme(path).trim_matches('/') == format!("{OWNER}/{SEG_DEFINE}"))
        .unwrap_or(false)
}

/// 从 `vdfs_write` 参数里的 `text` 解析定义载荷。
pub(crate) fn payload_of_args(args: &Value) -> Option<Value> {
    if !is_target(args) {
        return None;
    }
    let text = args.get("text")?.as_str()?;
    serde_json::from_str::<Value>(text).ok()
}

/// 当前术语定义载荷（从 `text` 的 JSON 解析并校验）。
pub(crate) fn parse_definition(text: &str) -> Result<(String, String), PluginError> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| PluginError::ValidationError(format!("定义 JSON 解析失败：{e}")))?;
    let (term, definition) = extract_pair(&value)?;
    Ok((term.to_string(), definition.to_string()))
}

fn schema_contract() -> Value {
    json!({
        "own": {
            "type": "object",
            "description": "术语定义资源：通过 vdfs_write 写入的 JSON 对象",
            "properties": {
                "term": {
                    "type": "string",
                    "description": format!("术语名（非空，≤{MAX_TERM_CHARS} 字符）")
                },
                "definition": {
                    "type": "string",
                    "description": format!("术语的准确释义（非空，≤{MAX_DEFINITION_CHARS} 字符）")
                }
            },
            "required": ["term", "definition"]
        },
        "body": {
            "type": "string",
            "contentMediaType": "application/json",
            "description": "提交模板（示例值不是已存术语）：{\"term\":\"...\",\"definition\":\"...\"}。vdfs_write 有副作用、不回显已存词；同释义重复写入被拒。"
        }
    })
}

fn define_node() -> VdfsNode {
    VdfsNode::file(SEG_DEFINE, DEFINE_LABEL, VdfsAccess::READ_WRITE)
        .with_description("定义一个项目术语；写入后进入智能体的术语表上下文")
        // 单例资源：不可删除（术语可覆盖，见本模块 `handle_actions`）。
        .undeletable()
        .with_schema_contract(schema_contract())
}

impl super::plugin::GlossaryPlugin {
    /// 动作分发：插件根列资源，`define` 读写 JSON 定义；删除不需要（术语可覆盖）。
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
                        .with_description("项目术语表：定义项目术语并供后续上下文引用"),
                    SEG_DEFINE => define_node(),
                    other => {
                        return Err(
                            VdfsError::not_found(format!("[glossary] 未知路径：{other}")).into(),
                        )
                    }
                };
                let out = vdfs_read::Response::at(path, node)
                    .with_children(&req, || async {
                        Ok::<_, VdfsError>(vec![VdfsItem::new(define_node())])
                    })
                    .await?
                    .with_body(&req, || async {
                        if path != SEG_DEFINE {
                            return Err(VdfsError::invalid("术语表根没有正文；请读取 define"));
                        }
                        Ok(VdfsContent::text(
                            json!({
                                "term": "术语名（示例：债）",
                                "definition": "术语的准确释义（示例：尚未闭合的一笔义务）"
                            })
                            .to_string(),
                        ))
                    })
                    .await?;
                respond(&out)
            }
            Some(vdfs_write::Request::ACTION_KEY) => {
                if path != SEG_DEFINE {
                    return Err(VdfsError::not_found(format!(
                        "[glossary] 只有 {SEG_DEFINE} 可写：{path}"
                    ))
                    .into());
                }
                let req: vdfs_write::Request = ctx.payload()?;
                let content = &req.content;
                if content.is_dir_write() {
                    return Err(
                        VdfsError::invalid("术语表 define 是文本资源，不接受目录写入").into(),
                    );
                }
                if content.binary {
                    return Err(
                        VdfsError::invalid("术语表 define 是文本资源，不接受二进制内容").into(),
                    );
                }
                parse_definition(content.as_text().unwrap_or_default())
                    .map_err(|e| VdfsError::invalid(e.to_string()))?;
                vdfs_notify_change(&define_adr());
                respond(&vdfs_write::Response {
                    adr: None,
                    name: None,
                    created: false,
                })
            }
            // 术语定义**不可删除**（与 task / heartbeat 同一口径）：术语可覆盖，
            // 没有「删掉定义」这件事；节点已 `undeletable`，这里再守住写口。
            Some(vdfs_delete::ACTION_KEY) => Err(VdfsError::Forbidden(
                "术语定义不可删除；同一术语用新释义重新写入即可覆盖".into(),
            )
            .into()),
            Some("vdfs.mkdir") => Err(VdfsError::NotImplemented.into()),
            _ => Err(VdfsError::invalid(format!(
                "[glossary] 不支持的动作：{:?}",
                ctx.payload_key()
            ))
            .into()),
        }
    }
}

#[cfg(test)]
#[path = "resource.test.rs"]
mod tests;
