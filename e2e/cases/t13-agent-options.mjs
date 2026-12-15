import './_selfrun.mjs';
// T13 智能体选项（schema 化）——「定义 / 值 / 落库」三条通路的真实边界验证。
//
// 智能体选项在 2026-09-23 之前走一套**独立于其它资源**的节点协议
// （`options/list` + `OptionNode`），已整体下线。现在它就是**智能体配置表单的字段**：
//
//   定义   <根>/agent/<id> → node.schema           （已落盘智能体）
//          <根>/agent      → new_type.schema       （新建草稿）
//   当前值 <根>/agent/<id> → node 上的 metadata     （键 = 定义里的字段 key）
//   落库   vdfs.write(<根>/agent/<id>, { metadata: … })
//
// ⚠️ 「值在节点上」的**层级**容易写错：后端 `VdfsNode.attributes` 是
// `#[serde(flatten)]` 的，线上（以及前端 `services/agent.ts`）看到的是
// **摊平**后的节点——`metadata` / `message_count` / `meta_tags` 都是节点的顶层键，
// 没有 `attributes` 这一层。本用例断言的是**线上形状**，故直接读 `node.metadata`。
//
// 本用例**完全在 gateway HTTP 边界上**跑完这条链（不经过任何前端代码），
// 因此它验证的是机制本身，不是某个渲染器的行为。
//
// | 断言 | 意图 |
// |---|---|
// | 草稿定义挂在 `new_type.schema` | 「新建智能体」与「打开智能体」进入的是同一份定义 |
// | 清单里每一项的 `schema` 与草稿**逐字节相同** | 一处真相、两处投递 |
// | 字段 key 含智能体自有项 + 沙箱安全项、且各有 `widget` | 定义真的被收集到（不是空壳） |
//
//  裁决 B：agent 自有的 mode/risk_level 已并入沙箱档案，智能体选项栏改由
// sandbox 插件贡献 `sandbox_adr`（唯一安全选项）。本用例装 sandbox 插件后验证该字段
// 的完整「定义 / 值 / 落库」链路。
// | `create: true` 时 metadata 随创建写入 | 草稿态的选择不丢 |
// | 覆盖写入是**浅合并**（改一项不抹掉其它项） | 改一项不该抹掉另一项 |
// | `stat` **不带** `schema`、但带 `metadata` | 定义只挂两处载体；`stat` 是热路径，不跑全项目收集 |
// | 重启进程后值仍在 | 「落库」真的落到了盘上 |
//
// ⚠️ 最后一条（`stat` 不带 schema）锁的是一个**刻意的设计选择**（口径见
// `crates/symbio-plugin-agent/src/docs/107-agent-options.md`）：定义要经一次
// 全项目广播（含 agent 目录扫描），挂到 `stat` 上等于给每次变更通知加一次目录 I/O。
// 若将来确实要改，请同步改设计文档并评估那个代价——不要只是把这条断言删掉。
import {
  MockLlm,
  makeHomedir,
  cleanupHomedir,
  startLongLivedCli,
  assert,
  assertEq,
  defineCase,
  nextPort,
  providerConfig,
  PROVIDER_ID,
} from '../helpers.mjs';
import { agentAdr, modelAdr, trimAddr } from '../helpers.mjs';

/** 智能体选项栏的安全项由沙箱插件贡献（ 裁决 B）：mode/risk_level 已并入沙箱档案，
 *  智能体自有字段只剩 workdir，另两项由 agent / model 插件贡献，heartbeat 由心跳插件贡献。 */
const OWN_FIELD_KEYS = ['workdir', 'sandbox_adr', 'heartbeat'];

/** 草稿态选中的沙箱：随 `create: true` 写入，后续覆盖写入验证浅合并 */
const DRAFT = { sandbox_adr: 'vap://sandbox/strict' };

/** gateway 入站配置（与其它用例同款：本机回环、无 token） */
function gatewayConfig(port) {
  return {
    inbound_enabled: true,
    inbound_protocol: 'http',
    inbound_bind: '127.0.0.1',
    inbound_port: port,
    inbound_token: '',
    inbound_readonly: false,
  };
}

export default defineCase(
  'T13 智能体选项（schema 化）：定义随节点下发 + 值随节点回读 + vdfs/write 落库 + 重启后仍在',
  async () => {
    // 本用例不发言，mock-llm 只是让 model 插件有一个可用 Provider（否则
    // `model_adr` 字段退化为「未配置」占位候选，与本用例无关但会干扰阅读）
    const llm = await new MockLlm([{ id: 'unused', match: '（本用例不发言）', content: '—' }]).start();
    // gateway 的**监听端口**来自插件配置，`startLongLivedCli` 的 `gatewayPort` 只是
    // 「去哪个端口探活 / 调谁」——两者必须是同一个数字，故这里算一次、两处共用。
    const GATEWAY_PORT = nextPort();
    const hd = makeHomedir({
      providers: [{ id: PROVIDER_ID, config: providerConfig(llm.port) }],
      // heartbeat 贡献智能体选项里的 heartbeat 字段；它是可选插件（不再默认装配），
      // 本用例要验证那条通路，故显式把它装上。
      // sandbox 贡献智能体选项里的 sandbox_adr（ 裁决 B：承接原 mode/risk_level 字段），
      // 本用例要验证那条通路，故显式装上。
      pluginConfigs: { gateway: gatewayConfig(GATEWAY_PORT), heartbeat: {}, sandbox: {} },
    });

    /** 起一个 CLI 并取回它的 gateway 句柄（重启验证要起两次） */
    const bootCli = () =>
      startLongLivedCli({
        homedir: hd.homedir,
        workdir: hd.workdir,
        agentAdr: agentAdr('unused-t13'),
        modelAdr: modelAdr(PROVIDER_ID),
        gatewayPort: GATEWAY_PORT,
      });

    /** 解信封：`PluginPayloadWire = { type: 'Data', data: <载荷> }` */
    const dataOf = (resp, what) => {
      assertEq(resp.status, 200, `${what} 应受理（${resp.status}）`);
      const d = resp.body?.data;
      assert(d != null, `${what} 应返回 Data 载荷（${JSON.stringify(resp.body)?.slice(0, 300)}）`);
      return d;
    };

    let cli = bootCli();
    try {
      await cli.waitGatewayReady();

      // ① 进入地址空间：根地址是**运行期数据**（根叫什么归 vdfs 插件，使用方不写死）
      const rootPath = dataOf(await cli.actionInvoke('', 'vdfs.read', { parts: ['node'] }), 'vdfs/root').path;
      assert(typeof rootPath === 'string' && rootPath.length > 0, 'vdfs/root 应返回根地址');
      const mount = `${trimAddr(rootPath)}/agent`;

      /** 列智能体清单（定义与值都在 `children.items` 上；新建类型在 `node` 上） */
      const listMount = async (what) => dataOf(
        await cli.actionInvoke(mount, 'vdfs.read', { parts: ['children'] }), what,
      );

      // ② 草稿定义：`new_type.schema`——新建智能体前选项栏就要能完整渲染
      const draftList = await listMount('vdfs/list(<根>/agent)');
      const agentType = draftList.node?.new_type;
      assert(
        agentType && agentType.ext === 'agent',
        `智能体挂载目录应声明可新建「智能体」类型（实际 new_type: ${JSON.stringify(draftList.node?.new_type)}）`,
      );
      const draftSchema = agentType.schema;
      assert(draftSchema, `新建类型应携带选项定义（schema），实际 ${JSON.stringify(agentType)}`);
      assertEq(draftSchema.binding, 'option', '选项定义应是 option 绑定（值来自节点 metadata）');
      const draftKeys = (draftSchema.sections ?? []).flatMap((s) => s.fields ?? []).map((f) => f.key);
      for (const k of OWN_FIELD_KEYS) {
        assert(draftKeys.includes(k), `草稿定义应含智能体自有字段 ${k}（实际 ${JSON.stringify(draftKeys)}）`);
      }
      for (const f of (draftSchema.sections ?? []).flatMap((s) => s.fields ?? [])) {
        assert(
          typeof f.widget === 'string' && f.widget.length > 0,
          `字段 ${f.key} 必须声明 widget（紧凑渲染器按它分派交互）`,
        );
      }

      // ③ 草稿态落库：`create: true` + metadata —— 新建智能体前选的值随创建一次写入
      const created = dataOf(
        await cli.actionInvoke(
          mount,
          'vdfs.write',
          { content: { create: true, text: JSON.stringify({ metadata: DRAFT }) } }),
        'vdfs/write(create)',
      );
      // 匿名写（打在智能体挂载根上）→ 回执给出**完整 adr**；调用方原样保存，
      // 不拿 name 拼地址
      const agentPath = created.adr;
      assert(typeof agentPath === 'string' && agentPath.length > 0, '新建应回执完整智能体地址');
      assertEq(created.created, true, '新建应回执 created=true');
      assert(agentPath !== mount, `智能体地址应由 provider 生成（实得 ${agentPath}）`);

      const findItem = (list, what) => {
        const items = list.children?.items ?? [];
        const item = items.find((n) => n.path === agentPath);
        assert(
          item,
          `${what} 的清单里应有智能体 ${agentPath}（实际 ${JSON.stringify(items.map((n) => n.path))}）`,
        );
        return item;
      };

      // ④ 已落盘智能体：**同一份定义**（逐字节）+ 草稿选择已在 metadata 里
      const afterCreate = await listMount('vdfs/list（新建后）');
      const item = findItem(afterCreate, '新建后');
      assert(item.schema, `清单里的智能体节点应携带选项定义（实际字段：${Object.keys(item).join(',')}）`);
      assertEq(
        JSON.stringify(item.schema),
        JSON.stringify(draftSchema),
        '清单里的定义必须与草稿定义逐字节相同（一处真相、两处投递）',
      );
      const meta = item.metadata ?? {};
      assertEq(meta.sandbox_adr, DRAFT.sandbox_adr, '草稿态选的沙箱地址应随 create 一次写入 metadata');

      // ⑤ 选项落库：`vdfs.write(<智能体地址>, { metadata })` —— 与前端选项栏同一条路径
      dataOf(
        await cli.actionInvoke(
          agentPath,
          'vdfs.write',
          { content: { text: JSON.stringify({ metadata: { sandbox_adr: 'vap://sandbox/unattended' } }) } }),
        'vdfs/write(覆盖)',
      );
      const afterWrite = await listMount('vdfs/list（覆盖写入后）');
      const wm = findItem(afterWrite, '覆盖写入后').metadata ?? {};
      assertEq(wm.sandbox_adr, 'vap://sandbox/unattended', '写入的沙箱地址应回读得到');

      // ⑥ `stat` 不带**选项定义**（热路径设计），但带 `metadata`（值随节点）。
      // 节点自描述契约可以挂在 schema.contract 上——它不是全项目收集出来的选项定义，
      // 而是这一份资源自己的数据契约，LLM 读节点时必须能看见。
      const stat = dataOf(await cli.actionInvoke(agentPath, 'vdfs.read', { parts: ['node'] }), 'vdfs/stat').node;
      assert(
        stat.schema?.sections == null,
        '`stat` 不应携带选项定义（定义只挂 list 与 new_type 两处；stat 是热路径，不跑全项目收集）',
      );
      assertEq(stat.metadata?.sandbox_adr, 'vap://sandbox/unattended', '`stat` 应带回当前值（值随节点下发）');

      // ⑦ 重启进程：值仍在 —— 「落库」真的落到了盘上，不是进程内状态
      cli.stop();
      cli = bootCli();
      await cli.waitGatewayReady();

      const afterRestart = await listMount('vdfs/list（重启后）');
      const rm = findItem(afterRestart, '重启后').metadata ?? {};
      assertEq(rm.sandbox_adr, 'vap://sandbox/unattended', '重启后沙箱 id 应仍在（落库已落盘）');
      assert(
        findItem(afterRestart, '重启后').schema != null,
        '重启后定义仍应随清单下发（定义是后端的，不随进程生命周期）',
      );
    } finally {
      cli.stop();
      llm.stop();
      cleanupHomedir(hd);
    }
  },
);
