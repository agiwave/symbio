/**
 * VDFS 渲染器装配 —— 「渲染器标识 → 组件」的唯一装配点（UI 资产，非数据契约）
 *
 * 机制分层：
 * - `schemas/vdfs.ts`   数据契约（与后端 protocol.rs 对齐，零组件知识）
 * - `registry/vdfsTypes.ts` 渲染器标识与 ext → 渲染器映射（纯 UI 映射，零组件导入）
 * - 本文件               把标识绑定到具体 Vue 组件（**唯一 import 组件的地方**）
 *
 * 这样 vdfsTypes 可被服务层/组合式安全引用而不牵连组件图；新增一种详情形态
 * 只需在此登记一行（未登记的渲染器由视图兜底，页面永不空白）。
 */

import { markRaw } from 'vue'
import VdfsFormDetail from '@/components/vdfs/VdfsFormDetail.vue'
import VdfsTextDetail from '@/components/vdfs/VdfsTextDetail.vue'
import VdfsReadonlyDetail from '@/components/vdfs/VdfsReadonlyDetail.vue'
import VdfsSessionDetail from '@/components/vdfs/VdfsSessionDetail.vue'
import VdfsRoomDetail from '@/components/vdfs/VdfsRoomDetail.vue'
import VdfsAgentDetail from '@/components/vdfs/VdfsAgentDetail.vue'
import VdfsMessageDetail from '@/components/vdfs/VdfsMessageDetail.vue'
import VdfsStreamDetail from '@/components/vdfs/VdfsStreamDetail.vue'
import Appearance from '@/components/settings/Appearance.vue'
import MarketPanel from '@/components/vdfs/MarketPanel.vue'
import { registerVdfsRenderer } from './vdfsTypes'

// 机制级呈现形态（与场景无关）
registerVdfsRenderer('form', markRaw(VdfsFormDetail))
registerVdfsRenderer('session', markRaw(VdfsSessionDetail))
// 群聊房间工作区：与 `session` 同一形态（消息流 + 成员 + 输入面），差别只在成员那点细节
registerVdfsRenderer('room', markRaw(VdfsRoomDetail))
// 智能体对话工作区：与 `room` 同一形态（节点流 + 输入面），配置退到右上角动作里
registerVdfsRenderer('agent', markRaw(VdfsAgentDetail))
// 转写列表项的只读视图（正文 + 结构分工，见组件头注释）
registerVdfsRenderer('message', markRaw(VdfsMessageDetail))
registerVdfsRenderer('stream', markRaw(VdfsStreamDetail))
registerVdfsRenderer('markdown', markRaw(VdfsTextDetail))
registerVdfsRenderer('json', markRaw(VdfsTextDetail))
registerVdfsRenderer('text', markRaw(VdfsTextDetail))
// 配置型插件 ui_prefs 的专属面板（节点以语义类型名 appearance 为 ext 声明）；
// 「关于」不是插件，已从插件列表移除（无独立渲染器）。
registerVdfsRenderer('appearance', markRaw(Appearance))
// 插件市场：候选由后端现场计算，安装写回同一节点
registerVdfsRenderer('market', markRaw(MarketPanel))
// 目录与未命中：机制级只读兜底（资源管理器永不空白的原因）
registerVdfsRenderer('dir', markRaw(VdfsReadonlyDetail))
registerVdfsRenderer('fallback', markRaw(VdfsReadonlyDetail))
