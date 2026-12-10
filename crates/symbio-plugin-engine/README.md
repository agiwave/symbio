---
kind: design
id: crates/symbio-plugin-engine/README
title: Engine 插件
status: active
created: 2026-12-10
impl: done
---

# Engine 插件

## 职责

本地推理引擎的**定义与进程托管**。它不决定「用哪个模型」，也不提供面向用户的
启动 / 停止按钮：

- 引擎定义落在 `<根>/engine/<id>/engine.json`（一条记录 = 一个引擎）。
- 定义只含引擎自身参数：类型、可执行文件、监听地址、附加参数、启用开关。
- 模型文件与对外模型名由 `model` 在「加载模型」时随请求传入；同一定义可以
  先后服务多个模型文件。
- 进程生命周期由 `model` 的加载 / 卸载动作驱动（`engine.start` /
  `engine.stop`），用户在 `model` 管理里只看到「加载 / 卸载模型」。

模型文件归 [`model`](../symbio-plugin-model/README.md "crates/symbio-plugin-model/README")
插件管理；两者之间没有编译依赖。

## 资源与动作

- VDFS 挂载点：`engine`，叶子资源，`engine.json` 为条目主文件。
- `kind` ∈ `llama_cpp` | `custom`。`llama_cpp` 只翻译 `-m` / `--host` / `--port`，
  其余参数走 `extra_args` 原样追加；`custom` 不补任何监听参数。
- 详情页只有定义字段、只读状态徽标与「刷新状态」；启停不在这里暴露。
- 删除定义前先停止本插件托管的进程；运行期状态（子进程句柄、当前模型）只在
  进程内，不落盘。

## 跨插件协议

跨插件面只回答**模型加载生命周期**：是否已加载、处于哪个阶段、端点是什么。
引擎是否托管进程、子进程句柄、端口探测细节都属于本插件的内部运行态，不出插件。

- `engine.start`（动作）接收 `{ model_path, model_name? }`，由 `model` 调用；
  `engine.stop` 无载荷。回执的 `data` 是 `LoadStatus`。
- `engine.load_status`（动作）无载荷，直接返回 `LoadStatus`：

```json
{ "phase": "ready", "loaded": true, "endpoint": "http://127.0.0.1:8090/v1", "model_path": "…/model.gguf", "model": "qwen-local", "message": "引擎进程运行中" }
```

`phase` ∈ `idle` | `loading` | `ready` | `failed`；`loading` 表示进程已拉起但仍在加载
权重 / 等待端口，此期间端点可能无法连接。请求与回执类型住平台契约层
（`symbio_plugin_api::engine_control`），调用方与实现共用同一份形状。

## 边界

- 不下载引擎二进制、不校验模型文件、不解析推理输出。
- 不在启动时自动拉起所有 `enabled` 引擎：加载是显式动作。
- 外部已启动的引擎只探测端口，不越权杀进程。
