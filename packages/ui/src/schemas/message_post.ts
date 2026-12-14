// Corresponding Backend: crates/symbio-platform/src/contract/message_post.rs

/**
 * 投递动作 `message.post` 的**前端契约副本**。
 *
 * 与后端 `contract/message_post.rs` 一对一：动作名、请求字段、回执字段都在那里
 * 定义，这里是它的手写镜像（`protocol-mirror-audit` 的 A 组逐字比对常量、D 组
 * 比对字段）。两侧因此只有一个名字：动作叫 `message.post`，不叫「发送」也不叫
 * 「发言」——那些是界面动词，不是协议词。
 *
 * **一个信封、两个容器**：地址决定容器，容器决定字段含义。房间（`<根>/chat/<id>`）
 * 收 `mentions` / `quote`，消息 id 由 `seq` 分配；智能体（`<根>/agent/<id>`）收
 * `id` 作对账键，没有顺序锚。两个容器专属类型因此是**窄化**而不是复制——字段
 * 仍只有一份声明，填错容器在编译期就不可表达。
 */

/** 动作：把一条消息交给一个容器（后端 `message_post::ACTION_KEY`）。 */
export const MESSAGE_POST = 'message.post'

/** 随消息上传的一张图片（后端 `ImageUpload`）。 */
export interface ImageUpload {
  mime: string
  /** 不含 `data:` 前缀的标准 base64。 */
  b64: string
  name?: string
}

/**
 * 一条待投递的消息（后端 `Request`）。
 *
 * 与后端**只差 `author_adr`**：那是宿主的字段（线上入口从 ctx 注入），界面没有
 * 资格声明「我是谁」，所以镜像里干脆没有这一项——写不出来的字段不需要守。时间戳、
 * 角色与状态同样由收件容器铸。控制面声明（workdir / 来源主体 / 触发）走 ctx，
 * 不进载荷：放进载荷等于给运行参数开第二条来源。
 */
export interface MessagePostRequest {
  /** 正文。纯文本：不承载节点 JSON。 */
  text?: string
  /** 上传的图片字节。房间落成附件；智能体转成 `image_url` 分片。 */
  images?: ImageUpload[]
  /** 唤醒名单（= 提及）。**只在房间地址上合法**。 */
  mentions?: string[]
  /** 引用目标消息 id。**只在房间地址上合法**。 */
  quote?: string
  /** 调用方的对账键。**只在智能体地址上合法**。 */
  id?: string
}

/**
 * 房间容器的请求：**没有 `id`**。
 *
 * 房间消息的身份由 `seq` 按顺序分配，客户端 id 没有落点——后端收到 `id` 会
 * 报错。这里让它在编译期就写不出来，而不是等到运行时吃一个 `deny_unknown_fields`。
 */
export type RoomPostRequest = MessagePostRequest & { id?: never }

/**
 * 智能体容器的请求：**没有房间字段**。
 *
 * `mentions` / `quote` 落在智能体地址上不是「被忽略」，而是容器搞错了（后端报错）。
 * 这两个 `never` 是给**变量**用的：直接写字面量时 TS 本来就不收多余字段，但从
 * `MessagePostRequest` 传进来的值只有 `never` 能挡住。
 */
export type AgentPostRequest = MessagePostRequest & {
  mentions?: never
  quote?: never
}

/**
 * 投递回执（后端 `Response`）。
 *
 * `id` 是消息自己的地址末段（房间消息 id / 收件箱条目 id）；`seq` 是房间内的
 * 唯一顺序锚，智能体没有顺序锚故缺席。
 */
export interface MessagePostResponse {
  id: string
  seq?: number
}
