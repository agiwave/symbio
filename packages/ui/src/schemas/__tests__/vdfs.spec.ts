/**
 * VDFS 协议前端侧纯逻辑单测（node 环境）
 *
 * 覆盖：访问位解析、目录判定、扩展名推导、路径代数、校验载荷还原。
 * 这些都是机制级纯函数——页面与渲染器的一切寻址/判定都经它们，必须覆盖。
 */

import { describe, expect, it } from 'vitest'
import {
  VDFS_STATUS_ABORTED,
  VDFS_STATUS_ACTIVE,
  VDFS_STATUS_COMPLETED,
  VDFS_STATUS_FAILED,
  VDFS_STATUS_PENDING,
  VDFS_STATUS_REMOVED,
  VDFS_STATUS_STREAMING,
  VDFS_STATUS_WAITING_USER_ACTION,
  VDFS_STATUS_WORKING,
  actionFileOf,
  assembleVdfsTree,
  isVdfsDir,
  isVdfsDraft,
  isVdfsSystemAddr,
  isVdfsUnder,
  parseVdfsValidation,
  agentRuntimeOf,
  vdfsAccessOf,
  vdfsBase,
  vdfsExtOf,
  vdfsJoin,
  vdfsParent,
  type VdfsItem,
  type VdfsNode,
} from '../vdfs'
// 命名空间导入：用于「导出的常量集合恰好是这些」这类**闭集**断言
// （见文件末尾的「变更词汇表」describe）。它不能只靠类型检查表达——
// 多导出一个人家看不见的常量，类型系统不会报错。
import * as vdfsModule from '../vdfs'
import {
  NODE_STATUS_ABORTED,
  NODE_STATUS_COMPLETED,
  NODE_STATUS_FAILED,
  NODE_STATUS_PENDING,
  NODE_STATUS_REMOVED,
  NODE_STATUS_STREAMING,
  NODE_STATUS_WAITING_USER_ACTION,
  NODE_STATUSES,
  isNodeStatus,
} from '../chat_node'
import { resetVdfsRoot, setVdfsRoot, vdfsRoot } from '../vdfsRoot'

// 合成根：**故意不是**后端当前挂载名——本文件全部断言与根名无关，
// 后端改挂载名（换成任何值）这里一个字都不用改。
const ROOT = '@vfs'
setVdfsRoot(ROOT)

function node(partial: Partial<VdfsNode> & { name: string }): VdfsNode {
  return {
    path: `/${partial.name}`,
    title: partial.name,
    kind: 'file',
    status: 'active',
    access: 'r',
    ...partial,
  }
}

describe('vdfsAccessOf / isVdfsDir', () => {
  it('按紧凑串解析四个访问位', () => {
    expect(vdfsAccessOf({ access: 'rwlt' })).toEqual({
      read: true, write: true, list: true, traverse: true,
    })
    expect(vdfsAccessOf({ access: 'lt' })).toEqual({
      read: false, write: false, list: true, traverse: true,
    })
    expect(vdfsAccessOf({ access: '' }).read).toBe(false)
    expect(vdfsAccessOf(null).list).toBe(false)
  })

  it('目录判定只看访问位 l，不看 kind（机制不含类型特判）', () => {
    expect(isVdfsDir({ access: 'lt' })).toBe(true)
    expect(isVdfsDir({ access: 'rw' })).toBe(false)
    // kind 声称是目录但无 l 位 → 仍非目录（先落到变量上以绕开字面量多余属性检查）
    const claimsDir = { access: 'r', kind: 'dir' }
    expect(isVdfsDir(claimsDir)).toBe(false)
  })
})

describe('isVdfsSystemAddr（地址空间的两个半边）', () => {
  it('虚拟根自身与根之下都是系统资源地址', () => {
    expect(isVdfsSystemAddr(ROOT)).toBe(true)
    expect(isVdfsSystemAddr(vdfsRoot())).toBe(true)
    expect(isVdfsSystemAddr('@vfs/model/gpt4')).toBe(true)
  })

  it('工作目录里的物理文件不是系统资源地址（重命名只对物理侧开放）', () => {
    expect(isVdfsSystemAddr('notes/a.md')).toBe(false)
    expect(isVdfsSystemAddr('/tmp/demo.zip')).toBe(false)
    // 前缀相近但不是系统根：不得按 startsWith(根) 误判
    expect(isVdfsSystemAddr('@vfsx/a')).toBe(false)
  })
})

describe('isVdfsDraft（草稿 == 没有路径）', () => {
  it('没有 path（含空串 / 缺字段）即为草稿', () => {
    expect(isVdfsDraft({ path: '' })).toBe(true)
    expect(isVdfsDraft({})).toBe(true)
  })

  it('null / undefined 也算草稿（调用方不必先判空）', () => {
    expect(isVdfsDraft(null)).toBe(true)
    expect(isVdfsDraft(undefined)).toBe(true)
  })

  it('一旦落盘（有非空 path）就不是草稿——名字不是判据', () => {
    expect(isVdfsDraft({ path: '@vfs/model/gpt4' })).toBe(false)
    expect(isVdfsDraft({ path: 'notes/a.md' })).toBe(false)
  })
})

describe('isVdfsUnder（选中项是否还属于当前目录）', () => {
  it('自身与任意深度的后代都算「在其之下」', () => {
    expect(isVdfsUnder('@vfs/agent', '@vfs/agent')).toBe(true)
    expect(isVdfsUnder('@vfs/agent/abc', '@vfs/agent')).toBe(true)
    expect(isVdfsUnder('@vfs/agent/abc/message/m1', '@vfs/agent')).toBe(true)
  })

  it('兄弟 / 父辈 / 别处都不算', () => {
    expect(isVdfsUnder('@vfs/model/gpt4', '@vfs/agent')).toBe(false)
    expect(isVdfsUnder('@vfs', '@vfs/agent')).toBe(false)
  })

  it('★ 前缀相近但**不是**同一段：不得按裸 startsWith 误判', () => {
    expect(isVdfsUnder('@vfs/agent-2/x', '@vfs/agent')).toBe(false)
    expect(isVdfsUnder('@vfs/agentx', '@vfs/agent')).toBe(false)
  })

  it('空路径 / 空目录一律不算（调用方不必先判空）', () => {
    expect(isVdfsUnder('', '@vfs/agent')).toBe(false)
    expect(isVdfsUnder(undefined, '@vfs/agent')).toBe(false)
    expect(isVdfsUnder('@vfs/agent/abc', '')).toBe(false)
  })
})

describe('vdfsExtOf', () => {
  it('显式 ext 优先于 name 推导', () => {
    expect(vdfsExtOf(node({ name: 'local', ext: 'form' }))).toBe('form')
  })

  it('无显式 ext 时由末段名推导（大小写归一）', () => {
    expect(vdfsExtOf(node({ name: 'note.MD' }))).toBe('md')
    expect(vdfsExtOf(node({ name: '/a/b/config.json' }))).toBe('json')
  })

  it('无扩展名 / 隐藏文件 / 尾点 均不推导', () => {
    expect(vdfsExtOf(node({ name: 'noext' }))).toBeUndefined()
    expect(vdfsExtOf(node({ name: '.env' }))).toBeUndefined()
    expect(vdfsExtOf(node({ name: 'a.' }))).toBeUndefined()
  })
})

describe('路径代数（根锚点口径）', () => {
  it('vdfsJoin 规整斜杠', () => {
    expect(vdfsJoin(ROOT, 'setting')).toBe(`${ROOT}/setting`)
    expect(vdfsJoin('@vfs/setting', 'local')).toBe('@vfs/setting/local')
    expect(vdfsJoin('@vfs/setting/', '/local/')).toBe('@vfs/setting/local')
    expect(vdfsJoin('@vfs/setting', '')).toBe('@vfs/setting')
    expect(vdfsJoin('', 'a')).toBe('@vfs/a')
  })

  it('vdfsParent 逐级上溯到虚拟根', () => {
    expect(vdfsParent('@vfs/setting/local')).toBe('@vfs/setting')
    expect(vdfsParent(`${ROOT}/setting`)).toBe(ROOT)
    expect(vdfsParent(ROOT)).toBe(ROOT)
    expect(vdfsParent('@vfs/setting/local/')).toBe('@vfs/setting')
  })

  it('vdfsBase 取末段名', () => {
    expect(vdfsBase('@vfs/setting/local')).toBe('local')
    expect(vdfsBase('@vfs/setting/')).toBe('setting')
    expect(vdfsBase(ROOT)).toBe(ROOT)
  })

  it('方案根：`//` 属于根名，不归一成 `:`', () => {
    setVdfsRoot('test://')
    try {
      expect(vdfsRoot()).toBe('test://')
      expect(vdfsJoin(vdfsRoot(), 'agent')).toBe('test://agent')
      expect(vdfsJoin(vdfsJoin(vdfsRoot(), 'agent'), 'abc')).toBe('test://agent/abc')
      expect(vdfsParent('test://agent')).toBe('test://')
      expect(vdfsParent('test://agent/abc')).toBe('test://agent')
      expect(vdfsBase('test://agent')).toBe('agent')
      expect(isVdfsSystemAddr('test://agent')).toBe(true)
      expect(isVdfsSystemAddr('test://agentx')).toBe(true)
    } finally {
      setVdfsRoot(ROOT)
    }
  })
})

describe('actionFileOf（动作结果里的文件载荷）', () => {
  it('认形状不认动作：有 filename + b64 就下载', () => {
    expect(actionFileOf({ id: 'b1', filename: 'b1.zip', b64: 'UEsDBA==' })).toEqual({
      filename: 'b1.zip',
      b64: 'UEsDBA==',
    })
  })

  it('非对象 / 缺字段 / 空串一律不算文件载荷', () => {
    expect(actionFileOf(null)).toBeNull()
    expect(actionFileOf(undefined)).toBeNull()
    expect(actionFileOf('b1.zip')).toBeNull()
    expect(actionFileOf({ filename: 'b1.zip' })).toBeNull()
    expect(actionFileOf({ b64: 'UEsDBA==' })).toBeNull()
    expect(actionFileOf({ filename: '', b64: '' })).toBeNull()
    // 「测试连接」这类只回 status 的动作：没有文件载荷
    expect(actionFileOf({ status: 'connected' })).toBeNull()
  })
})

describe('parseVdfsValidation', () => {
  it('从错误文案里还原字段级校验载荷', () => {
    const raw =
      '校验未通过: {"message":"设置校验未通过","fields":[{"field":"port","message":"不能大于 65535"}]}'
    const parsed = parseVdfsValidation(raw)
    expect(parsed?.message).toBe('设置校验未通过')
    expect(parsed?.fields).toEqual([{ field: 'port', message: '不能大于 65535' }])
  })

  it('可接受 Error 对象（服务层抛错形态）', () => {
    const err = new Error('{"message":"非法的键","fields":[]}')
    expect(parseVdfsValidation(err)?.message).toBe('非法的键')
  })

  it('纯文本错误返回 null（调用方按纯文本展示）', () => {
    expect(parseVdfsValidation('端口不合法')).toBeNull()
    expect(parseVdfsValidation('')).toBeNull()
    expect(parseVdfsValidation(undefined)).toBeNull()
  })
})

describe('vdfsRoot — 根锚点', () => {
  it('登记后可读回，且自动归一化尾部分隔符', () => {
    setVdfsRoot(`${ROOT}/`)
    expect(vdfsRoot()).toBe(ROOT)
  })

  it('方案根保留 `://`，不把 `//` 当尾斜杠折叠', () => {
    setVdfsRoot('test://')
    expect(vdfsRoot()).toBe('test://')
    setVdfsRoot('test:///')
    expect(vdfsRoot()).toBe('test://')
    setVdfsRoot(ROOT)
  })

  it('reset 后退化为空串（无虚拟半）', () => {
    resetVdfsRoot()
    expect(vdfsRoot()).toBe('')
    expect(isVdfsSystemAddr('anything')).toBe(false)
    setVdfsRoot(ROOT) // 恢复，避免影响其它用例（若拆分文件可删）
  })
})

/**
 * 消息类节点状态词**只有一份定义**（在 `chat_node`），VDFS 侧是别名。
 *
 * 这条断言锁的是一个具体的失败模式：状态词表曾有两份，`aborted` 只补进了其中
 * 一份，消费端于是把整条状态
 * **静默丢弃**——中止后的根级骨架显示为已完成、重试入口不出现。两份变一份后，
 * "漏改一份"在结构上不再可能；
 * 但"有人又写了一行字面量"仍可能，所以这里把它钉住。
 */
describe('节点状态词：VDFS 侧是 chat_node 的别名', () => {
  it('消息类 VDFS 常量与消息状态常量**同值**（不是各写一份字面量）', () => {
    expect(VDFS_STATUS_PENDING).toBe(NODE_STATUS_PENDING)
    expect(VDFS_STATUS_STREAMING).toBe(NODE_STATUS_STREAMING)
    expect(VDFS_STATUS_WAITING_USER_ACTION).toBe(NODE_STATUS_WAITING_USER_ACTION)
    expect(VDFS_STATUS_COMPLETED).toBe(NODE_STATUS_COMPLETED)
    expect(VDFS_STATUS_FAILED).toBe(NODE_STATUS_FAILED)
    expect(VDFS_STATUS_ABORTED).toBe(NODE_STATUS_ABORTED)
    expect(VDFS_STATUS_REMOVED).toBe(NODE_STATUS_REMOVED)
  })

  it('VDFS 侧可达的消息状态词集合与词表**完全相等**（漏一个或凭空多一个都红）', () => {
    const viaVdfs = [
      VDFS_STATUS_PENDING,
      VDFS_STATUS_STREAMING,
      VDFS_STATUS_WAITING_USER_ACTION,
      VDFS_STATUS_COMPLETED,
      VDFS_STATUS_FAILED,
      VDFS_STATUS_ABORTED,
      VDFS_STATUS_REMOVED,
    ]
    expect([...viaVdfs].sort()).toEqual([...NODE_STATUSES].sort())
  })

  it('会话类状态与未知词不属于消息词表（isNodeStatus 拦住它们）', () => {
    expect(isNodeStatus(VDFS_STATUS_WORKING)).toBe(false)
    expect(isNodeStatus(VDFS_STATUS_ACTIVE)).toBe(false)
    expect(isNodeStatus('paused')).toBe(false)
  })
})

/**
 * `agentRuntimeOf`：会话节点 → 运行态。
 *
 * 后端把运行态当作**节点属性**下发（`AgentStateChange` 写 `attributes.outcome`
 * / `error`），前端必须**逐个读出来**。漏读一个的代价不是"少显示一条"，
 * 而是整条状态被**静默丢弃**——UI 永远看不到它，且不报错。
 */
describe('agentRuntimeOf：两个场景属性都必须落地', () => {
  it('状态直通；无场景属性时只有 status', () => {
    expect(agentRuntimeOf(node({ name: 's', status: 'active' }))).toEqual({ status: 'active' })
  })

  it('outcome 只在三取值内落地（未知值不推断）', () => {
    expect(agentRuntimeOf({ ...node({ name: 's' }), outcome: 'aborted' }).outcome).toBe('aborted')
    expect(agentRuntimeOf({ ...node({ name: 's' }), outcome: 'failed' }).outcome).toBe('failed')
    expect(agentRuntimeOf({ ...node({ name: 's' }), outcome: 'weird' }).outcome).toBeUndefined()
  })

  it('error 独立落地', () => {
    const failed = agentRuntimeOf({
      ...node({ name: 's', status: 'failed' }),
      error: '能力收集失败',
    })
    expect(failed.error).toBe('能力收集失败')
  })

  it('空串视为缺省（不得让一个空错误占住"有待处理状态"的判定）', () => {
    const rt = agentRuntimeOf({ ...node({ name: 's' }), error: '' })
    expect(rt.error).toBeUndefined()
  })
})

describe('assembleVdfsTree：扁平 path → 目录树', () => {
  const wd = `${ROOT}/wd`
  const item = (path: string): VdfsItem => ({
    ...node({ name: path.slice(wd.length + 1) }),
    path,
  })

  it('按 path 的父子关系连边，层级由父节点带出', () => {
    const tree = assembleVdfsTree(
      [
        item(`${wd}/src`),
        item(`${wd}/README.md`),
        item(`${wd}/src/lib.rs`),
        item(`${wd}/src/deep`),
        item(`${wd}/src/deep/a.txt`),
      ],
      wd,
    )
    expect(tree.map((t) => t.item.path)).toEqual([`${wd}/src`, `${wd}/README.md`])
    const src = tree[0]
    expect(src.children.map((c) => c.item.path)).toEqual([
      `${wd}/src/lib.rs`,
      `${wd}/src/deep`,
    ])
    expect(src.children[1].children.map((c) => c.item.path)).toEqual([`${wd}/src/deep/a.txt`])
  })

  it('孤儿（父不在清单）落顶层而不是被丢弃——截断页也能显示已拿到的项', () => {
    const tree = assembleVdfsTree([item(`${wd}/orphan/child`)], wd)
    expect(tree).toHaveLength(1)
    expect(tree[0].item.path).toBe(`${wd}/orphan/child`)
  })

  it('重复 path 只保留一条；空清单返回空树', () => {
    const p = `${wd}/dup`
    expect(assembleVdfsTree([item(p), item(p)], wd)).toHaveLength(1)
    expect(assembleVdfsTree([], wd)).toEqual([])
  })

  it('不认识任何类型 / 段名：只按 path 组装', () => {
    // 即便路径段是随机的、access 各异，也照连边——判据里没有类型名
    const a = `${wd}/x-y_z`
    const tree = assembleVdfsTree([item(a), item(`${a}/q.zzz`)], wd)
    expect(tree[0].children[0].item.path).toBe(`${a}/q.zzz`)
  })
})

describe('变更信封：**没有操作枚举**', () => {
  /**
   * 这条断言锁的是**判据**本身，不是某个具体取值：
   *
   * > 一个变更取值（或一个载荷字段）必须有**生产性生产者**，否则它不是词汇的
   * > 一部分，只是别人误以为它存在的理由。
   *
   * 曾经这里有 6 个取值（`renamed` / `appended` / `truncated` 无生产者，先删）；
   * 连 `created` / `updated` / `deleted` 操作枚举也整个退役——语义全在
   * `data` 的字段上（消息帧的 `delta` / `content` / `status = removed`），信封
   * 只剩 `path` + 可选 `data`。本断言保证想给操作枚举**翻案**的人必须先给出
   * 生产者与「枚举 → 分派」比按字段落地更好的论证，否则红。
   */
  it('不再导出任何 VDFS_CHANGE_* 操作枚举', () => {
    const names = Object.keys(vdfsModule).filter((k) => k.startsWith('VDFS_CHANGE_'))
    expect(names).toEqual([])
  })

  it('重同步指令不是一条变更：它是指令，且刻意不带 path', () => {
    // 若把 RESYNC 也算进 VDFS_CHANGE_* 前缀，上面的缺席断言会红——
    // 这条测试反过来锁住「它没被并进去」。
    expect(vdfsModule.VDFS_BUS_RESYNC).toBe('resync')
    expect(vdfsModule.VDFS_BUS_RESYNC.startsWith('VDFS_CHANGE_')).toBe(false)
  })
})
