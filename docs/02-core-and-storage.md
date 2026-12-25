# 02 — 核心引擎（`inkline-core`）与本地存储（`inkline-store`）技术规范

本文档定义 EPUB 解析、安全防御、XHTML 净化、文本抽取、SQLite 持久化、全文检索与双锚点批注的精确工程规格。Zcode 必须严格遵守所有边界条件与安全限额。

---

## 1. `inkline-core`：EPUB 2 / EPUB 3 解析规范

### 1.1 打开与安全防线（ZIP Guard）
EPUB 本质是 ZIP 归档。所有读取操作必须封装在 `SafeZipArchive` 抽象内，施加以下硬上限（默认值，可在测试中通过 `Limits` 结构体覆写）：

| 防护项 | 默认上限 | 违规行为 |
| :--- | :--- | :--- |
| 单条目最大解压字节数（文本/XML/CSS） | `16 MiB` | 返回 `InklineError::ResourceTooLarge` |
| 单条目最大解压字节数（图片/字体/媒体） | `64 MiB` | 返回 `InklineError::ResourceTooLarge` |
| 归档内总条目数 | `20,000` | 返回 `InklineError::ArchiveLimitExceeded` |
| 单条目解压膨胀比（Zip Bomb 防护） | 解压大小 > `16 MiB` 且 压缩比 > `100:1` | 中止流式解压，返回 `InklineError::ZipBombSuspected` |
| 流式读取上限 | 禁止先 `read_to_end` 再判断大小！必须使用 `Read::take(max_bytes + 1)` | 超出立即中止，杜绝 OOM |

### 1.2 虚拟路径归一化（Virtual Path Normalization）
EPUB 内部路径混乱是高频 Bug 源头（反斜杠 `\`、前导 `/`、`../` 穿越、Percent-Encoding 如 `%20` / 中文 UTF-8 编码、大小写不一致、锚点 `#section1`）。

**强制实现纯函数 `normalize_epub_path(base_dir: &str, href: &str) -> Result<NormalizedHref, InklineError>`**：
1. 先按 `#` 拆分为 `(raw_path, Option<fragment>)`。
2. 对 `raw_path` 进行 URL Percent-Decoding（仅解码一次，防止双重编码绕过 `%252e%252e`）。
3. 将 `\` 替换为 `/`；拒绝包含 `\0`（NUL 字节）或绝对协议头（如 `http:`, `https:`, `file:`, `data:`, `javascript:`，作为本地资源读取时拒绝）。
4. 拼接 `base_dir`（OPF 所在目录或当前章节所在目录）与 `raw_path`，按 `/` 分段逐级求值：
   - 忽略空段与 `.`；
   - 遇到 `..` 时弹栈；**若栈已空仍出现 `..`，视为路径穿越攻击，立即返回 `InklineError::PathTraversal`**。
5. 输出标准化的相对 ZIP 内部路径（不带前导 `/`），例如 `OEBPS/Text/chapter01.xhtml`。
6. ZIP 查找匹配顺序：先精确匹配；若未命中，回退做一次 ASCII 大小写不敏感匹配（兼容早期制作不规范的 EPUB），但绝不放宽路径穿越规则。

### 1.3 解析流程（Strict-with-Fallback）
1. **定位 OPF**：
   - 读取 `META-INF/container.xml`（使用 `roxmltree`，天然免疫 XXE 外部实体注入）。
   - 找到 `<rootfile media-type="application/oebps-package+xml" full-path="..."/>`；若缺少 `media-type` 属性则取首个 `<rootfile>`。
   - 记录 `opf_dir`（OPF 文件所在的父目录，可能为空字符串 `""`）。
2. **解析 OPF (`<package>`)**：
   - **Metadata**：提取 `dc:title`（缺失时回退为文件名去后缀）、`dc:creator`（支持多位作者）、`dc:language`、`dc:publisher`、`dc:description`、`dc:identifier`；同时提取封面 `cover_href`（优先 EPUB3 manifest `properties~="cover-image"`，回退 EPUB2 `<meta name="cover" content="id"/>` 对应的 manifest 项）。
   - **Manifest**：建立 `id -> ManifestItem { id, href(已归一化), media_type, properties }` 映射表。
   - **Spine**：按 `<itemref idref="..."/>` 顺序构建 `Vec<SpineItem>`；记录 `linear: bool`（默认 `true`，`linear="no"` 保留但标记）；跳过指向不存在 manifest id 的坏项并记录警告日志（不 panic）。
   - **DRM 检测**：若存在 `META-INF/encryption.xml` 且包含非字体混淆（非 `http://www.idpf.org/2008/embedding` / `http://ns.adobe.com/pdf/enc#RC`）的 `<EncryptedData>`，返回明确错误 `InklineError::DrmProtected`（不静默显示乱码）。
3. **解析目录（TOC）三级回退**：
   - **优先级 1（EPUB 3）**：Manifest 中 `properties` 包含 `nav` 的 XHTML 文件，解析 `<nav epub:type="toc">` 下的嵌套 `<ol><li><a href="...">`。
   - **优先级 2（EPUB 2）**：`<spine toc="ncx_id">` 指向（或 `media-type="application/x-dtbncx+xml"`）的 `.ncx` 文件，递归解析 `<navMap>/<navPoint>`。
   - **优先级 3（保底）**：若均缺失或为空，用 `spine` 生成扁平目录（标题取章节 `<title>` / 首个 `<h1>`~`<h3>`，否则 `Chapter N`）。
   - 每个 `TocEntry` 均解析出归一化后的 `href`、`fragment` 以及对应的 `spine_index: Option<usize>`（支持点击目录瞬间跳转）。

---

## 2. XHTML / SVG / CSS 安全净化与主题注入管线

Desktop GUI 在 `<iframe sandbox="allow-same-origin allow-scripts">` 中渲染章节。**安全防线完全建在 Rust 侧，绝不信任前端清理。**

### 2.1 XHTML 净化规则（`inkline-core::sanitize`）
对从 ZIP 读取的章节 HTML/XHTML 执行两步处理：

1. **标签与属性白名单清洗**（禁止黑名单思维！）：
   - **彻底移除（含子树内容）**：`script`, `noscript`, `iframe`, `frame`, `frameset`, `object`, `embed`, `applet`, `base`, `form`, `input`, `button`, `textarea`, `select`, `meta[http-equiv="refresh"]`。
   - **彻底移除属性**：所有 `on*` 事件属性（`onclick`, `onload`, `onerror`, `onmouseover` 等）、`srcdoc`、`formaction`、`ping`。
   - **URL 属性校验**（`href`, `src`, `xlink:href`, `poster`）：
     - 拒绝 `javascript:`, `vbscript:`, `data:text/html`, `data:image/svg+xml`（允许安全位图 `data:image/png|jpeg|gif|webp;base64,...`）。
     - 外部链接 `<a href="http(s)://...">`：保留并强制添加 `data-inkline-external="true"`，由 Bridge Script 拦截通知宿主决定是否外部浏览器打开（不直接在 iframe 内导航）。
     - 外部资源 `<img src="http(s)://...">` / `<link href="http(s)://...">`：默认剥离 `src`/`href`（零隐私泄漏，防止跟踪像素）。
   - **内联 `<svg>` 处理**：允许安全绘图标签（`svg`, `g`, `path`, `rect`, `circle`, `ellipse`, `line`, `polyline`, `polygon`, `text`, `tspan`, `image`, `defs`, `use`, `title`, `desc`），但严禁 `script`, `foreignObject`, `animate`, `set` 与任何 `on*` 属性；`<image href>`/`<use href>` 同样走本地相对路径校验。
   - **独立 `.svg` 资源**：通过 `inkline://` 协议提供 `.svg` 文件时，也必须经同一 SVG 净化器清洗后再返回！

2. **CSS 净化（独立 `.css` 与 `<style>` 标签）**：
   - 剥离 `@import url(http...)`、`url(http...)`、`url(javascript:...)` 与旧式 `expression(...)`（本地相对 `url(...)` 如字体的 `../Fonts/foo.woff2` 保留）。

### 2.2 章节路径与自定义协议 URL 映射（核心设计！）
为了让章节内的相对路径（`../Images/fig1.png`、`../Styles/book.css`）在 WebView 中**零改写原生生效**：

- 自定义协议 URL 格式定为：
  ```text
  {protocol_origin}/book/{book_id}/raw/{epub_internal_path}
  ```
  - 示例：若第 3 章的 EPUB 内部路径为 `OEBPS/Text/ch03.xhtml`，则 iframe `src` 设为：
    `http://inkline.localhost/book/{book_id}/raw/OEBPS/Text/ch03.xhtml?nonce={nonce}&theme=dark&...`（Windows）
  - 当该章 HTML 中写 `<img src="../Images/fig1.png">` 时，浏览器自动解析为：
    `http://inkline.localhost/book/{book_id}/raw/OEBPS/Images/fig1.png`
  - Tauri 自定义协议处理器收到请求后：
    1. 校验 `book_id` 合法（64 位 hex）且已在 Session 中打开；
    2. 对 `{epub_internal_path}` 再次调用 `normalize_epub_path("", path)` 防路径穿越；
    3. 按文件类型分发：
       - 若为 Spine 章节 HTML：执行 XHTML 净化 + 注入主题 CSS + 注入带 `nonce` 的 Reader Bridge Script，返回 `text/html; charset=utf-8`；
       - 若为 `.css`：执行 CSS 净化，返回 `text/css; charset=utf-8`；
       - 若为 `.svg`：执行 SVG 净化，返回 `image/svg+xml`；
       - 若为图片/字体：直接校验大小后按 MIME 类型流式返回，加 `Cache-Control: private, max-age=3600`。
    4. **强制响应头（所有章节 HTML 必须附带）**：
       ```http
       Content-Security-Policy: default-src 'none'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; font-src 'self' data:; media-src 'self'; script-src 'nonce-{nonce}'; connect-src 'none'; frame-ancestors *;
       X-Content-Type-Options: nosniff
       ```
       > 注意：`frame-ancestors` 需允许主 Tauri 窗口源（Windows 为 `http://tauri.localhost` 或开发态 `http://localhost:1420`），在 Tauri 侧按 dev/prod 显式收敛为具体白名单 origin（禁止生产环境用 `*`）。

### 2.3 主题与重排注入（Darkline 风格无损覆写）
在净化后的章节 `<head>` 末尾注入 `<style id="inkline-theme">`：
- 通过 CSS 变量控制背景色、正文色、次级色、链接色、字体族、字号、行高、最大行宽（如 `68ch`）与边距。
- **反污染原则**：
  - 覆盖 `body` 背景与文字颜色，使用 `background-color` / `color` 强制适配 Dark / Sepia / Light 三套主题；
  - 对图片施加 `max-width: 100%; height: auto;` 防止撑破分栏；
  - 暗色模式下不对彩色照片做粗暴反色（避免照片变底片），仅对纯黑线框透明背景图提供可选轻微护眼滤镜或保持清晰；
  - 保留 `<em>`, `<strong>`, `<blockquote>`, `<code>`, `<pre>`, `<table>`, `<ruby>` 的结构语义与可读性。

---

## 3. 纯文本抽取规范（检索与 MCP/CLI 阅读共用）

`inkline-core::text::extract_chapter_text(xhtml: &[u8]) -> Result<ExtractedChapter, InklineError>`

**硬性一致性要求（极其重要）**：
- `ExtractedChapter.plain_text` 必须与 iframe 内 Reader Bridge Script 计算的章节纯文本偏移**采用同一套归一化约定**，否则高亮锚点与全文检索跳转会产生偏移！
- 约定细则：
  1. 仅遍历 `<body>` 内可见文本节点（跳过 `<script>`, `<style>`, `<head>`, `<title>`）。
  2. 块级标签（`p`, `div`, `h1`-`h6`, `li`, `blockquote`, `tr`, `pre`, `br`, `hr`）边界产生换行分隔；连续空白字符（` `, `\t`, `\r`, `\n`）在非 `<pre>` 内折叠为单个空格（或段间单 `\n`）。
  3. **字符偏移单位统一为 Unicode 标量值计数（`char_offset: usize`，即 Rust `str.chars().count()`，对应 JS 中 `Array.from(str).length` 或码点遍历）**，**绝不使用 UTF-8 字节偏移或 UTF-16 `string.length` 直接混算**！
  4. 提供 `extract_chapter_markdown(xhtml: &[u8]) -> Result<String, InklineError>`（轻量结构化提取：保留 `#` 标题、段落、列表、引用与代码块），专供 CLI `inkline read --format md` 与 MCP `book_read_chapter` 给 AI Agent 消费，大幅提升大模型阅读理解质量。

---

## 4. `inkline-store`：SQLite Schema 与索引策略

### 4.1 连接初始化与迁移
- 每次打开连接强制执行：
  ```sql
  PRAGMA journal_mode = WAL;
  PRAGMA foreign_keys = ON;
  PRAGMA busy_timeout = 5000;
  PRAGMA synchronous = NORMAL;
  ```
- 使用 `PRAGMA user_version` 进行幂等顺序迁移（`v1` 初始化建表；未来 `v2+` 增量迁移，全程包在事务中）。

### 4.2 v1 完整表结构

```sql
-- 1. 书库表（主键为文件 SHA-256，绝不依赖可变文件路径）
CREATE TABLE IF NOT EXISTS books (
    book_id         TEXT PRIMARY KEY,          -- 64-char lowercase hex SHA-256
    file_path       TEXT NOT NULL,             -- 最近一次打开的规范化绝对路径
    file_size       INTEGER NOT NULL,
    title           TEXT NOT NULL,
    authors_json    TEXT NOT NULL DEFAULT '[]',-- JSON array of strings
    language        TEXT,
    publisher       TEXT,
    description     TEXT,
    cover_href      TEXT,                      -- 归一化后的封面内部路径
    spine_count     INTEGER NOT NULL,
    added_at        INTEGER NOT NULL,          -- Unix epoch ms
    last_opened_at  INTEGER NOT NULL,          -- Unix epoch ms
    indexed_at      INTEGER                    -- NULL 表示尚未建立全文索引
);
CREATE INDEX IF NOT EXISTS idx_books_last_opened ON books(last_opened_at DESC);

-- 2. 阅读进度表（每本书一条最新进度）
CREATE TABLE IF NOT EXISTS reading_progress (
    book_id         TEXT PRIMARY KEY REFERENCES books(book_id) ON DELETE CASCADE,
    spine_index     INTEGER NOT NULL DEFAULT 0,
    char_offset     INTEGER NOT NULL DEFAULT 0, -- 章节内 Unicode char 偏移
    scroll_ratio    REAL NOT NULL DEFAULT 0.0,  -- 0.0..=1.0，用于视觉位置微调
    overall_percent REAL NOT NULL DEFAULT 0.0,  -- 0.0..=100.0，按章节字数加权估算
    updated_at      INTEGER NOT NULL
);

-- 3. 书签表
CREATE TABLE IF NOT EXISTS bookmarks (
    id              TEXT PRIMARY KEY,           -- UUID v4
    book_id         TEXT NOT NULL REFERENCES books(book_id) ON DELETE CASCADE,
    spine_index     INTEGER NOT NULL,
    char_offset     INTEGER NOT NULL,
    excerpt         TEXT NOT NULL,              -- 书签位置附近 60 字符预览
    label           TEXT,                       -- 用户自定义备注名（可选）
    created_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_bookmarks_book ON bookmarks(book_id, spine_index, char_offset);

-- 4. 高亮与批注表（双锚点设计）
CREATE TABLE IF NOT EXISTS annotations (
    id              TEXT PRIMARY KEY,           -- UUID v4
    book_id         TEXT NOT NULL REFERENCES books(book_id) ON DELETE CASCADE,
    spine_index     INTEGER NOT NULL,
    start_char      INTEGER NOT NULL,           -- Unicode char 起始偏移（含）
    end_char        INTEGER NOT NULL,           -- Unicode char 结束偏移（不含）
    quote_exact     TEXT NOT NULL,              -- 高亮原文
    quote_prefix    TEXT NOT NULL DEFAULT '',   -- 前 32 字符上下文
    quote_suffix    TEXT NOT NULL DEFAULT '',   -- 后 32 字符上下文
    color           TEXT NOT NULL DEFAULT 'amber', -- amber | blue | green | rose | slate
    note            TEXT NOT NULL DEFAULT '',   -- 用户批注（Markdown 纯文本）
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    CHECK (end_char > start_char)
);
CREATE INDEX IF NOT EXISTS idx_annotations_book_spine ON annotations(book_id, spine_index, start_char);

-- 5. 章节纯文本存储表（作为 FTS5 的内容源 + 极速短词检索与 snippet 生成）
CREATE TABLE IF NOT EXISTS chapter_texts (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    book_id         TEXT NOT NULL REFERENCES books(book_id) ON DELETE CASCADE,
    spine_index     INTEGER NOT NULL,
    chapter_title   TEXT NOT NULL DEFAULT '',
    char_count      INTEGER NOT NULL DEFAULT 0,
    plain_text      TEXT NOT NULL,
    UNIQUE(book_id, spine_index)
);

-- 6. FTS5 全文索引表（中文友好的 trigram 分词，External Content 模式不冗余存两份文本）
CREATE VIRTUAL TABLE IF NOT EXISTS chapter_fts USING fts5(
    plain_text,
    content='chapter_texts',
    content_rowid='id',
    tokenize='trigram'
);

-- 同步触发器，保证 chapter_texts 增删改自动同步 FTS5
CREATE TRIGGER IF NOT EXISTS chapter_texts_ai AFTER INSERT ON chapter_texts BEGIN
    INSERT INTO chapter_fts(rowid, plain_text) VALUES (new.id, new.plain_text);
END;
CREATE TRIGGER IF NOT EXISTS chapter_texts_ad AFTER DELETE ON chapter_texts BEGIN
    INSERT INTO chapter_fts(chapter_fts, rowid, plain_text) VALUES('delete', old.id, old.plain_text);
END;
CREATE TRIGGER IF NOT EXISTS chapter_texts_au AFTER UPDATE ON chapter_texts BEGIN
    INSERT INTO chapter_fts(chapter_fts, rowid, plain_text) VALUES('delete', old.id, old.plain_text);
    INSERT INTO chapter_fts(rowid, plain_text) VALUES (new.id, new.plain_text);
END;

-- 7. 应用偏好设置（Key-Value JSON，存主题、字号、行高、阅读模式、上次打开的 Tabs）
CREATE TABLE IF NOT EXISTS settings (
    key             TEXT PRIMARY KEY,
    value_json      TEXT NOT NULL,
    updated_at      INTEGER NOT NULL
);
```

### 4.3 全文检索双引擎路由（解决 CJK 短词痛点）
当调用 `search_book(book_id, query, limit)` 时：
1. 若 `query.trim().is_empty()`，返回空数组（不报错）。
2. 计算有效查询的 Unicode 字符数 `q_chars = query.trim().chars().count()`：
   - **`q_chars >= 3`**：走 `chapter_fts MATCH ?`（将查询用双引号包裹并对内部 `"` 双写转义，防止 FTS5 语法注入如 `OR`, `NEAR`, `NOT`, `*` 导致 SQL 错误！），按 `bm25(chapter_fts)` 排序。
   - **`q_chars < 3`**（如中文 1~2 字「暗黑」「架构」、英文「AI」）：走 `chapter_texts WHERE book_id = ? AND instr(lower(plain_text), lower(?)) > 0`。
3. 命中章节后，在 Rust 侧统一提取匹配位置（`char_offset`）和前后各 40 字符的 `snippet`（标出精确命中区间），确保 GUI 跳转、CLI 输出、MCP 返回的偏移与片段 100% 一致。

---

## 5. 双锚点重锚算法（高亮永不漂移）

当 iframe 加载某章并收到该章所有 `annotations` 时，Reader Bridge Script 按以下确定性算法定位 DOM Range：
1. **精确命中**：根据 `[start_char, end_char)` 在当前章节归一化文本中切片，若等于 `quote_exact`，直接映射回 DOM `(startNode, startOffset, endNode, endOffset)` 并包裹 `<mark class="inkline-hl inkline-hl-{color}" data-annotation-id="{id}">`。
2. **上下文滑窗自愈**：若不相等，在 `[max(0, start_char - 200), start_char + 200]` 窗口内搜索 `quote_exact`，若有多个候选则计算 `quote_prefix` 与 `quote_suffix` 的最长公共后缀/前缀匹配度，取最高分者渲染。
3. **跨节点安全高亮**：当用户选区跨越 `<em>`、`<a>` 或多段落 `<p>` 时，**禁止**使用会破坏 DOM 结构的 `range.surroundContents()`！必须遍历 Range 内所有受影响的 `Text` 节点切片，逐段包裹独立 `<mark data-annotation-id="{id}">`（经典多段高亮实现）。
