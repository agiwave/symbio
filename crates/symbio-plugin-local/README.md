---
kind: design
id: crates/symbio-plugin-local/README
title: Local 插件
status: active
created: 2026-09-09
lists: [local-tools=owner]
impl: done
---

# Local 插件

本地工具集：提供宿主机文件系统与命令执行能力，经 `traverse` 向智能体贡献工具。

## 工具

清单的 owner 是本篇的列表标记区（`lists: [local-tools=owner]`）；`docs/004-ref/003-ROUTES.md`
§Local 插件是它的 `view`（只指路，不抄表）。共 2 个原生工具：

<!-- list:local-tools owner -->

| 工具 | 说明 |
|------|------|
| `local/cmd`（Windows）/ `local/sh`（macOS / Linux） | 执行 Shell 命令（受工作目录约束）；工具名按操作系统取 |
| `local/content_search` | 文件内容正则搜索（ripgrep） |

> **文件编辑类能力由 VDFS 端口提供**：`read` / `edit` / `write` / `delete` / `list` / `search` 统一走
> `vdfs_*` 工具；物理文件层不在本插件，本插件只挂一份配置文档（`<根>/local/PLUGIN.yml`）。

## 机制

- **工具贡献**：启动/遍历时经 `traverse` 把上述工具注册为 Capability，由宿主收集后进入模型工具定义。
- **文件能力**：经 VDFS 端口访问，本插件不描述文件层的实现方或分发路径。
- **工作目录**：从 `ctx` 提取 `WORKDIR`，相对路径以此为基准；拒绝越界访问。
- **进程回收**：Windows 下子进程先挂起、加入 Job Object 再恢复；Unix 下子进程以独立进程组启动，超时或取消按进程组回收。执行等待以直接子进程退出为准，输出泵收尾另有界，避免孙进程持有管道时永久阻塞。
- **执行期约束**：子进程只继承最小环境变量，关闭核心转储；路径守卫生效时，Linux 内核支持 Landlock 则只允许写工作区、`allowed_roots` 与系统临时目录，macOS 用系统 Seatbelt 放开同范围写入；显式关闭路径守卫、或所选沙箱声明全放开时不施加文件系统限制，本地命令策略也同样放开。约束被所有子进程继承，但不是容器级隔离；内核能力不足时回退到策略与审批。
- **结果回传**：工具结果作为 Tool 消息交回；超大结果由注入的结果守卫按上限处理（8192 tok / 1MB）。

## 边界

工具收集与结果守卫都由宿主经端口提供；本插件不描述、不假设其它能力的实现。
