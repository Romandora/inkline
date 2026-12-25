# Milestone 2 对抗审查报告（Red-Team Audit）

- **审查对象**：Milestone 2（`crates/inkline-store` + `crates/inkline-ops`）
- **初审结论（Round 1）**：BLOCKED（3 P0 + 4 P1 + 3 P2）
- **复审结论（Round 2）**：**CONDITIONAL PASS（原 10 项 M2-01 ~ M2-10 全部清零，0 P0；Wave 2 审计新检出 1 处 1 行 P1 回归 `M2-11`，可随 M3 首步顺手修复并在 M3 审查时一并复验）**
- **复审自动化验证**：
  - 既有门禁：`cargo test --workspace`（97 passed / 0 failed：core 58 + ops 30 + store 9）、`cargo clippy --workspace --all-targets -- -D warnings`（0 warnings）、`cargo fmt --all -- --check`（clean）。
  - 独立红队实测：Wave 1（原 10 项）+ Wave 2（3 项新增对抗）共 13 个用例，**12/13 通过，1 项新回归 `M2-11` 实测复现**。

---

## 1. 亮点与合规肯定

- **依赖隔离与静态红线持续保持高水准**：Workspace DAG 严格合规（`inkline-ops` 不直接依赖 `rusqlite`，仅通过 `inkline-store` 交互；`inkline-core` 的 `testutil` 严格限定在 feature/test 编译）；生产代码 **0 处 `unwrap()` / `expect()` / `panic!()` / `unsafe` / `#[allow(...)]`**。
- **多项高难防线一次性达标**：
  - `book_ids_with_prefix` 使用 `substr(book_id, 1, ?1) = ?2` 而非 `LIKE`，天然免疫 `%`/`_` 通配符注入；
  - `find_matches` 主动处理了土耳其语 `İ → i\u{0307}` 等多字符大小写折叠偏移映射，CJK / 4 字节 Emoji / FTS5 特殊符号（`"`, `*`, `OR`, `NEAR`, `%`, `_`）检索与 snippet 高亮偏移完全精确；
  - `save_progress` 严格拦截 `NaN` / `±Infinity` / 越界 `scroll_ratio`；`remove_book` 即时驱逐 LRU 缓存并级联清理数据库，绝不触碰原文件。

---

## 2. 发现清单（均已实测复现）

| 编号 | 级别 | 攻击面 | 文件与行号 | 漏洞 / 缺陷描述 | 复现输入与实测结果 | 修复建议 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **M2-01** | **P0** | B（XSS 绕过） | `crates/inkline-ops/src/assets.rs#L22-L31`, `#L80-L99` | **`assets::read_asset` MIME 大小写敏感，净化器可被 1 行 OPF 声明完全绕过**：`markup_of` 使用大小写敏感的 `.contains("svg" / "html" / "css")`，且优先采信不可信 OPF `media-type`。OPF 声明 `IMAGE/SVG+XML` / `TEXT/HTML` / `TEXT/CSS` 时落入 `Markup::Other`，**跳过净化器**直接下发 `<script>` 与外链追踪 CSS（浏览器按 RFC 9110 大小写不敏感正常执行）。 | 实测 `evil.svg`（`IMAGE/SVG+XML`）、`evil.xhtml`（`TEXT/HTML`）、`evil.css`（`TEXT/CSS`）全部绕过净化，原样输出 `<script>alert(1)</script>`。 | 对声明 `media_type` 与扩展名推导类型统一做 ASCII 小写匹配；**只要声明类型或文件扩展名任一命中 HTML / SVG / CSS 即强制走对应净化器**。 |
| **M2-02** | **P0** | B（主动脚本 / 头注入） | `crates/inkline-ops/src/assets.rs#L80-L103` | **原样透传不可信 OPF `media-type`（可执行 JS/XML 及非法 MIME 风险）**：`Markup::Other => (media_type.to_owned(), data)` 允许 EPUB 声明 `text/javascript`、`application/xml`（内嵌 `<svg xmlns="..."><script>`）并原样作为浏览器可执行 MIME 下发；且未过滤不可信声明中的非法字符/参数。 | 实测 `evil.js` 原样返回 `mime_type = "text/javascript"` + `alert(1)`；`evil.xml` 原样返回 `application/xml` + 未净化 `<script>`。 | 非 HTML/SVG/CSS 资源改为**严格静态 MIME 白名单**（安全位图、字体、音视频、`text/plain`、`application/json`），其余（含 `javascript`/`xml`/含控制字符或未知声明）一律降级为 `application/octet-stream`。 |
| **M2-03** | **P0** | D（并发锁死） | `crates/inkline-store/src/schema.rs#L18-L57` | **`busy_timeout` 设置晚于 `PRAGMA journal_mode = WAL`，且迁移使用 `DEFERRED` 事务**：并发打开同一库（如 GUI + CLI/MCP 同时冷启动）时，WAL 切换拿锁时 `busy_timeout = 0`；且 `migrate` 在事务外读 `user_version` 后起 `DEFERRED` 事务升级写锁，直接触发 `SQLITE_BUSY`。 | 12 线程并发调用 `InklineApp::open_at(same_dir)`，**第 1 轮即失败**：`cannot switch the database to WAL journaling: database is locked`。 | `configure()` 中**第一时间设置 `busy_timeout(5000ms)`** 再切 WAL；`migrate()` 改用 `TransactionBehavior::Immediate` 并在事务内复查 `user_version`。 |
| **M2-04** | **P1** | C（锚点破坏） | `crates/inkline-ops/src/app.rs#L411-L412`, `#L766-L768` | **`quote_prefix` 截断取了开头 32 字而非紧贴引文的末尾 32 字**：超过 32 字的前文被 `take_chars` 截掉了紧邻高亮文本的尾部字符，导致 M4 双锚点重锚（最长公共后缀匹配）失效。 | 传入 40 字符 `"...TAIL"`，实测落库为前 32 字符，紧邻引文的 `"TAIL"` 被截断丢失。 | `quote_prefix` 改为保留末尾 32 个 Unicode 标量（`take_last_chars`）；`quote_suffix` 保持取开头 32 字。 |
| **M2-05** | **P1** | A（M1-07 回归） | `crates/inkline-ops/src/app.rs#L229-L234`, `assets.rs#L77` | **`read_book_cover` 对已归一化 `cover_href` 二次调用 `normalize_epub_path`**：封面路径如 `OEBPS/images/cover#1.jpg`（OPF 为 `cover%231.jpg`）在 `assets::read_asset` 中被再次按 `#` 截断或二次解码，导致合法封面打不开。 | 实测 `OEBPS/images/cover#1.jpg` 调用 `read_book_cover` 报 `zip entry not found: OEBPS/images/cover`。 | 拆出 `read_canonical_asset` 供 `read_book_cover` 等已归一化内部路径直调（不二次解码/不切 `#`）；`read_asset` 专供外部 URL 路径做单次归一化。 |
| **M2-06** | **P1** | F（功能缺陷） | `crates/inkline-ops/src/app.rs#L450-L461` | **未建全文索引时 `export_annotations_markdown` 丢失章节 TOC 标题**：仅查 `store.chapter_titles()`，惰性未建索引的书籍导出笔记全部退化为 `## Chapter 1`。 | 未调 `ensure_indexed` 时导出 TOC 标题为「存储与检索」的批注，实测输出 `## Chapter 1`。 | 先取 `store.chapter_titles()`，缺失项若归档可读则从 `archive.package().spine` 补全标题，最后再回退 `Chapter N`。 |
| **M2-07** | **P1** | C（搜索不一致） | `crates/inkline-store/src/search.rs#L36-L41`, `#L105-L110` | **`<3` 字短词回退搜索在非 ASCII 字母上大小写敏感**：`SCAN_SQL` 依赖 SQLite 仅支持 ASCII 的 `lower()`，导致同一本书 3 字 FTS5 搜得到（`écl` → `Éclair`），但 1–2 字搜不到（`üb` → `Übung` 漏检）。 | 正文 `"Éclair and Übung"`，实测 `search_book("écl")` 命中 1 条，但 `search_book("üb")` 返回 0 条。 | 当 `<3` 字查询包含非 ASCII 字母时，跳过 SQLite ASCII `lower()` 预过滤（按 `book_id` 取章节文本交 Rust 侧 `find_matches` 统一 `fold()` 匹配）；纯 ASCII / CJK 继续走快速 SQL 过滤。 |
| **M2-08** | **P2** | F（搜索误命中） | `crates/inkline-store/src/books.rs#L169` | **`list_books` 裸搜 `authors_json` 原始 JSON 串，会误命中 `[`、`]`、`"` 等 JSON 语法字符**。 | 书名 `"Clean Book"`、作者 `"Alice"`，实测 `list_library(Some("["))` 与 `list_library(Some("\""))` 均误返回该书。 | 对书名与反序列化后的作者列表逐项匹配（或不在 SQL 裸搜 JSON 标点）。 |
| **M2-09** | **P2** | F（容错缺口） | `crates/inkline-ops/src/app.rs#L473-L478` | **`get_settings` 未验证数值范围，越界配置会阻断章节渲染**：合法 JSON 但越界（如 `font_size_px: 9999`）被 `get_settings()` 返回后，`render_chapter_html` 报错无法阅读，违背注释承诺。 | 写入 `font_size_px: 9999`，实测 `render_chapter_html` 返回 `InvalidArgument`。 | `get_settings()` 反序列化后校验 `settings.theme().is_ok()`，非法则回落 `ReaderSettings::default()`。 |
| **M2-10** | **P2** | F（性能） | `crates/inkline-ops/src/app.rs#L261-L287`, `#L124-L143` | `search_book` / `search_library` 在空查询或 `limit == 0` 时仍会先建全书/全库索引；`list_library` 对每本书循环查 `get_progress`（N+1 查询）。 | 代码审查确认。 | 检索入口先判空/零限额直接早退；`list_library` 可改为单条 `LEFT JOIN reading_progress`。 |

---

## 3. 架构契约与依赖合规核验

- [x] Workspace DAG 严格合规（`store -> core`、`ops -> core + store`，`ops` 零 `rusqlite` 直连）
- [x] 生产代码零 `unwrap()` / `expect()` / `panic!()` / `unsafe` / `#[allow(...)]` 绕过
- [x] `InklineApp` 21 个公开方法、值对象与 SQLite 7 张表契约对齐 `docs/02` & `docs/03`
- [x] 原 M2-01 ~ M2-10 全部复测清零（**0 P0**）
- [x] Round 2 检出的 P1 回归 `M2-11` 已在 M3 同步修复并通过独立红队复验（**M2 正式 PASS**）

---

## 5. Round 2 复审记录（2026-12-25）

### 5.1 已清零验证（10 / 10）
- **M2-01 / M2-02**：`assets.rs` 改为大小写不敏感 `markup_of` + 严格静态 `SERVEABLE_TYPES` 白名单（去参数、清非法字符、脚本/XML 统一降级 `application/octet-stream`），原绕过用例全拦截。
- **M2-03**：`schema.rs` 先设 `busy_timeout(5000ms)` + `switch_to_wal` 退避重试 + `TransactionBehavior::Immediate` 迁移，10 轮 × 12 线程并发冷启动 `InklineApp::open_at` **100% 通过零锁死**。
- **M2-04 ~ M2-10**：`take_last_chars`（含 CJK/4 字节 Emoji 尾截断）、`read_canonical_asset`、未建索引导出回读 TOC 标题、`SCAN_FOLDING_SQL` 非 ASCII 短词折叠、`json_each` + `LEFT JOIN reading_progress`、越界 `settings` 兜底、空查询早退不建索引——全部实测通过。

### 5.2 Wave 2 新检出回归（1 项 P1）

| 编号 | 级别 | 攻击面 | 文件与行号 | 缺陷描述 | 复现输入与实测结果 | 修复建议 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **M2-11** | **P1** | A / B（资产清单查找失效） | `crates/inkline-ops/src/assets.rs#L125-L130` | **`read_canonical_asset` 对已归一化的 `item.href` 再次拼接 `opf_dir`**：`ManifestItem.href` 在 `opf.rs` 中已归一化为归档根路径（如 `OEBPS/images/cover_blob`），但 L129 执行 `normalize_epub_path(opf_dir, &item.href)` 拼出了 `OEBPS/OEBPS/images/cover_blob`，导致 OPF 位于子目录时（绝大多数 EPUB）`declared` **永远为 `None`**，且会再次切 `#`/解码 `%`。无扩展名封面/字体/自定义后缀 SVG 全部丢失 manifest 声明的 MIME 类型并退化为 `application/octet-stream`。 | 实测 `OEBPS/images/cover_blob`（OPF 声明 `image/jpeg`）、`OEBPS/fonts/myfont`（`font/woff2`）、`OEBPS/images/diagram_blob`（`IMAGE/SVG+XML`），`read_book_cover` 与 `read_book_asset` 全部错返回 `application/octet-stream`。 | 删除 `opf_dir` 计算，将 L129 改回 `.find(|item| item.href.eq_ignore_ascii_case(path))`，并补 1 个含无扩展名封面/字体/SVG 的单测。 |

---

## 4. 给 Zcode 的 M2 修复指令（可直接复制发送）

> M2 对抗审查结论为 **BLOCKED**，请先阅读 [`docs/reviews/M2-review.md`](docs/reviews/M2-review.md)，逐项修复清单中的 **M2-01 ~ M2-10**（全部 3 个 P0、4 个 P1 及 3 个 P2），并要求：
> 1. 为 M2-01 ~ M2-09 每个缺陷补齐对应的回归单元测试/集成测试（特别包括：大写 `IMAGE/SVG+XML`/`TEXT/HTML`/`TEXT/CSS` 净化测试、`text/javascript` 与 `application/xml` 降级测试、多线程并发冷启动 `InklineApp::open_at` 压测、超长 `quote_prefix` 保留尾部 32 字测试、含 `#` 封面读取测试、未建索引导出 TOC 标题测试及 2 字非 ASCII 大小写检索测试）；
> 2. 跑通 `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --all -- --check` 后回报修复清单，等待 Architect 复审放行 M3。
