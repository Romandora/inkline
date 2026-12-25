# Milestone 1 对抗审查报告（Red-Team Audit）

- **审查对象**：Milestone 1（Workspace 骨架 + `crates/inkline-core`）
- **初审结论（Round 1）**：BLOCKED（3 P0 + 5 P1 + 2 P2）
- **复审结论（Round 2）**：**PASS（全部 10 项清零，放行进入 Milestone 2）**
- **复审自动化验证**：
  - 既有门禁：`cargo test --workspace`（58 passed / 0 failed）、`cargo clippy --workspace --all-targets -- -D warnings`（0 warnings）、`cargo fmt --all -- --check`（clean）。
  - 独立红队实测：17 个对抗回归 + 二次绕过探测用例（原 11 项 + 6 项新增绕过测试）**17/17 全绿（0.07s）**。

---

## 1. 亮点与合规肯定

在指出缺陷前，先客观确认 M1 已经做得非常扎实的工程底子：
- **静态安全红线到位**：根 `Cargo.toml` 在 workspace 级别强制配置 `unsafe_code = "forbid"` 及 `unwrap_used` / `expect_used` / `panic` / `todo` / `unimplemented` / `print_stdout` / `print_stderr` 全 `deny`，经全量扫描生产代码 **0 处 `#[allow(...)]` 绕过、0 处 `unwrap()` / `panic!()`**。
- **架构与契约对齐**：`inkline-core` 零数据库、零 UI、零网络依赖，纯 Rust 依赖精简；`InklineError` 13 个变体、`TocEntry`、`SpineItem`、`ThemeMode`、`FontPreset` 与 `docs/03` 契约完全对齐。
- **核心防线思路正确**：`SafeZipArchive` 采用 `CountingReader` 实测流式解压字节数，可防伪造 ZIP 头绕过；`roxmltree` + 禁 `<!ENTITY` 有效阻断 XXE 与 Billion Laughs；自给自足的 `EpubBuilder` 覆盖了 44 个基础用例。

---

## 2. 发现清单（均已实测复现）

| 编号 | 级别 | 攻击面 | 文件与行号 | 漏洞 / 缺陷描述 | 复现输入与实测结果 | 修复建议 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **M1-01** | **P0** | B / E（DoS） | `crates/inkline-core/src/sanitize/css.rs#L104-L113`, `#L172`, `#L188` | **CSS 嵌套函数无限递归（栈溢出崩溃）**：`block()` 校验了 `depth < MAX_BLOCK_DEPTH` 并递增 `depth + 1`，但 `function()` 回调 `filter(..., depth)` **既未检查上限也未递增 `depth`**；`at_import()` 亦将 `depth` 重置为 `0`。恶意 `.css` / `<style>` 构造深层嵌套函数即可栈溢出崩溃进程。 | 输入 500 层 `a(a(...1...))` 调用 `sanitize_css`，输出深度仍为 `500`（`MAX_BLOCK_DEPTH=64` 完全失效）。 | `function()` 中强制校验 `depth < MAX_BLOCK_DEPTH`（超限吞掉嵌套块）并传入 `depth + 1`；`at_import()` 透传 `depth + 1` 禁止归零。 |
| **M1-02** | **P0** | B / E（DoS） | `crates/inkline-core/src/sanitize/mod.rs#L200-L209`, `#L318-L331` | **`nested_too_deeply` 深度护栏可被 12 字节前缀完全绕过**：① 跳过 `<!-- -->` / `CDATA` / `DOCTYPE` / `PI` 更新 `i` 后**漏写 `continue;`**，直接将注释后普通文本当作标签名解析，遇到 ` a="` 进入未闭合引号状态并提前 `break` 退出检查；② `after_raw_text`（L321）未检查 `bytes.get(start + 1) == Some(&b'/')`，`<script>` 内出现 `<xscript>` 会提前误判结束。 | 输入 `<!-- --> a="<div>...(500层)...leaf</div>..."` 调用 `sanitize_xhtml`，预期 `Err(InvalidEpub)`，实测直接绕过返回 `Ok(...)`。 | 注释 / CDATA / DOCTYPE / PI 分支更新 `i` 后立即 `continue`；`after_raw_text` 增加 `bytes.get(start + 1) == Some(&b'/')` 判定。 |
| **M1-03** | **P0** | B（XSS） | `crates/inkline-core/src/sanitize/url.rs#L44-L54` | **CSS `is_css_url_local` 采用黑名单且存在危险 `data:` 绕过**：仅排除 `starts_with("data:text/html")` 与 `starts_with("data:image/svg+xml")`，违背白名单净化原则。带空格的 `data: image/svg+xml` 以及 `data:text/javascript`、`data:application/xhtml+xml` 均被放行。 | `body { background: url("data: image/svg+xml;base64,PHN2Zy8+"); }` 等 3 组载荷经 `sanitize_css` 后原样保留输出。 | 改为严格白名单：CSS `data:` 仅允许 `is_safe_data_image` 及白名单字体 MIME（`font/woff2`, `font/woff`, `font/ttf`, `font/otf`, `application/font-woff`, `application/font-woff2` 且强制 `;base64,` 并校验合法 base64）。 |
| **M1-04** | **P1** | B（渲染/XML） | `crates/inkline-core/src/sanitize/mod.rs#L355-L395`, `policy.rs#L261-L270` | **独立 SVG 净化产出非法 XML**：`sanitize_svg` 用 HTML5 解析器，在 `<svg><desc>` / `<title>`（HTML 集成点）内会保留 `Ns::Html` 的 void 标签（`<img>`、`<br>`、`<hr>`），但 `to_svg_xml()` 按 HTML 规则省略结束符，导致输出无法通过 XML 解析器，`image/svg+xml` 渲染直接崩溃。 | 输入 `<svg xmlns="http://www.w3.org/2000/svg"><desc><img src="a.png"><br></desc></svg>`，输出经 `roxmltree::Document::parse` 报 `UnexpectedCloseTag("br", "desc")`。 | `is_svg == true` 模式下拒绝保留任何 `Ns::Html` 元素（统一 unwrap 为纯文本或 drop），并在单元测试中强制断言 `roxmltree::Document::parse(&doc.to_svg_xml()).is_ok()`。 |
| **M1-05** | **P1** | C（索引/偏移） | `crates/inkline-core/src/sanitize/policy.rs#L404-L406`, `text.rs#L125` | **`<body>` 或内联 `<svg>` 内的 `<style>` 泄漏进纯文本与 Markdown**：`is_no_text` 只排除了 `title`，未排除 `style`（及 SVG 不可见元素 `desc`/`defs`），导致章节内嵌 CSS 混入 `plain_text`，既污染 M2 FTS5 索引，又导致全章 `char_offset` 与 WebView 可见文本错位、破坏高亮锚点。 | `<body><style>p { color: red; }</style><p>Hello</p></body>` 抽得 `"p { color: red; }\nHello"`；`<svg><style>.a{fill:red}</style><text>Diagram</text></svg>` 抽得 `".a{fill:red}Diagram"`。 | `is_no_text` 扩展为按 `(Ns, name)` 判定：排除所有 `style`、`title`，以及 `Ns::Svg` 下的 `desc`、`defs`。 |
| **M1-06** | **P1** | F（功能缺陷） | `crates/inkline-core/src/text.rs#L226-L231` | **`extract_chapter_markdown` 标题级别错乱且空标题残留 `# `**：`"#".repeat(el.name().len() - 1)` 取的是标签名长度（`h1`–`h6` 长度均为 `2`），全部渲染成一级标题 `#`；且空标题 `<h1></h1>` 因先拼 `"# "` 再判非空而输出孤立 `"# "`。 | `<h1>H1</h1>...<h6>H6</h6><h1></h1>` 实测输出 6 个 `# H*` 外加末尾 `"# "`。 | 从 `el.name()` 第二字节解析 `1..=6` 作为 `#` 重复次数；先判断 `md_inline` 非空后再拼接标题前缀。 |
| **M1-07** | **P1** | A（EPUB 兼容） | `crates/inkline-core/src/zip_guard.rs#L168` | **`SafeZipArchive::read` 二次调用 `normalize_epub_path` 破坏含 `#` / `%XX` 的合法文件名**：OPF 已做过一次 percent-decoding 得到真实 ZIP 条目名（如 `OEBPS/text/ch#1.xhtml`、`OEBPS/text/100%25.xhtml`），`zip.read` 再次调用 `normalize_epub_path` 会把 `#` 截断为 fragment、把 `%25` 二次解码为 `%`，导致合法文件找不到。 | OPF 声明 `text/ch%231.xhtml` 对应 ZIP 条目 `OEBPS/text/ch#1.xhtml`，`read_spine_item(0)` 报错 `zip entry not found: OEBPS/text/ch`。 | `SafeZipArchive::read` 只对归档内路径做安全校验与分隔符归一（防 `..`/NUL/盘符、折叠 `\` 与 `.`），**不做 percent-decoding 与 `#` 切分**；对外若需按未解码 URL 查询，由调用方先调用一次 `normalize_epub_path`。 |
| **M1-08** | **P1** | A（路径边界） | `crates/inkline-core/src/path.rs#L53-L64` | **带前导 `/` 的根相对路径未重置 `base_dir`**：`base_dir.split('/').chain(unified.split('/'))` 无条件前置 `base_dir`，导致子目录内根相对路径错拼，且 `/../secret.txt` 弹掉 `base_dir` 而未触发 `PathTraversal`。 | `normalize_epub_path("OEBPS/Text", "/OEBPS/Images/a.png")` 返回 `"OEBPS/Text/OEBPS/Images/a.png"`；`"/../secret.txt"` 返回 `Ok("OEBPS/secret.txt")` 而非 `PathTraversal`。 | 若 `unified.starts_with('/')`，跳过 `base_dir` 直接从空栈（归档根）逐段求值。 |
| **M1-09** | **P2** | A（OPF 元数据） | `crates/inkline-core/src/epub/opf.rs#L237` | **无 `unique-identifier` 时多个 `<dc:identifier>` 取最后一条而非第一条**：当 `unique_id == None` 且元素无 `id` 属性时，`xml::attr(field, "id") == unique_id` 为 `true`，后续条目覆盖了首条。 | 两个无 `id` 的 `<dc:identifier>` 实测返回 `"second-id"`（文档承诺取首个）。 | 改为 `metadata.identifier.is_none() \|\| (unique_id.is_some() && xml::attr(field, "id") == unique_id)`。 |
| **M1-10** | **P2** | F（死代码） | `crates/inkline-core/src/sanitize/policy.rs#L274`, `#L380` | `<meta charset="utf-8">` 被 `element_is_allowed` 过滤掉，L380 允许 `"charset"` 属性实际不可达。 | 代码审查确认 `meta` 要求 `name.is_some()`。 | 允许 `el.attr("charset").is_some()` 或清理 L380 死分支，保持策略一致。 |

---

## 3. 架构契约与依赖合规核验

- [x] Workspace DAG 无违规依赖（`inkline-core` 零 DB / UI / 网络依赖；仅显式声明 `html5ever = "0.40"` 复用 `scraper` 同版本传递依赖）
- [x] 生产代码零 `unwrap()` / `expect()` / `panic!()` / `unsafe` / `#[allow(...)]` 绕过
- [x] `InklineError` 枚举与核心值对象对齐 `docs/03` 契约
- [x] 全部 10 项（M1-01 ~ M1-10）复审闭环，**签发 PASS，放行 M2**

---

## 5. Round 2 复审记录（2026-12-25）

Zcode 的修复质量超出预期，不是打补丁式修补而是治本重构：
- **M1-02 治本重构**：移除了易与解析器失步的词法预扫描器，改用自定义 `MeteredSink` 包装 `html5ever::TreeSink` 分块计量解析工作量（`PARSE_WORK_BUDGET`）与节点数（`MAX_PARSE_NODES`），并在完整 DOM 上迭代计算 `max_depth`，从根源消除所有注释/CDATA/script 失步绕过。
- **M1-01 / M1-03 严格收口**：`css.rs` 统一通过 `contents()` 对块、函数与 `@import` 透传并递增深度上限；`url.rs` 将 CSS `data:` 改为严格位图 + 字体白名单并校验合法 base64。
- **额外主动加固**：`sanitize_attrs` 将属性去重从 $O(n^2)$ 升级为 `HashSet` 防多属性二次方 DoS；`to_svg_xml()` 主动过滤 XML 1.0 非法 C0 控制字符与非字符码位。
- **回归结果**：Wave 1（11 项原漏洞复现）+ Wave 2（6 项针对新修复的绕过探测：`@import` 嵌套函数、非法字体 base64、SVG `<desc><script>` 丢弃与 C0 过滤、SVG `<defs>/<desc>` 文本隔离、`<meta charset>` + `http-equiv` 组合、5 种 HTML 深度绕过前缀）**17/17 全部拦截通过**。

---

## 4. 给 Zcode 的 M1 修复指令（可直接复制发送）

> M1 对抗审查结论为 **BLOCKED**，请先阅读 [`docs/reviews/M1-review.md`](docs/reviews/M1-review.md)，逐项修复清单中的 **M1-01 ~ M1-10**（全部 3 个 P0、5 个 P1 及 2 个 P2），并要求：
> 1. 为 M1-01 ~ M1-09 每个缺陷补齐对应的回归单元测试（注意：修复 M1-07/M1-08 时同步更新既有路径单测中对 `/..\Images\...` 的预期断言，并与 `docs/02` §1.2 一致）；
> 2. 针对 M1-04 在单测中用 `roxmltree::Document::parse(&doc.to_svg_xml())` 校验独立 SVG 输出为严格良构 XML；
> 3. 跑通 `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --all -- --check` 后回报修复清单，等待 Architect 复审放行 M2。
