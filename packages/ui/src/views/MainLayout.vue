<!--
  MainLayout — 应用根布局（全局单例职责，不含任何页面/导航知识）

  三栏工作台由各路由页面自持（VdfsView 嵌入唯一的 VdfsWorkbench 控件），
  本文件不再有外壳三栏；只承担**跨页面全局**职责：

  - 路由出口（RouterView）；
  - 全局浮动消息浮层（Toast，状态来自 useToast 单例，全 App 仅渲染一次）；
  - 全局命令面板（Cmd/Ctrl+K，显隐只有本文件持有；键盘是全 App 的，面板也是）；
  - 全局初始化：VDFS 转写同步 + 工作区恢复（须先于页面挂载）。
-->
<template>
  <div class="main-layout">
    <a class="skip-link" href="#main-content">跳到主要内容</a>
    <!-- 不加 :key：路由变化由 VdfsView 依 route.params 换算数据地址，
         控件（VdfsWorkbench）按绑定的数据地址自行重载 -->
    <main id="main-content" class="route-main" tabindex="-1">
      <RouterView v-slot="{ Component }">
        <component
          :is="Component"
          @open-command-palette="paletteOpen = true"
        />
      </RouterView>
    </main>
    <!-- 全局浮动消息浮层 -->
    <Toast />
    <!-- 首启引导（全 App 仅渲染一次；可见性由自己的 store 决定，
         且只在「该做的事还没做」时自动弹——见 stores/onboarding） -->
    <Onboarding />
    <!-- 全局命令面板（Cmd/Ctrl+K）：显隐只由快捷键表决定，不放进任何 store
         ——面板是本壳的职责（本文件是唯一持有它的人），第二份真相无益 -->
    <!-- 不注入任何「写死的类别命令」：面板自己按 `vdfs/tree` 搜得到每一个类别与
         它下面的面板，再补一张前端表中的名字就等于第二份真相。 -->
    <CommandPalette :visible="paletteOpen" @close="paletteOpen = false" />
    <!-- 快捷键速查（Cmd+/）：内容直接读登记表，所以它永远不会和真实键位不一致 -->
    <HotkeySheet :visible="sheetOpen" @close="sheetOpen = false" />
  </div>
</template>

<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { RouterView, useRouter } from 'vue-router'
import { startSessionTranscriptSync, stopSessionTranscriptSync, registerTranscriptMount } from '@/stores/sessionTranscriptSync'
import { startSessionNodeSync, stopSessionNodeSync, registerSessionMount } from '@/stores/sessionNodeSync'
import { startSessionInboxSync, stopSessionInboxSync, registerInboxMount } from '@/stores/sessionInboxSync'
import { setChimeSettingsSource } from '@/services/completionChime'
import { getWorkspacePath } from '@/services/home'
import { ensureSessionMountDir } from '@/services/vdfsScheme'
import { statVdfs, treeVdfs } from '@/services/vdfs'
import { READBACK_REASON } from '@/services/readback'
import { isSessionExt, resolveVdfsRenderer } from '@/registry/vdfsTypes'
import { dispatchHotkeys, useHotkeys } from '@/composables/useHotkeys'
import { useToast } from '@/composables/useToast'
import { vdfsBrowserPathOf } from '@/schemas/vdfsAddress'
import { vdfsParent } from '@/schemas/vdfs'
import { vdfsRoot } from '@/schemas/vdfsRoot'
import { useSessionsStore } from '@/stores/sessions'
import { useSoundSettingsStore } from '@/stores/soundSettings'
import { useOnboardingStore } from '@/stores/onboarding'
import { logger } from '@/utils/logger'
import { requestNewResource } from '@/utils/newResource'
import Toast from '@/components/common/Toast.vue'
import Onboarding from '@/components/common/Onboarding.vue'
import CommandPalette from '@/components/common/CommandPalette.vue'
import HotkeySheet from '@/components/common/HotkeySheet.vue'

const router = useRouter()
const sessions = useSessionsStore()
const { showToast } = useToast()
let disposed = false

/**
 * 全局浮层的显隐（全 App 唯一一份）。
 *
 * 不进任何 store：本文件是唯一持有它们的人，第二份真相无益。关闭一律走
 * `BaseModal` 自己的 `Esc` / 点遮罩——快捷键在模态里让路（守卫 2），所以
 * 「再按一次关掉」这条路**不存在**，写了也是一条永不命中的死分支。
 */
const paletteOpen = ref(false)
const sheetOpen = ref(false)

/**
 * 会话类别目录（**认出来的**，不是写死的 `/vdfs/session`）。
 *
 * 段名由后端 provider 决定；`ensureSessionMountDir` 是「某个类别挂在哪」的唯一实现。
 * 冷启动早期留空；Cmd+N 此时在 run 里现解析并吞键，不会把组合键还给浏览器。
 */
const sessionDir = ref('')

/**
 * 外观面板的地址 = **认出来的**，不是写死的 `<根>/<某个挂载名>/appearance`。
 *
 * 「哪个类别下面挂着这份面板」是后端的决定：前端只用手上那张纯 UI 映射
 * （`ext → 渲染器`，`registry/vdfsTypes`）在树里找第一个渲染器为 `appearance`
 * 的节点。写死挂载名会让「把面板挂到别的类别下」变成一次前端改动——正是
 * 「后端决策在前端固化」。
 */
async function openAppearance(): Promise<void> {
  const resp = await treeVdfs(READBACK_REASON.JUMP_TARGET, vdfsRoot(), { depth: 2 })
  const target = (resp.nodes ?? []).find((node) => resolveVdfsRenderer(node) === 'appearance')
  if (!target) {
    showToast('error', '没有找到外观设置面板')
    return
  }
  // 打开一个**文件**节点的机制形状是「父目录 + `?select=<末段名>`」（`VdfsView.onOpen`
  // 与 `router/guard` 同一约定）；推文件自己的地址没有意义——那是「列一份文件的清单」。
  void router.push({
    path: vdfsBrowserPathOf(vdfsParent(target.path)),
    query: { select: target.name },
  })
}

/**
 * 这张表是**快捷键的唯一登记处**，也是速查面板的唯一信源。
 *
 * 只有跨页面的动作挂在这里；页面局部的键（列表 ↑↓、类别数字）由拥有那份状态的
 * 控件自己登记（`VdfsWorkbench`），停止生成由聊天面板登记（`ModelChatPanel`）。
 * 判键、守卫、派发的机制全在 `composables/useHotkeys.ts`，这里只声明「按了做什么」。
 */
useHotkeys('main-layout', [
  {
    id: 'palette',
    keys: 'mod+k',
    group: '全局',
    label: '打开命令面板（全库直达）',
    run: () => {
      paletteOpen.value = true
    },
  },
  {
    id: 'hotkey-sheet',
    keys: 'mod+/',
    group: '全局',
    label: '看快捷键速查',
    run: () => {
      sheetOpen.value = true
    },
  },
  {
    id: 'appearance-settings',
    keys: 'mod+,',
    group: '全局',
    label: '打开外观与提示音',
    run: openAppearance,
  },
  {
    id: 'new-session',
    // 与命令面板的「新建会话」同一个目的地：会话类别目录。进入带 `new_type` 的
    // 目录且未选中任何项时，工作台会自动铺一张草稿（`VdfsWorkbench` 的 autoDraft）。
    keys: 'mod+n',
    group: '会话',
    label: '新建会话',
    // 冷启动早期 sessionDir 还没解析出来。若此时 `when` 不成立，按键会被还给
    // 浏览器（Cmd/Ctrl+N 正好是「新建窗口」）——用户明明按了建会话却弹出新窗口。
    // 因此这里恒吞键，目的地未就绪时在 run 里现解析（已缓存，不会重复 IPC）。
    //
    // 仅 push 到会话目录并不足够：用户正停在某个会话上时路由原地不动、工作台也
    // 不会铺草稿，「新建」就像失灵。到站后再发一条新建请求，由工作台按当前目录
    // 执行与「+」按钮同一条路径（见 utils/newResource 与 VdfsWorkbench 的消费端）。
    run: () => {
      const go = (dir: string) => {
        // Promise.resolve 包一层：测试里 router.push 是返回 void 的桩，生产里是 Promise，
        // 两种形状都等到站后再发请求，不把「有没有返回值」变成运行时分支。
        void Promise.resolve(router.push(vdfsBrowserPathOf(dir))).then(() =>
          nextTick(() => requestNewResource(dir))
        )
      }
      const dir = sessionDir.value
      if (dir) {
        go(dir)
      } else {
        void ensureSessionMountDir()
          .then((d) => {
            sessionDir.value = d
            go(d)
          })
          .catch((e) => logger.info('MainLayout', 'Cmd+N 未启用：会话挂载点没认出来', e))
      }
    },
  },
])

/**
 * 当前空间的会话挂载目录一变，就向三个实时消费端各登记一次。
 *
 * **为什么必须在这里**：会话挂载目录不止一份——子智能体空间
 * （`<根>/agent/<id>/…`）是一棵完整子树，内部有自己的 `session` 挂载，其下
 * 消息 / 会话节点 / 收件箱的地址前缀与根那份**不同**。只订根那一份，子空间里
 * 跑起来的会话在界面上永远不动（后端跑得再对也看不见）。
 *
 * 登记是**幂等**的，且允许在订阅启动**之前**调用（三个模块都把它记进自己的
 * 登记表，启动时按表逐份订阅），因此这里不必关心与 `onMounted` 的先后。
 */
watch(
  () => [sessions.sessionSpace, sessions.list.length] as const,
  async ([dir]) => {
    if (!dir) return
    // 只有**会话挂载点**才能推导 `<sid>/<集合段>`。会话内部路径（`<sid>/session`
    // / `<sid>/workdir` 等）也曾从这里流进来，结果三个消费端各自去 list 它、各自
    // 报「下没有任何会话可供推导」。登记前按节点自述核一次，错的地址就地挡住。
    const node = await statVdfs(READBACK_REASON.BOOTSTRAP, dir)
    if (disposed) return
    if (!isSessionExt(node?.new_type?.ext)) {
      logger.warn('MainLayout', `会话空间 ${dir} 不是会话挂载点，跳过实时订阅登记`)
      return
    }
    void registerSessionMount(dir)
    void registerTranscriptMount(dir)
    void registerInboxMount(dir)
  },
  { immediate: true },
)

onMounted(async () => {
  // 启动**会话转写同步**（VDFS 变更 → 会话 store）
  //
  // 实时面的全部内容只经一条通道（`event_bus` 的 `vdfs` 频道 + `vdfs/watch` 登记）。
  // 会话是容器，其下是若干并列的集合（消息 / 子会话 / 记忆 / 工作目录，后续还有
  // 任务列表、请求队列……），地址形状统一为 `<sid>/<集合段>/<项 id>`，**身份就是
  // 地址末段**。两类地址各有归属：`<sid>` = 会话节点自身（运行态 / 资源，归
  // `sessionNodeSync`）；`<sid>/message/<mid>` = 一条消息（归这里）。
  //
  // 消息帧的语义全在字段上，没有操作枚举——顺序是**节点属性**（`ChatNode.seq`），
  // 到达顺序与显示顺序无关。载荷就是帧本身：`delta` 有 ⇒ 零回读追加、`content` 有
  // ⇒ 零回读整条替换、只有 `status` ⇒ 本地已有就零回读迁移状态、`removed` ⇒ 就地
  // 移除；只有「本端缺基线」（身份未知）才回读 `stat` + `read`。
  //
  // 落地目标由本外壳**显式注入**（本模块不认识 Pinia）：判「本地有没有这条消息」
  // （决定要不要回读补基线）、应用一批消息帧、整份重读（resync / 回读失败走
  // loadMessages）。
  //
  // 增量收的是**一批**而不是一条：同步层把 ~48ms 窗口内的增量帧按会话攒批，
  // 一批只做一次 store 提交与一次消息树重建——逐帧提交的代价是 O(历史条数 × 帧数)，
  // 长会话下那才是端到端的主要热点。回读结果**不等窗口**（身份 / 基线的权威来源）。
  void startSessionTranscriptSync({
    hasMessage: (sid, mid) => sessions.hasMessage(sid, mid),
    applyTranscriptMessages: (sid, msgs) => sessions.applyTranscriptMessages(sid, msgs),
    reload: async (sid) => {
      await sessions.loadMessages(sid)
    },
    // resync 覆盖全部已知会话，而非只覆盖收到过帧的（断线期间静默的会话也要补）
    allSessionIds: () => sessions.list.map((s) => s.id),
  })

  // 会话清单的 VDFS 订阅同样由外壳接线（store 自己不挂监听器），
  // 于是 HMR / 测试不会叠监听器，订阅的启停也看得见。
  // 现在是 async：订阅前缀（会话挂载目录）要按数据认出来，不是常量。
  await startSessionNodeSync(sessions)
  if (disposed) return

  // 启动**收件箱同步**（排队中的用户消息 → 「待发送」气泡； 步③）
  //
  // 它补的是转写实时面看不见的那一段：消息已入队、空间还在忙，要等当前轮跑完
  // 才被消费。落库后的权威帧由转写消费端照实显示（**无论发送方是谁**），而排队
  // 中这段时间里，「不是我发的消息」（CLI / telegram / 心跳 / 别的进程）连
  // `working` 乐观置位都没有——本模块把队列里有几条、各是什么显示出来。
  //
  // 三个落地动作与转写那一套同构，落点都是 sessions store 的 inbox 部分：
  // 入队（带节点视图）⇒ 加一条，文案取后端 `description`（`待消费 · <预览>`）；
  // 出队 / 取消 / 清空（无载荷）⇒ 回读 `stat` 分辨删除后移除；resync ⇒ 整份重列。
  void startSessionInboxSync({
    applyInboxItem: (sid, entry) => sessions.applyInboxItem(sid, entry),
    removeInboxItem: (sid, iid) => sessions.removeInboxItem(sid, iid),
    reloadInbox: async (sid) => {
      await sessions.refreshInbox(sid)
    },
    allSessionIds: () => sessions.list.map((s) => s.id),
  })

  // 提示音的设置来源同样由外壳注入（service 不认识 store）：
  // 传的是**取值函数**而非快照，用户改了开关/音量下一声就生效。
  setChimeSettingsSource(() => {
    const s = useSoundSettingsStore()
    return { enabled: (kind) => s.isKindEnabled(kind), volume: s.volume }
  })

  // 恢复全局会话状态：lastWorkdir 供新建会话作默认工作区；
  // sessions store 清单供聊天组件查元数据
  try {
    await getWorkspacePath()
    if (disposed) return
  } catch (err) {
    logger.warn('MainLayout', '恢复全局工作区失败:', err)
  }
  void sessions.refreshList()

  // 首启引导：**只在「该做的事还没做」时自动弹**（判据见 stores/onboarding），
  // 不阻塞任何启动流程——它只是浮层，数据侧照旧自己拉。
  void useOnboardingStore().maybeOpen()

  // Cmd+N 的目的地（会话类别在哪）在这里预先解析一次；冷启动早期按键也会在 run 里兜底解析。
  ensureSessionMountDir()
    .then((dir) => {
      sessionDir.value = dir
    })
    .catch((e) => logger.info('MainLayout', 'Cmd+N 未启用：会话挂载点没认出来', e))
})

// 全局键监听：装在 setup 里、拆在 unmount，与上面那张表的注册期**同宽**
// （`useHotkeys` 走 onScopeDispose，作用域一结束绑定就消失）。
window.addEventListener('keydown', dispatchHotkeys)
onBeforeUnmount(() => {
  disposed = true
  window.removeEventListener('keydown', dispatchHotkeys)
  stopSessionTranscriptSync()
  stopSessionNodeSync()
  stopSessionInboxSync()
})
</script>

<style scoped>
.main-layout {
  display: flex;
  width: 100%;
  height: 100vh;
  overflow: hidden;
}

.route-main {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
}

.route-main:focus {
  outline: none;
}

.skip-link {
  position: fixed;
  top: 0.5rem;
  left: 0.5rem;
  z-index: var(--z-toast);
  transform: translateY(-180%);
  padding: 0.65rem 0.9rem;
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-md);
  background: var(--surface-overlay);
  color: var(--text-primary);
  box-shadow: var(--shadow-2);
  white-space: nowrap;
}

.skip-link:focus {
  transform: translateY(0);
}
</style>
