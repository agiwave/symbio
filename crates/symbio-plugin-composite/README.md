---
kind: design
id: crates/symbio-plugin-composite/README
title: Composite 插件
status: active
created: 2026-09-09
impl: done
---

# Composite 插件

通用容器：按**插件目录**实例化子插件，是"分形插件架构"的关键。它不内置任何插件
清单，也可以嵌套另一个容器。

## 机制

- **目录驱动**：扫描**自己的目录**（父插件经 ctx 键 `PLUGIN_DIR` 告知它的目录；
 其下一层目录即一个插件），每个子目录经 `ObjectCreatorRegistry`（`creator_create_object`）
 实例化并挂载。
 加载判据 = 目录下的 `PLUGIN.yml` 可解析且 `plugin_provider` 指向已注册的工厂。
 「必需插件」清单由**构造者**经 ctx 键 `REQUIRED_PLUGINS` 传入，容器只负责把缺失的目录 /
 配置文件补出来。
- **配置归插件**：构造子插件时把**它的目录**经 ctx 键 `PLUGIN_DIR` 告知它，插件据此
 自己读写 `PLUGIN.yml`；容器不碰任何子插件的配置（见 `docs/003-design/009-资源树规范.md` §7）。
- **路由转发**：`route` 内按路径参数剥离当前层级前缀，转发给对应子插件；本地指令（如查询自身拓扑）就地处理。
- **traverse 聚合**：`traverse` 深度优先聚合全子树的能力贡献（工具 / 人格 / VDFS 资源注册项），交给宿主经端口消费。
- **VDFS 组合视图的唯一持有者**（两条链路共用同一动作协议）：
 - **系统 / 前端链路**：`vdfs.*` 动作落进容器的 `route`；`children_of` 对每个子插件发
 `vdfs.read` **探测**（非广播、不驱动 `traverse`）合成子节点清单，目录名 = 实例表挂载名。
 - **LLM 链路**：在 `traverse(TRAVERSE_AVAILABLE_TOOLS)` 中只登记挂载根行
 （`CapabilityRow::mount_root`，带根位的单槽行），`vdfs_*` 工具从根行取容器句柄；
 不再为每个子插件派生挂载行。它没有任何「根级别」概念（见
 `docs/003-design/009-资源树规范.md` §2 / §8）。
- **分发与守卫**：`route` 对**所有带动作的调用**做同一件事——剥掉 `path` 首段定位子插件、
 把剩余地址与请求**整体**递下去（动作标识随 ctx 传递，与具体资源无关）。自身目录只应答
 根语义（`vdfs.read` / `vdfs.write` / 注册表动作），其余一概拒绝；子目录根不可读 / 删，
 而**写子目录根**（含 `attrs.kind = "dir"` 的建目录）是「新建」的机制形态、一律转发给子插件判定；删除子目录根 =
 卸载该插件（走注册表，必需插件由注册表拒绝）。合成子目录节点时把 `PluginMeta::hidden`
 回填进 `VdfsNode::hidden` 并据此过滤清单；子插件回答的**入口信封**（`vdfs_read::Response`）
 经共享收尾 `symbio_providers::finish_read_response` 做齐（节点自述兜底、地址回填、隐藏过滤、
  检索阈值），与直连路径共用同一份实现。
- **对称性**：容器与叶子插件实现同一 `Plugin` Trait，接口完全一致。

## 关联

- 架构哲学：`docs/003-design/002-架构总览.md`
- 注册机制：`crates/symbio-platform/src/sdk/creator/`（`submit_object_creator!`）
