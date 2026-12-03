//! codebase_search.rs 单元测试
//!
//! 对应源文件: `codebase_search.rs`
//!
//! 重点在两件容易"看起来对、实际错"的事：
//!
//! 1. **增量判据**——什么情况下复用旧块、什么情况下必须重嵌。这里直接用构造出来的
//!    [`ScannedFile`]（指纹由测试指定）驱动 [`refresh_index`]，不依赖真实存储后端的
//!    `updated_at` 粒度：两次写盘可能落在同一个时间刻度里，用真实时间写的测试会
//!    **偶尔**通过，那种测试比没有更糟。
//! 2. **二进制格式的读回**——索引是纯派生数据，读坏了正确的行为是"丢弃重建"，
//!    而不是 panic 或读出错位的垃圾向量。

use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use symbio_plugin_api::{PluginInvokeRequest, PluginSimpleRequest};

/// 把临时目录绑成工作区作用域插件（索引缓存只认相对地址）。
fn provider_in(dir: &std::path::Path) -> Arc<dyn Plugin> {
    Arc::new(symbio_providers::ScopeDirVdfs::at(dir.to_path_buf()))
}

fn vctx() -> Arc<dyn PluginInvokeRequest> {
    Arc::new(PluginSimpleRequest::new(None, None))
}

fn index_file_in(dir: &std::path::Path) -> PathBuf {
    dir.join(INDEX_REL_PATH)
}

/// 计数 + 确定性输出的嵌入桩：不跑真模型，但调用次数可断言
struct CountingEmbed {
    calls: AtomicUsize,
}

impl CountingEmbed {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn as_service(self: &Arc<Self>) -> Arc<dyn EmbeddingService> {
        Arc::clone(self) as Arc<dyn EmbeddingService>
    }
}

#[async_trait]
impl EmbeddingService for CountingEmbed {
    async fn embed(&self, text: &str) -> Option<Vec<f32>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        // 内容决定向量：复用错了会在这里露出来
        Some(vec![text.len() as f32, text.lines().count() as f32, 1.0])
    }
}

fn fp(updated_at: i64, size: u64) -> Fingerprint {
    Fingerprint { updated_at, size }
}

/// 在 `dir` 下写一个文件，并返回一个指纹由调用方指定的 [`ScannedFile`]
async fn scanned(dir: &Path, name: &str, content: &str, fingerprint: Fingerprint) -> ScannedFile {
    tokio::fs::write(dir.join(name), content)
        .await
        .expect("写测试文件");
    ScannedFile {
        rel: name.to_string(),
        fingerprint,
    }
}

/// 测试侧包装：把 provider / ctx 的装配收在测试文件里，业务代码不留接缝。
async fn refresh(
    scanned: &[ScannedFile],
    previous: Option<&CodeIndex>,
    dir: &Path,
    embed: &Arc<dyn EmbeddingService>,
) -> Option<(CodeIndex, IndexStats)> {
    let provider = provider_in(dir);
    let ctx = vctx();
    refresh_index(scanned, previous, &provider, &ctx, embed).await
}

/// 测试侧包装：经作用域插件嵌入单个相对地址的文件。
async fn embed_in(dir: &Path, rel: &str, embed: &Arc<dyn EmbeddingService>) -> Vec<Chunk> {
    let provider = provider_in(dir);
    let ctx = vctx();
    embed_file(&provider, &ctx, rel, embed).await
}

// ==================== 增量判据 ====================

/// 文件集与指纹都没变 ⇒ 一个块都不重嵌（"零嵌入"快路径）
#[tokio::test]
async fn unchanged_scan_reuses_every_chunk_and_embeds_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let embed = CountingEmbed::new();

    let first = vec![
        scanned(dir.path(), "a.rs", "fn a() {}\n", fp(100, 10)).await,
        scanned(dir.path(), "b.rs", "fn b() {}\n", fp(100, 10)).await,
    ];
    let (idx1, s1) = refresh(&first, None, dir.path(), &embed.as_service())
        .await
        .unwrap();
    assert_eq!(s1.embedded_files, 2);
    assert_eq!(s1.reused_files, 0);
    assert!(idx1.matches_scan(&first), "刚建出来的索引必须与扫描一致");

    let before = embed.calls();
    let (idx2, s2) = refresh(&first, Some(&idx1), dir.path(), &embed.as_service())
        .await
        .unwrap();
    assert_eq!(embed.calls() - before, 0, "指纹未变却跑了嵌入");
    assert_eq!(s2.embedded_files, 0);
    assert_eq!(s2.reused_files, 2);
    assert_eq!(s2.chunks, s1.chunks);
    assert!(idx2.matches_scan(&first));
}

/// 只有指纹变了的那个文件重嵌，其余复用
#[tokio::test]
async fn only_the_changed_file_is_re_embedded() {
    let dir = tempfile::tempdir().unwrap();
    let embed = CountingEmbed::new();

    let old = vec![
        scanned(dir.path(), "a.rs", "fn a() {}\n", fp(100, 10)).await,
        scanned(dir.path(), "b.rs", "fn b() {}\n", fp(100, 10)).await,
        scanned(dir.path(), "c.rs", "fn c() {}\n", fp(100, 10)).await,
    ];
    let (idx1, _) = refresh(&old, None, dir.path(), &embed.as_service())
        .await
        .unwrap();
    let a_chunks_before = idx1.files[0].chunks[0].text.clone();

    // 只改 b 的指纹与内容
    let new = vec![
        scanned(dir.path(), "a.rs", "fn a() {}\n", fp(100, 10)).await,
        scanned(dir.path(), "b.rs", "fn b() { /* 改了 */ }\n", fp(200, 30)).await,
        scanned(dir.path(), "c.rs", "fn c() {}\n", fp(100, 10)).await,
    ];
    let before = embed.calls();
    let (idx2, s) = refresh(&new, Some(&idx1), dir.path(), &embed.as_service())
        .await
        .unwrap();

    assert_eq!(s.embedded_files, 1, "只应重嵌 b");
    assert_eq!(s.reused_files, 2);
    assert_eq!(embed.calls() - before, 1);
    // a 的块是原样搬过来的（文本一致即证）
    assert_eq!(idx2.files[0].chunks[0].text, a_chunks_before);
    assert!(idx2.files[1].chunks[0].text.contains("改了"));
}

/// 已删除的文件整条丢掉，不留残影
#[tokio::test]
async fn deleted_file_is_dropped_from_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let embed = CountingEmbed::new();

    let old = vec![
        scanned(dir.path(), "a.rs", "fn a() {}\n", fp(100, 10)).await,
        scanned(dir.path(), "gone.rs", "fn gone() {}\n", fp(100, 15)).await,
    ];
    let (idx1, _) = refresh(&old, None, dir.path(), &embed.as_service())
        .await
        .unwrap();
    assert_eq!(idx1.files.len(), 2);

    // gone.rs 从磁盘上消失（扫描结果里不再有它）
    tokio::fs::remove_file(dir.path().join("gone.rs"))
        .await
        .unwrap();
    let new = vec![scanned(dir.path(), "a.rs", "fn a() {}\n", fp(100, 10)).await];

    let before = embed.calls();
    let (idx2, s) = refresh(&new, Some(&idx1), dir.path(), &embed.as_service())
        .await
        .unwrap();

    assert_eq!(idx2.files.len(), 1);
    assert_eq!(idx2.files[0].rel, "a.rs");
    assert_eq!(s.embedded_files, 0, "删除文件不该触发任何嵌入");
    assert_eq!(embed.calls() - before, 0);
}

/// 新增文件只嵌它自己
#[tokio::test]
async fn new_file_is_embedded_alone() {
    let dir = tempfile::tempdir().unwrap();
    let embed = CountingEmbed::new();

    let old = vec![scanned(dir.path(), "a.rs", "fn a() {}\n", fp(100, 10)).await];
    let (idx1, _) = refresh(&old, None, dir.path(), &embed.as_service())
        .await
        .unwrap();

    let new = vec![
        scanned(dir.path(), "a.rs", "fn a() {}\n", fp(100, 10)).await,
        scanned(dir.path(), "b.rs", "fn b() {}\n", fp(300, 10)).await,
    ];
    let before = embed.calls();
    let (idx2, s) = refresh(&new, Some(&idx1), dir.path(), &embed.as_service())
        .await
        .unwrap();

    assert_eq!(s.embedded_files, 1);
    assert_eq!(s.reused_files, 1);
    assert_eq!(embed.calls() - before, 1);
    assert_eq!(idx2.files.len(), 2);
}

/// `rebuild`（`previous = None`）时全量重嵌，一个都不复用
#[tokio::test]
async fn full_rebuild_ignores_previous_entirely() {
    let dir = tempfile::tempdir().unwrap();
    let embed = CountingEmbed::new();

    let scan = vec![
        scanned(dir.path(), "a.rs", "fn a() {}\n", fp(100, 10)).await,
        scanned(dir.path(), "b.rs", "fn b() {}\n", fp(100, 10)).await,
    ];
    let (idx1, _) = refresh(&scan, None, dir.path(), &embed.as_service())
        .await
        .unwrap();

    let before = embed.calls();
    let (_, s) = refresh(&scan, None, dir.path(), &embed.as_service())
        .await
        .unwrap();
    assert_eq!(s.embedded_files, 2, "previous=None 必须全量重嵌");
    assert_eq!(s.reused_files, 0);
    assert!(embed.calls() - before >= 2);
    // 顺带确认 idx1 没被用上（只是避免 unused 警告）
    assert_eq!(idx1.files.len(), 2);
}

// ==================== 二进制格式 ====================

fn sample_index() -> CodeIndex {
    CodeIndex {
        files: vec![
            IndexedFile {
                rel: "src/中文 路径.rs".to_string(), // 非 ASCII 路径要走 UTF-8 字节长度
                fingerprint: fp(1_700_000_000, 12345),
                chunks: vec![
                    Chunk {
                        start_line: 1,
                        end_line: 40,
                        text: "fn a() {}\n".repeat(3),
                        norm: vec![0.5, -0.25, 0.125],
                    },
                    Chunk {
                        start_line: 21,
                        end_line: 60,
                        text: String::new(),
                        norm: vec![1.0],
                    },
                ],
            },
            IndexedFile {
                rel: "b.rs".to_string(),
                fingerprint: fp(0, 0),
                chunks: Vec::new(),
            },
        ],
    }
}

/// 编码 → 解码必须逐字段还原（含非 ASCII 路径、空文本、空块列表）
#[test]
fn encode_decode_roundtrip_is_lossless() {
    let idx = sample_index();
    let bytes = encode_index(&idx);
    let back = decode_index(&bytes).expect("应能解回");

    assert_eq!(back.files.len(), 2);
    assert_eq!(back.files[0].rel, "src/中文 路径.rs");
    assert_eq!(back.files[0].fingerprint, fp(1_700_000_000, 12345));
    assert_eq!(back.files[0].chunks.len(), 2);
    assert_eq!(back.files[0].chunks[0].start_line, 1);
    assert_eq!(back.files[0].chunks[0].end_line, 40);
    assert_eq!(back.files[0].chunks[0].text, "fn a() {}\n".repeat(3));
    assert_eq!(back.files[0].chunks[0].norm, vec![0.5, -0.25, 0.125]);
    assert_eq!(back.files[0].chunks[1].text, "");
    assert_eq!(back.files[1].chunks.len(), 0);
    assert_eq!(back.files[1].fingerprint, fp(0, 0));

    // 再编一次应得到完全相同的字节（编码只取决于内容，不取决于内存布局）
    assert_eq!(encode_index(&back), bytes);
}

/// 魔数不符 ⇒ 丢弃（而不是继续按新格式解）
#[test]
fn decode_rejects_wrong_magic() {
    let mut bytes = encode_index(&sample_index());
    bytes[0] = b'X';
    assert!(decode_index(&bytes).is_none());
}

/// 版本不符 ⇒ 丢弃重建。这条是防"字段增删后按旧布局读出错位垃圾"的唯一屏障。
#[test]
fn decode_rejects_version_mismatch() {
    let mut bytes = encode_index(&sample_index());
    // 版本在 magic 之后，小端 u32
    bytes[8] = (INDEX_FORMAT_VERSION + 1) as u8;
    assert!(decode_index(&bytes).is_none());
}

/// 截断的索引不能 panic，只能返回 None
#[test]
fn decode_rejects_truncated_input_without_panicking() {
    let bytes = encode_index(&sample_index());
    for cut in [0, 1, 7, 8, 11, 12, 20, bytes.len() / 2, bytes.len() - 1] {
        assert!(
            decode_index(&bytes[..cut]).is_none(),
            "截到 {cut} 字节应返回 None"
        );
    }
    // 完整的不该被误判
    assert!(decode_index(&bytes).is_some());
}

/// 长度字段被改成天文数字（损坏 / 恶意）也不能 panic、不能巨额分配
#[test]
fn decode_rejects_absurd_length_prefix() {
    let mut bytes = encode_index(&sample_index());
    // file_count 在 magic(8) + version(4) 之后
    bytes[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode_index(&bytes).is_none());
}

// ==================== 落盘与读回 ====================

/// 落盘 → 读回，内容一致；索引是纯派生数据，provider 直写即可，不留 `.tmp` 残骸
#[tokio::test]
async fn index_round_trips_through_disk() {
    let dir = tempfile::tempdir().unwrap();
    let provider = provider_in(dir.path());
    let ctx = vctx();
    let idx = sample_index();

    save_to_disk(&provider, &ctx, &idx).await.expect("落盘");
    let path = index_file_in(dir.path());
    assert!(path.exists(), "索引文件应存在于 {}", path.display());

    let back = load_from_disk(&provider, &ctx).await.expect("读回");
    assert_eq!(back.files.len(), 2);
    assert_eq!(back.files[0].chunks[0].norm, vec![0.5, -0.25, 0.125]);

    assert!(
        !path.with_extension("bin.tmp").exists(),
        "rename 之后不该留下临时文件"
    );
}

/// 索引文件不存在 ⇒ None（不是错误，只是"还没有索引"）
#[tokio::test]
async fn missing_index_file_is_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let provider = provider_in(dir.path());
    let ctx = vctx();
    assert!(load_from_disk(&provider, &ctx).await.is_none());
}

/// 磁盘上的索引损坏 ⇒ None，让上层重建
#[tokio::test]
async fn corrupt_index_file_loads_as_none() {
    let dir = tempfile::tempdir().unwrap();
    let provider = provider_in(dir.path());
    let ctx = vctx();
    let path = index_file_in(dir.path());
    tokio::fs::create_dir_all(path.parent().unwrap())
        .await
        .unwrap();
    tokio::fs::write(&path, b"not an index at all")
        .await
        .unwrap();
    assert!(load_from_disk(&provider, &ctx).await.is_none());
}

/// 落盘路径必须是**工作区内**的 `.symbio/cache/`——这是"工作区级数据落在工作区里"
/// 那条约定，也是"索引不会把自己索引进去"（`.symbio` 是隐藏目录，会被 VDFS 遍历跳过）的前提
#[test]
fn index_lives_under_the_workspace_dot_symbio() {
    //：落位约定收在常量里——常量既是 provider 的相对地址，也是工作区内的路径。
    assert!(INDEX_REL_PATH.starts_with(".symbio/cache/"));
    assert!(INDEX_REL_PATH.ends_with(".bin"));
    // `.bin` 不在 SOURCE_EXTS 里 —— 第二重保险
    assert!(!SOURCE_EXTS.contains(&"bin"));
}

/// 从盘上读来的索引**必须进进程内缓存**。
///
/// 否则每次调用都会 cache-miss → 重读并解码整个索引文件（本仓 25 MB），
/// 一个不报错、只让每次检索都慢一截的漏洞。
///
/// 判据：把盘上的索引删掉之后再调一次——若快路径没进缓存，这次会 cache-miss 且
/// 读不到盘，于是退化成全量重建（`embedded_files > 0`）；进了缓存则零嵌入。
#[tokio::test]
async fn disk_loaded_index_is_cached_for_subsequent_calls() {
    let dir = tempfile::tempdir().unwrap();
    let provider = provider_in(dir.path());
    let ctx = vctx();
    let embed = CountingEmbed::new();
    let key = dir.path().to_string_lossy().to_string();

    tokio::fs::write(
        dir.path().join("a.rs"),
        "fn a() {}
",
    )
    .await
    .unwrap();

    // 建一次（rebuild 绕过任何既有状态），落盘 + 进缓存
    let (built, s1) = get_index(&key, &provider, &ctx, true, &embed.as_service())
        .await
        .expect("首次构建");
    let chunks = built.chunk_count();
    assert_eq!(s1.embedded_files, 1);
    assert!(index_file_in(dir.path()).exists(), "应已落盘");

    // 模拟"进程重启"：清掉进程内缓存，只留盘上的索引
    cache().lock().await.remove(&key);

    let before = embed.calls();
    let (from_disk, s2) = get_index(&key, &provider, &ctx, false, &embed.as_service())
        .await
        .expect("读盘");
    assert_eq!(s2.embedded_files, 0, "指纹未变，不该重嵌");
    assert_eq!(from_disk.chunk_count(), chunks);
    assert_eq!(embed.calls() - before, 0);

    // 关键一步：把盘上的索引删掉。此时若上一次没进缓存，就会 cache-miss + 无盘可读
    // → 全量重建。这正是要防的那条路径。
    tokio::fs::remove_file(index_file_in(dir.path()))
        .await
        .unwrap();

    let before = embed.calls();
    let (again, s3) = get_index(&key, &provider, &ctx, false, &embed.as_service())
        .await
        .expect("第三次");
    assert_eq!(
        s3.embedded_files, 0,
        "盘上索引已删，却仍在重嵌 ⇒ 上次读盘的结果没进进程内缓存"
    );
    assert_eq!(embed.calls() - before, 0);
    assert_eq!(again.chunk_count(), chunks);
}

// ==================== 生成物闸门 ====================

/// 生成物不进索引：锁文件 / 压缩产物按名字挡掉
#[test]
fn generated_files_are_not_indexed() {
    assert!(!is_source_file(Path::new("apps/desktop/package-lock.json")));
    assert!(!is_source_file(Path::new("symbio/Cargo.lock")));
    assert!(!is_source_file(Path::new("a/yarn.lock")));
    assert!(!is_source_file(Path::new("dist/app.min.js")));
    assert!(!is_source_file(Path::new("dist/app.min.css")));
    assert!(!is_source_file(Path::new("a/b.exe"))); // 不在扩展名白名单

    // 正常文件不受影响 —— 别把闸门开成"只留 .rs"
    assert!(is_source_file(Path::new(
        "crates/symbio-plugin-local/src/lib.rs"
    )));
    assert!(is_source_file(Path::new(
        "packages/ui/src/stores/agents.ts"
    )));
    // doc-link-allow D-010: 下一行是这条测试的史实叙述（已删除文件），不是入链
    // 这里原本拿一份文档当「.md 也是源文件」的例子；仓库已不维护变更日志
    // （变更历史即 `git log`）且该文件已删除，换成仍在的文档，避免留一个指向
    // 不存在文件的例子。
    assert!(is_source_file(Path::new("docs/DECISIONS.md")));
    assert!(is_source_file(Path::new("apps/desktop/package.json"))); // 非 lock 的 json 仍要
    assert!(is_source_file(Path::new("examples/x.yaml")));
}

/// 超长文件（生成物）不产生任何块，也不跑嵌入
#[tokio::test]
async fn overlong_file_produces_no_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let embed = CountingEmbed::new();

    let over = "x\n".repeat(MAX_INDEXED_LINES + 1);
    tokio::fs::write(dir.path().join("vocab.json"), &over)
        .await
        .unwrap();
    let chunks = embed_in(dir.path(), "vocab.json", &embed.as_service()).await;
    assert!(chunks.is_empty(), "超长文件不该产出块");
    assert_eq!(embed.calls(), 0, "不该为超长文件跑任何嵌入");

    // 恰好在上限内照常索引（阈值是 `>` 而不是 `>=`）
    let ok = "x\n".repeat(MAX_INDEXED_LINES);
    tokio::fs::write(dir.path().join("ok.json"), &ok)
        .await
        .unwrap();
    let chunks = embed_in(dir.path(), "ok.json", &embed.as_service()).await;
    assert!(!chunks.is_empty(), "上限内的文件应照常索引");
}

// ==================== 降级要说得出来 ====================
//
// `keyword_search` 是语义检索不可用时的降级路径。此前查询不是合法正则时直接
// 返回空——与「真的没搜到」同形。判据：非法正则 ⇒ 按字面量重试并带说明；
// 合法正则 ⇒ 没有说明；合法正则但无命中 ⇒ 也没有说明（这才是「没搜到」）。

/// 每个用例一份独立目录：两个用例共用固定路径时，后起的 `remove_dir_all` +
/// `create_dir_all` 会把前者正在检索的样例文件删掉（并行执行 ⇒ 偶发「搜不到」）。
fn t199_dir() -> std::path::PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("symbio-test/t199-keyword-{n}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建临时目录");
    std::fs::write(
        dir.join("sample.rs"),
        "fn target() {\n    let x = (1 + 2);\n}\n",
    )
    .expect("写样例源码");
    dir
}

#[tokio::test]
async fn invalid_regex_falls_back_to_literal_with_a_notice() {
    let dir = t199_dir();
    let provider = provider_in(&dir);
    let ctx = vctx();
    let (hits, notice) = keyword_search(&provider, &ctx, "(", 10).await;

    let notice = notice.expect("查询非法必须带说明（不许与「没搜到」同形）");
    assert!(
        notice.contains("字面量"),
        "说明要交代已按字面量匹配（实际: {notice}）"
    );
    assert!(!hits.is_empty(), "字面量 `(` 在样例里存在，回退后仍应搜到");

    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn valid_regex_and_empty_result_carry_no_notice() {
    let dir = t199_dir();
    let provider = provider_in(&dir);
    let ctx = vctx();
    let (hits, notice) = keyword_search(&provider, &ctx, "target", 10).await;
    assert!(!hits.is_empty());
    assert!(notice.is_none(), "合法查询不得伪造降级说明");

    let (empty, notice) = keyword_search(&provider, &ctx, "no_such_symbol_anywhere", 10).await;
    assert!(empty.is_empty());
    assert!(
        notice.is_none(),
        "「真的没搜到」既不是非法查询也不是降级，不许带说明"
    );

    std::fs::remove_dir_all(&dir).ok();
}

// ==================== 排序口径====================

/// 构造一个只有一个块的文件用于平手测试
fn tied_chunk(start_line: usize) -> Chunk {
    Chunk {
        start_line,
        end_line: start_line + 1,
        text: format!("line {start_line}"),
        norm: vec![1.0, 0.0, 0.0],
    }
}

fn tied_index(files: &[(&str, &[usize])]) -> CodeIndex {
    CodeIndex {
        files: files
            .iter()
            .map(|(rel, lines)| IndexedFile {
                rel: (*rel).to_string(),
                fingerprint: fp(0, 1),
                chunks: lines.iter().copied().map(tied_chunk).collect(),
            })
            .collect(),
    }
}

/// 分数平手 ⇒ 按（相对路径，起始行）升序：同一份内容、不同的存放顺序给出同一份 top-k
///
/// 判据的两侧都钉：只写「顺序稳定」的话，一次把 `sort_by` 改成不比较任何次级键
/// 也能过（测试自身的顺序恰好就是期望顺序）。这里故意用两份**存放顺序相反**的索引，
/// 让「缺次级键」这一支必然失败。
#[tokio::test]
async fn tied_chunks_are_ordered_by_a_stable_secondary_key() {
    let embed = CountingEmbed::new();
    let svc = embed.as_service();
    let keys = |v: &[Value]| -> Vec<(String, usize)> {
        v.iter()
            .map(|r| {
                (
                    r["file"].as_str().unwrap().to_string(),
                    r["start_line"].as_u64().unwrap() as usize,
                )
            })
            .collect()
    };

    let forward = semantic_search(
        &tied_index(&[("a.rs", &[10, 20]), ("b.rs", &[5])]),
        "query",
        &svc,
        8,
    )
    .await;
    let reversed = semantic_search(
        &tied_index(&[("b.rs", &[5]), ("a.rs", &[20, 10])]),
        "query",
        &svc,
        8,
    )
    .await;

    assert_eq!(
        keys(&forward),
        keys(&reversed),
        "平手块的先后不该取决于索引的存放顺序（增量重建的历史）"
    );
    assert_eq!(
        keys(&forward),
        vec![
            ("a.rs".to_string(), 10),
            ("a.rs".to_string(), 20),
            ("b.rs".to_string(), 5)
        ],
        "全序 = 分数降序之后还有稳定次级键，截断才有意义"
    );
}
