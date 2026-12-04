---
kind: design
id: crates/symbio-platform/README
title: Symbio 平台
status: active
created: 2026-12-03
impl: done
---

# Symbio 平台

`symbio-platform` 是插件编译图的最底层，**零工作区内依赖**。它不依赖具体插件、provider、
runtime 或装配根；一个 crate 内按四个语义分支组织。

## 四模块职责

| 模块 | 职责 | 不允许 |
|---|---|---|
| `kernel` | 封闭语法、基础原语契约、声明与环求解、VDFS 路径代数、存储平凡基线 | 业务 owner、能力名、插件 id、具体策略 |
| `contract` | 稳定 ABI、请求 / 响应、线格式与纯 codec | 运行时状态、IO、具体插件状态 |
| `sdk` | 配置 IO、事件总线、授权、收集、端口、投影与驱动机制 | 反向依赖控制面、插件或装配根 |
| `deploy` | 由 `PLUGIN.yml` 生成的插件身份与装配常量 | 手改生成物、反向定义内核语义 |

`contract` 可以包含零状态、零 IO 的纯函数，例如字符截断和事件总线信封解包；这不是第二套
运行时实现。`kernel` 只装内核机制会读取的语法或不可拆分的冻结原语，不按行数机械搬迁。

## 依赖方向

```text
sdk ──→ kernel
 │
 └──→ contract ──→ kernel

deploy：无领域依赖
```

平台内部只允许 `sdk → kernel/contract`、`contract → kernel`。四模块同住一个 crate，因此
方向由 `domain-vocab-audit` 的 V-003 守界，而不是由 cargo 依赖图免费保证。

## 公开面与消费方

- 扩展层插件只依赖 `symbio-plugin-api`，经显式白名单取用平台能力。
- 控制面按影响类可直接依赖平台，但不得依赖兄弟插件或装配 crate。
- 门面每一条出口都必须有真实扩展消费方；白名单只许收窄。
- 内核符号不在 SDK 根镜像导出；只有宏卫生或门面转发确需时例外。

## 地址语法

VDFS 方案前缀的识别、归一化与拼接只有 `kernel::vdfs::path` 一个 owner。方案名遵循 URI
大小写不敏感语义，归一化时统一小写；单字母 `<盘符>://` 按 Windows 盘符处理。SDK 只持有根声明和
父地址拼接，VDFS 插件只持有根字面量、虚拟 / 物理策略与 `..` 拒绝，不复制词法分析。

## 非目标

- 不为减少文件数拆散一动作一契约的 VDFS 模块。
- 不为“看起来薄”把共享冻结机制迁进唯一消费方。
- 不在没有真实第二消费方时预建端口或抽象层。
- 不因单 crate 的文本审计成本而提前拆包；先证明编译期隔离有实际收益。

## 验证

```sh
cargo test -p symbio-platform --lib
node scripts/audits/domain-vocab-audit.mjs
node scripts/audits/plugin-surface-audit.mjs
node scripts/audits/arch-shape-audit.mjs
```

模块边界与归属规范见 [DE-018-模块架构](../../docs/003-design/018-模块架构.md)，VDFS 地址规范见 [DE-009-VDFS规范](../../docs/003-design/009-VDFS规范.md)。
