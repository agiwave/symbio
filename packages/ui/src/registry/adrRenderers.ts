/**
 * VDFS 渲染器装配 —— 「渲染器标识 → 组件」的唯一装配点（UI 资产，非数据契约）
 *
 * 机制分层：
 * - `schemas/adr.ts`   数据契约（与后端 response.rs 及动作契约对齐，零组件知识）
 * - `registry/adrTypes.ts` 渲染器标识与 ext → 渲染器映射（纯 UI 映射，零组件导入）
 * - 本文件               把标识绑定到具体 Vue 组件（**唯一 import 组件的地方**）
 *
 * 这样 adrTypes 可被服务层/组合式安全引用而不牵连组件图；新增一种详情形态
 * 只需在此登记一行（未登记的渲染器由视图兜底，页面永不空白）。
 */

import { markRaw } from 'vue'
import AdrFormDetail from '@/components/adr/AdrFormDetail.vue'
import AdrTextDetail from '@/components/adr/AdrTextDetail.vue'
import AdrReadonlyDetail from '@/components/adr/AdrReadonlyDetail.vue'
import AdrAgentDetail from '@/components/adr/AdrAgentDetail.vue'
import AdrRoomDetail from '@/components/adr/AdrRoomDetail.vue'
import AdrMessageDetail from '@/components/adr/AdrMessageDetail.vue'
import AdrStreamDetail from '@/components/adr/AdrStreamDetail.vue'
import AdrReadingDetail from '@/components/adr/AdrReadingDetail.vue'
import Appearance from '@/components/settings/Appearance.vue'
import MarketPanel from '@/components/adr/MarketPanel.vue'
import { registerAdrRenderer } from './adrTypes'

// 机制级呈现形态（与场景无关）
registerAdrRenderer('form', markRaw(AdrFormDetail))
registerAdrRenderer('agent', markRaw(AdrAgentDetail))
// 群聊房间工作区：与 `agent` 同一形态（消息流 + 成员 + 输入面），差别只在成员那点细节
registerAdrRenderer('room', markRaw(AdrRoomDetail))
// 转写列表项的只读视图（正文 + 结构分工，见组件头注释）
registerAdrRenderer('message', markRaw(AdrMessageDetail))
registerAdrRenderer('stream', markRaw(AdrStreamDetail))
registerAdrRenderer('markdown', markRaw(AdrTextDetail))
registerAdrRenderer('json', markRaw(AdrTextDetail))
registerAdrRenderer('text', markRaw(AdrTextDetail))
// 只读读数面板（状态页）：正文即后端排好的 ReadingPanel 方言
registerAdrRenderer('reading', markRaw(AdrReadingDetail))
// 配置型插件 ui_prefs 的专属面板（节点以语义类型名 appearance 为 ext 声明）；
// 「关于」不是插件，已从插件列表移除（无独立渲染器）。
registerAdrRenderer('appearance', markRaw(Appearance))
// 插件市场：候选由后端现场计算，安装写回同一节点
registerAdrRenderer('market', markRaw(MarketPanel))
// 目录与未命中：机制级只读兜底（资源管理器永不空白的原因）
registerAdrRenderer('dir', markRaw(AdrReadonlyDetail))
registerAdrRenderer('fallback', markRaw(AdrReadonlyDetail))
