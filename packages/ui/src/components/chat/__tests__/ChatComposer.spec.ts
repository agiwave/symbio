// @vitest-environment happy-dom
/**
 * ChatComposer —— **装配与透传**的单测
 *
 * 本组件存在的理由是：输入区（`ChatInputArea + ChatOptionBar`）此前在
 * `Session.vue`（草稿态）与 `ModelChatPanel.vue`（会话态）各装配一遍，
 * 「输入区由什么组成」有两个答案。收成一处后，这里钉住三件事：
 *
 * 1. **两件都在** —— 装配不会悄悄少一件（选项行是「输入区」的一部分，不是可选配件）；
 * 2. **`sessionId` 原样透传，且草稿态必须是 `undefined`** —— 选项行按「有没有
 *    sessionId」决定「选择写后端」还是「缓冲待创建」。透传成**空串**会让它
 *    误以为有会话（空串是合法 prop 值），从而把草稿选择丢掉；
 * 3. **定义 / 值 / 条件作用域原样透传** —— 定义随节点下发，本组件**不回读**；
 *    少透传一样，选项栏就会退回「全按定义缺省值显示」的静默降级；
 * 4. **暴露面只经一个 ref** —— `resetHeight` / `getDraftMetadata` 分别委派给
 *    两件子件，父级不必各持一个 ref。
 *
 * 环境说明：只桩掉选项行（它经 `useSessionOptionBar` 出站到后端）。输入框用真件
 * ——`resetHeight` 委派与 `autofocus` 都是它自己的行为，桩掉就测了个空。
 */
import { describe, it, expect, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import { nextTick } from 'vue'

/**
 * 选项行桩：记录收到的 `sessionId`，并暴露 `getDraftMetadata`（真件同样暴露）。
 * `sessionId` 为 `undefined` 时不落 DOM 属性，以便用属性存在与否区分「没传」与
 * 「传了空串」。
 */
vi.mock('../ChatOptionBar.vue', async () => {
  const { defineComponent, h } = await import('vue')
  return {
    default: defineComponent({
      name: 'ChatOptionBarStub',
      props: {
        sessionId: { type: String, default: undefined },
        definition: { type: Object, default: null },
        values: { type: Object, default: null },
        scope: { type: Object, default: null },
      },
      setup(props, { expose }) {
        expose({
          getDraftMetadata: () => ({ probe: props.sessionId ?? 'draft' }),
        })
        return () =>
          h('div', {
            class: 'option-bar-stub',
            ...(props.sessionId !== undefined ? { 'data-session': props.sessionId } : {}),
          })
      },
    }),
  }
})

import ChatComposer from '../ChatComposer.vue'

function optionBar(w: ReturnType<typeof mount>) {
  return w.findComponent({ name: 'ChatOptionBarStub' })
}

describe('ChatComposer：装配', () => {
  it('输入框与选项行一起装配（选项行不是可选配件）', () => {
    const w = mount(ChatComposer)
    expect(w.find('textarea').exists()).toBe(true)
    expect(optionBar(w).exists()).toBe(true)
  })

  // 水位条排在输入框**上方**：它说的是「这一轮开头有多满」，读它的时机是
  // 「我要不要发这一句」，所以必须在提交手势之前出现在视野里。
  // 装配传的是方言（`ReadingSection`），不是「水位」这个业务形状——见 prop 的说明。
  it('读数在输入框之上（有数才出现）', () => {
    const meter = {
      rows: [{ label: '已用', value: '45k / 128k' }],
      bar: { level: 0.35, marks: [0.7] },
    }
    const w = mount(ChatComposer, { props: { meter } })
    expect(w.find('.reading-meter').exists()).toBe(true)
    const nodes = w.element.querySelectorAll('.reading-meter, textarea')
    expect(nodes[0].className).toContain('reading-meter')

    // 草稿态（会话还没落盘）没有读数可比 ⇒ 不出现，而不是出现一条空条
    expect(mount(ChatComposer).find('.reading-meter').exists()).toBe(false)
  })

  it('切会话后接受只有裁剪行的读数，并随缺数整条收起', async () => {
    const w = mount(ChatComposer, {
      props: {
        meter: {
          rows: [{ label: '已用', value: '45k / 128k' }],
          bar: { level: 0.35, marks: [0.7] },
        },
      },
    })
    await w.setProps({
      meter: {
        rows: [
          {
            label: '上下文裁剪',
            value: '保留 1 段 · 裁剪 2 段',
            hint: '本轮段预算 1k；已裁剪：长期记忆（800）、术语表（200）',
          },
        ],
      },
    })

    expect(w.text()).toContain('上下文裁剪')
    expect(w.text()).not.toContain('45k / 128k')
    expect(w.find('.meter-track').exists()).toBe(false)
    expect(w.find('.meter-row').attributes('title')).toContain('长期记忆（800）')

    await w.setProps({ meter: undefined })
    expect(w.find('.reading-meter').exists()).toBe(false)
  })
})

describe('ChatComposer：sessionId 两种模式', () => {
  it('草稿态（不传 sessionId）⇒ 选项行拿到 undefined，而不是空串', () => {
    const w = mount(ChatComposer)
    expect(optionBar(w).props('sessionId')).toBeUndefined()
    // 空串是合法 prop 值 ⇒ 选项行会当成「某个会话」⇒ 草稿选择不再缓冲。挡住它。
    expect(optionBar(w).attributes('data-session')).toBeUndefined()
  })

  it('会话态 ⇒ sessionId 原样透传给选项行', () => {
    const w = mount(ChatComposer, { props: { sessionId: 's9' } })
    expect(optionBar(w).props('sessionId')).toBe('s9')
    expect(optionBar(w).attributes('data-session')).toBe('s9')
  })
})

describe('ChatComposer：选项定义与值（本组件不回读）', () => {
  const definition = { binding: 'option', sections: [] }

  it('定义 / 值 / 条件作用域原样透传（少一样就是静默降级）', () => {
    const w = mount(ChatComposer, {
      props: {
        sessionId: 's9',
        definition,
        values: { workdir: '/w' },
        scope: { message_count: 2 },
      },
    })
    expect(optionBar(w).props('definition')).toEqual(definition)
    expect(optionBar(w).props('values')).toEqual({ workdir: '/w' })
    expect(optionBar(w).props('scope')).toEqual({ message_count: 2 })
  })

  it('草稿态不传定义 ⇒ 选项行拿到 null（不是 undefined 与 null 混用）', () => {
    const w = mount(ChatComposer)
    expect(optionBar(w).props('definition')).toBeNull()
  })
})

describe('ChatComposer：暴露面（父级只认一个 ref）', () => {
  it('text 走 v-model 双向：父级给初值，输入回流父级', async () => {
    let text = '初始'
    const w = mount(ChatComposer, {
      props: { modelValue: text, 'onUpdate:modelValue': (v: string) => (text = v) },
    })
    expect((w.find('textarea').element as HTMLTextAreaElement).value).toBe('初始')

    await w.find('textarea').setValue('改过了')
    expect(text).toBe('改过了')
  })

  it('resetHeight() 委派给输入框（复位自动高度）', () => {
    const w = mount(ChatComposer)
    const ta = w.find('textarea').element as HTMLTextAreaElement
    ta.style.height = '120px'

    ;(w.vm as unknown as { resetHeight: () => void }).resetHeight()

    expect(ta.style.height).toBe('auto')
  })

  it('getDraftMetadata() 委派给选项行（草稿选择缓冲）', () => {
    const w = mount(ChatComposer)
    expect((w.vm as unknown as { getDraftMetadata: () => unknown }).getDraftMetadata()).toEqual({
      probe: 'draft',
    })
  })

  it('autofocus ⇒ 挂载后焦点落在输入框（聚焦由输入框自己管）', async () => {
    // 必须真的挂到 document 上：focus() 对游离节点无效（activeElement 不动）
    const w = mount(ChatComposer, { props: { autofocus: true }, attachTo: document.body })
    await flushPromises()
    await nextTick()
    expect(document.activeElement).toBe(w.find('textarea').element)
    w.unmount()
  })

  it('未开 autofocus ⇒ 不抢焦点', async () => {
    const w = mount(ChatComposer, { attachTo: document.body })
    await flushPromises()
    await nextTick()
    expect(document.activeElement).not.toBe(w.find('textarea').element)
    w.unmount()
  })
})

/**
 * 发送键 / 停止键 —— **一个控件只能有一种语义**。
 *
 * 回归动机：呈现曾按「输入框里有没有字」分叉——运行中且有字时显示纸飞机与提示
 * 「发送新消息」，而实际动作是**中止当前轮**（父级在运行中只认中止，不排队）。
 * 用户以为在排队，实际把正在跑的一轮杀掉了。现在三者（图标 / 提示语 / 可点性）
 * 统一由 `isLoading` 决定，回车在运行中不再提交（回车是发送手势，不该用来中止）。
 */
describe('ChatComposer：发送键 / 停止键同一个语义点', () => {
  const sendBtn = (w: ReturnType<typeof mount>) => w.find('.send-btn')

  it('空闲 ⇒ 发送（有内容才可点）', async () => {
    const w = mount(ChatComposer, { props: { modelValue: 'hello' } })
    expect(sendBtn(w).attributes('title')).toBe('发送')
    expect(sendBtn(w).classes()).not.toContain('stop-btn')

    await sendBtn(w).trigger('click')
    expect(w.emitted('submit')).toHaveLength(1)
  })

  it('空闲且无内容 ⇒ 禁用', () => {
    const w = mount(ChatComposer)
    expect(sendBtn(w).attributes('disabled')).toBeDefined()
  })

  it('运行中 ⇒ 停止；输入框里有字也仍然是停止', () => {
    const w = mount(ChatComposer, { props: { isLoading: true, modelValue: '下一句' } })
    expect(sendBtn(w).attributes('title')).toBe('停止')
    expect(sendBtn(w).classes()).toContain('stop-btn')
  })

  it('运行中点它 ⇒ 提交（父级把它翻成中止）', async () => {
    const w = mount(ChatComposer, { props: { isLoading: true } })
    await sendBtn(w).trigger('click')
    expect(w.emitted('submit')).toHaveLength(1)
  })

  it('运行中回车**不**提交（否则写下一句时会顺手中止正在跑的一轮）', async () => {
    const w = mount(ChatComposer, { props: { isLoading: true, modelValue: '下一句' } })
    await w.find('textarea').trigger('keydown', { key: 'Enter' })
    expect(w.emitted('submit')).toBeUndefined()
  })

  it('空闲回车 ⇒ 提交（既有手势不变）', async () => {
    const w = mount(ChatComposer, { props: { modelValue: 'hello' } })
    await w.find('textarea').trigger('keydown', { key: 'Enter' })
    expect(w.emitted('submit')).toHaveLength(1)
  })
})
