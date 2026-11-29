<!--
  Session — 会话详情（VDFS 下由 `ext = session` 选中，VdfsSessionDetail 薄适配）

  会话在后端就是一个 `VdfsProvider` 提供的节点：清单来自 `<根>/session` 的
  `vdfs/list`（节点自带 message_count / metadata / meta_tags），正文是会话叶子的
  内容（`<根>/session/<id>` 的 `vdfs/read`）。本组件只承载会话的"详情差异化"：

  - node 有 id（选中态）：聊天工作区 = ChatMainPanel（工作目录的层级浏览不在
    详情页——经动作「进入下一级」进入会话同名目录
    `<id>/workdir[/<rel>]`，与子会话并列，见 docs/003-design/009-VDFS规范.md）；
  - node 无 id（机制「新建」态 = **草稿节点**，见 `useVdfs.startNew`）：新建会话
    引导——输入区与现有会话完全一致（`ChatComposer` 草稿态：目录/模型/模式/
    风险等级/心跳均可选，由会话选项栏（后端随节点下发定义）渲染，暂存于机制内部的 metadata 缓冲，
    发送首条消息时经 `createSessionWithFirstMessage` **一次 `vdfs/write`** 创建并
    落库——id 由后端生成）。

  选中同步：机制选中（:key 重挂载）是唯一真相，watch node.path（**地址**，
  含「住在哪个空间」）→ store.selectSession。

  动作**只有一个来源**：节点自述 `schema.actions`（后端声明；可写节点通常由
  访问层注入「删除」，而会话的定义自己声明——它两处投递、须逐字节一致）。本组件
  不解释动作语义，统一上抛 `action(id, payload)`；执行后的后续动作（刷新列表 /
  选中新会话 / 打开地址）由后端 `data.effects` 决定。
  创建会话是渲染器自己完成的事，经 `effect` 事件交回同一执行入口。

  详情页只有专属渲染器 / 机制化两种形态，动作一律在详情页内部渲染，页面不得
  另加外框。
-->
<template>
  <div v-if="hasId" class="session-editor">
    <ChatMainPanel
      class="col-chat"
      :actions="actions"
      :action-disabled="actionDisabled"
      :busy-action-id="busyActionId"
      :read-only="isReadOnlyNode"
      @action="onAction"
      @effect="(effect: unknown) => emit('effect', effect)"
    />
  </div>

  <div v-else class="session-create">
    <div class="create-card">
      <h3 class="create-title">开始新对话</h3>
      <p class="create-desc">
        写下第一句话，发送后自动创建会话。工作目录、模型、运行模式与风险等级都可以先调整。
      </p>
      <ChatComposer
        ref="draftComposerRef"
        v-model="draftText"
        v-model:attached-images="draftImages"
        :is-loading="creating"
        :definition="draftDefinition"
        autofocus
        class="create-chat-input"
        @submit="onSendFirst"
      />
    </div>
  </div>
</template>
<script setup lang="ts">
import { computed, ref, watch, onBeforeUnmount } from 'vue'
import {
  isVdfsDraft,
  vdfsAccessOf,
  vdfsBase,
  vdfsJoin,
  type DetailAction,
  type DetailDefinition,
  type VdfsItem,
} from '@/schemas/vdfs'
import type { ImageAttachment } from '@/types'
import { useSessionsStore } from '@/stores/sessions'
import { sessionSpaceOf } from '@/services/vdfsScheme'
import { useToast } from '@/composables/useToast'
import { logger } from '@/utils/logger'
import ChatMainPanel from '@/components/session/ChatMainPanel.vue'
import ChatComposer from '@/components/chat/ChatComposer.vue'

const props = defineProps<{
  /** 会话条目（`<根>/session/<id>`）；无地址 = 新建草稿态 */
  node: VdfsItem | null
  /** 会话动作（由 VdfsSessionDetail 从节点定义投影而来，本组件不解释） */
  actions?: DetailAction[]
  /** 与 `actions` 等长且按索引对齐的禁用标记（`disabled_when` 的投影结果） */
  actionDisabled?: boolean[]
  /** 动作执行中（驱动 `busy_label`；同时最多一个） */
  testing?: boolean
  /** 正在执行的动作 id（只让该按钮显示进行中文案） */
  busyActionId?: string | null
  saving?: boolean
}>()

const emit = defineEmits<{
  /**
   * 动作上抛（`id` + 声明载荷，与 `DetailForm` 同一契约）。
   * 本组件不解释动作语义——后端声明、后端执行，执行后的后续动作由结果里的
   * `effects` 决定。
   */
  (e: 'action', id: string, payload?: unknown): void
  /** 渲染器自己完成的事（创建会话）→ 交给页面执行的后续动作 */
  (e: 'effect', effect: unknown): void
}>()

const store = useSessionsStore()
const { showToast } = useToast()
const creating = ref(false)

/**
 * 是否已落盘的会话。
 *
 * **判据与页面同源**（`schemas/vdfs.isVdfsDraft`：没有路径 = 还没落盘）：新建态
 * 由机制以「草稿节点」进入（无 path / 无 name），因此「点新建」与「选中一项」
 * 走的是同一个渲染器、同一张详情页——差别只是这一页有没有东西可看。
 * 不再需要第二种页面形态，也不再各写一份「有没有名字」的判据。
 */
const hasId = computed(() => !isVdfsDraft(props.node))

/**
 * 会话是否**只读**——由节点访问位回答（`access` 不含 `w`），不看任何业务字段。
 *
 * 后端把「还能不能继续对话」表达为访问位：活跃会话 `rw`、归档备份与子会话 `r`
 * （见 `session_node` / `session_node_readonly`）。前端因此不需要认识 `packed`
 * 这类场景标记——「只读 ⇒ 不给输入面」是机制规则，对任何资源都成立。
 */
const isReadOnlyNode = computed(() => !vdfsAccessOf(props.node).write)

/**
 * 草稿态的选项定义 = 新建类型自带的 `schema`。
 *
 * 它是「点新建与选中一项进入同一详情页」这条约定在新形态下的落点：草稿节点由
 * `useVdfs.draftNodeOf` 按 `new_type.schema` 构造，与会话节点上的 `schema`
 * **逐字节相同**（同一个构造函数产出），因此草稿选项栏与真实会话选项栏渲染的是
 * 同一份定义，只差「值还没有」。
 */
const draftDefinition = computed<DetailDefinition | null>(
  () => (props.node?.schema as DetailDefinition | undefined) ?? null
)

/**
 * 新建态（懒创建）草稿：输入文本 + 选项行的 metadata 缓冲。
 * 发送首条消息时经 createSessionWithFirstMessage(metadataPatch, 首条消息)
 * 原子地「建会话 + 排队首条消息」（队列项的 id 必然等于新建出来的 id）。
 */
const draftComposerRef = ref<{
  getDraftMetadata: () => Record<string, unknown>
  transferImages: (images: ImageAttachment[]) => void
  restoreImages: (images: ImageAttachment[]) => boolean
} | null>(null)
const draftText = ref('')
const draftImages = ref<ImageAttachment[]>([])
/** 懒创建期间由草稿发送方持有的 URL；成功转交邮箱，失败 / 取消则由发送方释放。 */
const claimedImageUrls = new Set<string>()
let disposed = false

function returnClaimedImages(images: ImageAttachment[]): void {
  const urls = images
    .map((image) => image.thumbnailUrl)
    .filter((url): url is string => !!url && claimedImageUrls.delete(url))
  if (!disposed && draftComposerRef.value?.restoreImages(images)) return
  for (const url of urls) URL.revokeObjectURL(url)
}

onBeforeUnmount(() => {
  disposed = true
  // 未开始的草稿附件由 ChatInputArea 释放；进行中的创建必须等结果后再决定
  // 转交邮箱还是回收，不能在卸载时提前 revoke。
})

/**
 * 动作分发：本组件**不解释任何动作语义**，原样上抛 `(id, payload)`。
 *
 * 按钮由后端随节点定义下发（重置 / 进入下一级 / 删除），执行与执行后的后续
 * 动作（刷新列表 / 选中新会话 / 打开地址）都由页面层机制与后端 `effects` 决定。
 */
function onAction(action: DetailAction) {
  emit('action', action.id, action.payload as Record<string, unknown> | undefined)
}

// 机制选中是唯一真相：渲染器挂载/切换（:key 重挂载触发 watch）即选中该会话
//
// 传的是**地址**（`node.path`，即 `<挂载目录>/<id>`）而不是名字：会话在前端的
// 身份是「空间 + id」，只传 id 会把「住在哪个空间」在这一跳丢掉——子智能体空间
// 里选中的会话于是被当成根空间的会话，消息发到了父智能体。地址解析见
// `schemas/vdfs.parseVdfsSessionAddr`。
//
// ⚠️ 地址**不一定是** `<挂载目录>/<id>`：子会话（`<父会话>/subsession/<子>`）的
// `ext` 也是 `session`，可它多嵌了两段。若原样交给 store，`parseVdfsSessionAddr`
// 会把 `<父会话>/subsession` 当成「空间」，接着清单、转写、收件箱、工作目录全部
// 按这个假空间拼地址——得到一串「会话内部不存在该路径」「没有 kind=messages 的
// 子节点」「该路径不可写入」。
//
// 但子会话**不是**不能看：它在后端是**独立会话**（凭自己的 id 直取，见
// `store::load_session_checked` 的「嵌套子会话也凭自身 id 命中」），与父会话住在
// 同一个空间里。于是这里只做一件事——把它**重新落到所属空间的门口**：
// `<挂载目录>/<子>`。空间由节点自述向上认（`sessionSpaceOf`），前端不认识
// `subsession` 这个段名。
//
// 顺带还要把节点自述一起交给 store：子会话不在挂载目录的 `list` 里，而
// `activeWorkdir` / 标题 / 运行态都从清单项取，缺了它面板会退化成「请先选工作目录」。
/** 选中代次：连点几项时，先发起的 stat 回执不得覆盖后选中的那一项 */
let selectSeq = 0

watch(
  () => props.node?.path,
  async (addr) => {
    if (!addr) return
    const seq = ++selectSeq
    const node = props.node
    const space = await sessionSpaceOf(addr)
    if (seq !== selectSeq) return
    // 正常会话：`space` 就是父目录，`vdfsJoin` 拼回来的地址与 `addr` 逐字节相同；
    // 子会话：被重新落到 `<挂载目录>/<子>`。解析不出空间（自述读不到）时**不否决**，
    // 原样交给 store——一次 IPC 抖动不该让会话变成打不开。
    const target = space ? vdfsJoin(space, vdfsBase(addr)) : addr
    void store.selectSession(target, node)
  },
  { immediate: true }
)

/**
 * 新建模式（无节点）：发送首条消息时才真正创建会话（懒创建）。
 *
 * 机制约定（资源生命周期联动）：
 * - 新建态不创建任何节点、清单不更新；
 * - 发送首条消息才真正建会话（草稿选项行的 metadata 补丁由会话选项栏通用
 *   缓冲产出；workdir 缺省回退最近使用目录由 store 兜底），同时把首条消息排进
 *   邮箱——**建会话与排队是一个原子操作**（`createSessionWithFirstMessage`），
 *   否则「队列项的 id === 新建出来的 id」这条不变式就得由调用方用局部变量维持；
 * - emit('created', id) 让工作台刷新清单并立即选中新会话；
 * - 本组件卸载 → 新选中项的 ChatMainPanel/ModelChatPanel 挂载 →
 *   消费排队消息（按 id 匹配）→ 发出首条消息，完成闭环。
 */
async function onSendFirst() {
  const text = draftText.value.trim()
  const images = [...draftImages.value]
  if ((!text && images.length === 0) || creating.value) return
  creating.value = true
  // 创建是异步的：先把 URL 所有权从输入区接到发送方，避免等待期间切换页面
  // 被输入区卸载回收。失败会接回草稿，成功则随首条消息转移给 store 邮箱。
  for (const image of images) {
    if (image.thumbnailUrl) claimedImageUrls.add(image.thumbnailUrl)
  }
  draftComposerRef.value?.transferImages(images)
  draftText.value = ''
  draftImages.value = []
  try {
    // 懒创建：此刻才真正建会话——一次 `vdfs/write`（写会话挂载根，无名字，
    // id 由后端生成）；草稿选择（机制通用 metadata 补丁）随创建一并落库，
    // 保证选中切换后选项栏回显与草稿一致。
    const id = await store.createSessionWithFirstMessage(
      draftComposerRef.value?.getDraftMetadata(),
      { text, images: images.length ? images : undefined }
    )
    // 成功即转移给邮箱 / 新会话面板；本发送方不再持有，也不得 revoke。
    claimedImageUrls.clear()
    if (!disposed) {
      // 创建完成是渲染器自己知道的事：交回两个**后续动作**（刷新清单 → 选中
      // 新会话），由页面层与后端 effects 走同一个执行入口。没有 `created` 这类
      // 业务事件——落点只由动作序列表达。
      emit('effect', { kind: 'refresh-list' })
      emit('effect', { kind: 'select', id })
    }
  } catch (e) {
    // 创建失败（后端没落库）→ 必须说出来，否则「点了没反应」；草稿内容原样保留，可重试。
    // 若切换 / 卸载后还没有接收方，回收本次接手的 URL。
    returnClaimedImages(images)
    if (!disposed) {
      draftText.value = text
      logger.error('Session', '新建会话失败：', e)
      showToast('error', `新建会话失败：${e instanceof Error ? e.message : String(e)}`)
    }
  } finally {
    creating.value = false
  }
}

defineExpose({
  currentTitle: () =>
    store.activeId === vdfsBase(props.node?.path ?? '')
      ? store.activeTitle
      : props.node?.title || props.node?.name || '',
})
</script>

<style scoped>
.session-editor {
  display: flex;
  width: 100%;
  height: 100%;
  min-height: 0;
  background: var(--surface-page);
}

.col-chat {
  flex: 1 1 auto;
  min-width: 0;
}

.session-create {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 2rem;
  overflow-y: auto;
}
.create-card {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
  width: min(40rem, 100%);
}
.create-title {
  margin: 0;
  font-size: var(--font-size-lg);
  font-weight: var(--font-weight-semibold);
  color: var(--text-primary);
  text-align: center;
}
.create-desc {
  margin: 0;
  font-size: var(--font-size-sm);
  color: var(--text-muted);
  line-height: var(--line-height-normal);
  text-align: center;
}

/* 新建态输入区（与现有会话 chat-controls 同构：输入框 + 选项行） */
.create-chat-input {
  width: 100%;
}
</style>
