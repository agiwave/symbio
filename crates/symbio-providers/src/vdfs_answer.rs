//! 访问层的统一回答 —— **读回包的收尾规范化**（直连路径与容器路径共用一份）。
//!
//! `vdfs.read` 的回包由属主交出裸面（`node` / `children` / `body`），跨资源统一的
//! 收尾口径由访问层做齐：节点自述兜底、条目地址回填、扩展名与标题兜底、隐藏过滤、
//! 检索入口阈值。此前两条入口各写一份——`symbio-plugin-vdfs` 的 `finish_read` 与
//! `symbio-plugin-composite` 的 `finish_envelope`——两份必然各漏一份（容器侧一度
//! 没有节点自述兜底）。本模块是它们**唯一**的实现。
//!
//! 为什么住 `symbio-providers`：两个消费方都是插件 crate，彼此不能依赖（E-009），
//! 而本层正是「被多个插件模块公用的实现」的落点（见 `lib.rs` 的准入判据）。

use symbio_plugin_api::vdfs_read;
use symbio_plugin_api::{VdfsAccess, VdfsItem, VdfsNode, VAP_SCHEME};
// 门面按 HS-003 撤掉了 `vdfs_derive_ext`（插件侧唯一消费方随收尾逻辑搬到这里，
// 扩展层已零引用）；本层是机制层，直接取内核纯函数。
use symbio_platform::kernel::vdfs::vdfs_derive_ext;

/// 列表检索入口的机制阈值：条目数达到它才认为「这份清单值得检索」。
///
/// 为什么需要它（而不是「有内容就给搜索框」）：一屏能摆下的卡片就十来张，少于这个
/// 量时用户一眼看完，搜索框不但帮不上忙，还会被读成「可以搜库」——而它实际只筛
/// 当前这页已加载的条目。阈值住在服务端（而不是各前端），因此网页端 / 桌面端 /
/// CLI 看到的是同一个答案；实现方若不同意，用自己的声明覆盖（[`VdfsNode::search`]）。
pub const LIST_SEARCH_MIN_ITEMS: usize = 8;

/// 根地址没有名字：`name` 是父内路径段，根没有父。
fn is_root_addr(addr: &str) -> bool {
    addr.is_empty() || addr == VAP_SCHEME
}

/// 地址末段作为节点名；根没有名字（空串）。
fn name_from_addr(addr: &str) -> String {
    if is_root_addr(addr) {
        String::new()
    } else {
        addr.rsplit('/').next().unwrap_or(addr).to_string()
    }
}

/// 目录自身节点的兜底（实现方未应答自述时）：两个根都印成 `.`——根名是方案前缀，
/// 末段切出来是空串，不能拿它当名字。
fn dir_self(addr: &str) -> VdfsNode {
    let name = if is_root_addr(addr) {
        ".".to_string()
    } else {
        name_from_addr(addr)
    };
    VdfsNode::dir(name.clone(), name, VdfsAccess::dir(true, true))
}

/// 条目在**本次读取**里的地址。
///
/// 实现方没填就按 `<父地址>/<name>` 推导——[`VdfsNode::name`] 就是父节点内的
/// 路径段，所以这条推导总是成立；实现方填了（地址不在本目录下，如设置页条目
/// 指向插件自己的配置文档）就用它填的。children 回填与 search 条目共用这一条
/// 规则——各写一份必然各漏一份。
pub fn vdfs_item_addr(base: &str, item: &VdfsItem) -> String {
    if item.path.is_empty() {
        symbio_plugin_api::join_addr(base, &item.node.name)
    } else {
        item.path.clone()
    }
}

/// 兜底回填：条目地址按 [`vdfs_item_addr`] 补，节点上的 `ext` / `title` 按 `name` 补。
fn fill_paths(base: &str, items: &mut [VdfsItem]) {
    for it in items.iter_mut() {
        it.path = vdfs_item_addr(base, it);
        if it.node.ext.is_none() {
            it.node.ext = vdfs_derive_ext(&it.node.name);
        }
        if it.node.title.is_empty() {
            it.node.title = it.node.name.clone();
        }
    }
}

/// 读回包的统一收尾：节点自述兜底、地址回填、隐藏过滤、检索入口。
///
/// `addr` 是**展示口径**的请求地址（容器侧传根地址 / 子挂载完整地址；直连侧传规范化
/// 后的请求地址）；`with_hidden` 为真时不过滤 `hidden` 子项（发现读法）。
///
/// 幂等：直连路径先经容器收尾一次、回到访问层再收尾一次，两次结果一致。
pub fn finish_read_response(addr: &str, r: &mut vdfs_read::Response, with_hidden: bool) {
    // 自述兜底分两种，别混成一种：
    //
    // - 实现方**根本没答自述**（空节点：无 kind、无访问位）——按目录形态补一个。
    //   这不是「猜」：能列出子项的东西就是一个目录。
    // - 实现方答了自述，只是**名字留空**——它不知道自己被挂在哪（挂载名由使用方
    //   决定）。只按地址末段回填 `name`，**不换节点**：标题、访问位、定义都是
    //   属主的话，换掉就等于拿机制的口径盖掉实现方的回答。根没有名字，仍是空串。
    if r.node.name.is_empty() {
        if r.node.kind.is_empty() && r.node.access == VdfsAccess::NONE {
            r.node = dir_self(addr);
        } else {
            r.node.name = name_from_addr(addr);
        }
    }
    r.path = addr.to_string();
    if r.node.title.is_empty() {
        r.node.title = r.node.name.clone();
    }
    if r.node.ext.is_none() {
        r.node.ext = vdfs_derive_ext(&r.node.name);
    }
    if let Some(ch) = r.children.as_mut() {
        if !with_hidden {
            ch.items.retain(|it| !it.node.hidden);
        }
        fill_paths(addr, &mut ch.items);
        r.node.search = Some(
            r.node
                .search
                .unwrap_or(ch.items.len() >= LIST_SEARCH_MIN_ITEMS),
        );
    }
}

#[cfg(test)]
#[path = "vdfs_answer.test.rs"]
mod tests;
