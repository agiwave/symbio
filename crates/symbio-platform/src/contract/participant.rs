//! 群聊参与方：来源插件在 `<来源>/participants` 只读集合里给出的节点形状。
//!
//! 从前这是一条跨插件动作（`participants.list`），由 chat 对每个来源插件发起。
//! 参与方的数据本来就是来源插件的一份**只读投影**——一个节点集合——所以它改由
//! VDFS 读面表达：chat 读 `<来源>/participants` 的子项，按本模块的字段映射还原。
//!
//! 这样做的边界与「一动作一模块」同一条：跨插件只走地址 + 标准动作，不再为
//! 「列一份只读投影」另造动词。字段映射（节点属性键）必须只有一处 owner，
//! 否则生产方与消费方会各自解释同一份形状。

use crate::kernel::vdfs::{VdfsAccess, VdfsItem, VdfsNode};
use serde::{Deserialize, Serialize};

/// 来源插件根下承载参与方候选的只读子集合名（跨插件词汇）。
///
/// 地址形如 `vap://agent/participants`；chat 对它发标准 `vdfs.read`（子项面）。
/// 没有这个子集合的来源插件 = 没有可邀请候选，不需要另报「未实现」。
pub const SEG: &str = "participants";

/// 节点属性：主体地址（"谁"由它给，不靠节点名猜）。
pub const KEY_PRINCIPAL_ADR: &str = "principal_adr";
/// 节点属性：来源插件名。
pub const KEY_SOURCE_PLUGIN: &str = "source_plugin";
/// 节点属性：详情页地址（主体资源的展示地址）。
pub const KEY_DETAIL_REF: &str = "detail_ref";
/// 节点属性：头像地址（没设置头像时不出现）。
pub const KEY_AVATAR_REF: &str = "avatar_ref";
/// 节点属性：未点名时是否自动加入房间。
pub const KEY_AUTO_JOIN: &str = "auto_join";
/// 节点属性：是否为房间的必留成员。
pub const KEY_REQUIRED: &str = "required";
/// 节点属性：是否允许移出（`required` 为真时恒不可移出）。
pub const KEY_REMOVABLE: &str = "removable";

/// 参与方的成员策略。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Membership {
    #[serde(default)]
    pub auto_join: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub removable: bool,
}

/// 一名可加入群聊的参与方。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Participant {
    /// 集合内的路径段（来源插件自己的键，不含 `/`）。
    pub name: String,
    /// 完整主体地址。
    pub principal_adr: String,
    /// 给人看的名称。
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_ref: Option<String>,
    /// 详情页地址（主体资源本身）。
    #[serde(default)]
    pub detail_ref: String,
    #[serde(default)]
    pub source_plugin: String,
    #[serde(default)]
    pub membership: Membership,
}

impl Participant {
    /// 投影成集合子项节点：标题 / 简介走节点字段，其余事实走属性。
    pub fn node(&self) -> VdfsNode {
        let mut node = VdfsNode::file(&self.name, &self.title, VdfsAccess::READ);
        node.description = Some(self.description.clone()).filter(|value| !value.trim().is_empty());
        let attrs = &mut node.attributes;
        attrs.insert(
            KEY_PRINCIPAL_ADR.to_string(),
            serde_json::Value::String(self.principal_adr.clone()),
        );
        attrs.insert(
            KEY_SOURCE_PLUGIN.to_string(),
            serde_json::Value::String(self.source_plugin.clone()),
        );
        if !self.detail_ref.is_empty() {
            attrs.insert(
                KEY_DETAIL_REF.to_string(),
                serde_json::Value::String(self.detail_ref.clone()),
            );
        }
        if let Some(avatar) = &self.avatar_ref {
            attrs.insert(
                KEY_AVATAR_REF.to_string(),
                serde_json::Value::String(avatar.clone()),
            );
        }
        attrs.insert(
            KEY_AUTO_JOIN.to_string(),
            serde_json::Value::Bool(self.membership.auto_join),
        );
        attrs.insert(
            KEY_REQUIRED.to_string(),
            serde_json::Value::Bool(self.membership.required),
        );
        attrs.insert(
            KEY_REMOVABLE.to_string(),
            serde_json::Value::Bool(self.membership.removable),
        );
        node
    }

    /// 从集合子项还原。缺主体地址即 `None`——定位不到「谁」的条目不是参与方。
    pub fn from_item(item: &VdfsItem) -> Option<Self> {
        let attrs = &item.node.attributes;
        let text = |key: &str| attrs.get(key).and_then(|value| value.as_str());
        let flag = |key: &str| {
            attrs
                .get(key)
                .and_then(|value| value.as_bool())
                .unwrap_or(false)
        };
        let principal_adr = text(KEY_PRINCIPAL_ADR)?.trim().to_string();
        if principal_adr.is_empty() {
            return None;
        }
        let detail_ref = text(KEY_DETAIL_REF)
            .map(str::to_string)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| item.path.clone());
        Some(Self {
            name: item.node.name.clone(),
            principal_adr,
            title: item.node.title.clone(),
            description: item.node.description.clone().unwrap_or_default(),
            avatar_ref: text(KEY_AVATAR_REF).map(str::to_string),
            detail_ref,
            source_plugin: text(KEY_SOURCE_PLUGIN).unwrap_or_default().to_string(),
            membership: Membership {
                auto_join: flag(KEY_AUTO_JOIN),
                required: flag(KEY_REQUIRED),
                removable: flag(KEY_REMOVABLE),
            },
        })
    }
}
