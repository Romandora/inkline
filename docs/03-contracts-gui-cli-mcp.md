# 03 — 接口契约规范（Rust Ops / Tauri GUI / CLI / MCP）

本文档是 Architect 与 Zcode 之间的**冻结契约（Frozen Contract）**。任何接口签名、字段名、错误码或工具 Schema 的变更，必须先与 Architect 确认再修改。

---

## 1. `inkline-ops` 核心服务契约（唯一业务入口）

所有上层（Desktop GUI、CLI、MCP）共享同一套强类型模型与 `InklineApp` 门面。

### 1.1 统一错误类型 `InklineError`

```rust
#[derive(Debug, thiserror::Error)]
pub enum InklineError {
    #[error("file not found: {0}")]
    FileNotFound(String),
    #[error("book not found in library: {0}")]
    BookNotFound(String),
    #[error("ambiguous book id prefix '{prefix}': matched {count} books")]
    AmbiguousBookId { prefix: String, count: usize },
    #[error("invalid epub archive: {0}")]
    InvalidEpub(String),
    #[error("drm-protected epub is not supported")]
    DrmProtected,
    #[error("path traversal blocked: {0}")]
    PathTraversal(String),
    #[error("resource exceeds safety limit: {0}")]
    ResourceTooLarge(String),
    #[error("archive limit exceeded: {0}")]
    ArchiveLimitExceeded(String),
    #[error("suspected zip bomb in entry: {0}")]
    ZipBombSuspected(String),
    #[error("chapter index out of bounds: {index} (total {total})")]
    ChapterOutOfBounds { index: usize, total: usize },
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("storage error: {0}")]
    Storage(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
```

### 1.2 核心值对象（`Serialize + Deserialize`）

- `BookSummary`: `{ book_id, title, authors: Vec<String>, language, file_path, spine_count, overall_percent, last_opened_at, has_cover: bool }`
- `BookDetail`: `{ summary: BookSummary, publisher, description, toc: Vec<TocEntry>, spine: Vec<SpineEntry>, progress: ReadingProgress }`
- `TocEntry`: `{ id: String, label: String, href: String, fragment: Option<String>, spine_index: Option<usize>, children: Vec<TocEntry> }`
- `SpineEntry`: `{ index: usize, idref: String, href: String, linear: bool, title: Option<String> }`
- `ReadingProgress`: `{ book_id, spine_index, char_offset, scroll_ratio, overall_percent, updated_at }`
- `SearchHit`: `{ book_id, spine_index, chapter_title, char_offset, match_len, snippet, highlight_start, highlight_end }`
- `Bookmark`: `{ id, book_id, spine_index, char_offset, excerpt, label, created_at }`
- `Annotation`: `{ id, book_id, spine_index, start_char, end_char, quote_exact, quote_prefix, quote_suffix, color: HighlightColor, note, created_at, updated_at }`
- `HighlightColor`: `enum { Amber, Blue, Green, Rose, Slate }`（JSON 小写序列化）
- `ChapterContent`: `{ book_id, spine_index, chapter_title, total_chars, offset, text, has_more: bool }`
- `ReaderSettings`: `{ theme: ThemeMode, font_family: FontPreset, font_size_px: u16, line_height: f32, max_width_ch: u16, layout_mode: LayoutMode }`
  - `ThemeMode`: `dark | sepia | light`（默认 `dark`，致敬 Darkline）
  - `FontPreset`: `serif | sans | mono`
  - `LayoutMode`: `scrolled | paginated`

### 1.3 `InklineApp` 公开方法清单

```rust
pub struct InklineApp { /* store + archive cache */ }

impl InklineApp {
    pub fn open_default() -> Result<Self, InklineError>;
    pub fn open_at(data_dir: PathBuf) -> Result<Self, InklineError>;

    // 书库与打开
    pub fn open_book(&self, path: &Path) -> Result<BookDetail, InklineError>;
    pub fn get_book(&self, book_id_or_prefix: &str) -> Result<BookDetail, InklineError>;
    pub fn list_library(&self, query: Option<&str>, limit: usize) -> Result<Vec<BookSummary>, InklineError>;
    pub fn remove_book(&self, book_id: &str) -> Result<(), InklineError>;

    // 章节内容与资源
    pub fn read_chapter_text(&self, book_id: &str, spine_index: usize, format: TextFormat, offset: usize, max_chars: usize) -> Result<ChapterContent, InklineError>;
    pub fn render_chapter_html(&self, book_id: &str, spine_index: usize, settings: &ReaderSettings, nonce: &str) -> Result<String, InklineError>;
    pub fn read_book_asset(&self, book_id: &str, internal_path: &str) -> Result<AssetPayload, InklineError>;
    pub fn read_book_cover(&self, book_id: &str) -> Result<Option<AssetPayload>, InklineError>;

    // 索引与全文检索
    pub fn ensure_indexed(&self, book_id: &str) -> Result<IndexStats, InklineError>;
    pub fn search_book(&self, book_id: &str, query: &str, limit: usize) -> Result<Vec<SearchHit>, InklineError>;
    pub fn search_library(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>, InklineError>;

    // 进度、书签与批注
    pub fn save_progress(&self, progress: UpdateProgressInput) -> Result<ReadingProgress, InklineError>;
    pub fn list_bookmarks(&self, book_id: &str) -> Result<Vec<Bookmark>, InklineError>;
    pub fn add_bookmark(&self, input: CreateBookmarkInput) -> Result<Bookmark, InklineError>;
    pub fn delete_bookmark(&self, bookmark_id: &str) -> Result<(), InklineError>;
    pub fn list_annotations(&self, book_id: &str, spine_index: Option<usize>) -> Result<Vec<Annotation>, InklineError>;
    pub fn add_annotation(&self, input: CreateAnnotationInput) -> Result<Annotation, InklineError>;
    pub fn update_annotation(&self, input: UpdateAnnotationInput) -> Result<Annotation, InklineError>;
    pub fn delete_annotation(&self, annotation_id: &str) -> Result<(), InklineError>;
    pub fn export_annotations_markdown(&self, book_id: &str) -> Result<String, InklineError>;

    // 偏好设置
    pub fn get_settings(&self) -> Result<ReaderSettings, InklineError>;
    pub fn save_settings(&self, settings: &ReaderSettings) -> Result<(), InklineError>;
}
```

---

## 2. CLI 契约（`inkline-cli`）

二进制名称：`inkline`。全局支持 `--json`（输出机器可解析 JSON）与 `--data-dir <PATH>`（覆盖默认数据目录，优先级高于 `INKLINE_DATA_DIR`）。

| 命令 | 说明 | 示例 |
| :--- | :--- | :--- |
| `inkline library list [--query Q] [--limit N]` | 列出本地书库书籍 | `inkline library list --json` |
| `inkline library add <EPUB_PATH>` | 导入书库并立即建立全文索引 | `inkline library add ./book.epub` |
| `inkline library remove <BOOK_ID>` | 从书库移除记录（绝不删原文件） | `inkline library remove a1b2c3d4` |
| `inkline info <PATH_OR_ID>` | 查看元数据、章节数、进度与批注数 | `inkline info ./book.epub --json` |
| `inkline toc <PATH_OR_ID>` | 输出层级目录（带 spine_index） | `inkline toc a1b2c3d4` |
| `inkline read <PATH_OR_ID> --chapter <INDEX> [--format text\|md] [--offset N] [--max-chars N]` | 读取指定章节文本或 Markdown | `inkline read a1b2c3d4 -c 2 --format md` |
| `inkline search <QUERY> [--book <PATH_OR_ID>] [--limit N]` | 全书或跨书全文检索 | `inkline search "架构设计" --book a1b2c3d4` |
| `inkline notes list <PATH_OR_ID>` | 列出指定书籍的所有高亮与批注 | `inkline notes list a1b2c3d4 --json` |
| `inkline notes export <PATH_OR_ID> [--out <FILE.md>]` | 导出整理后的 Markdown 读书笔记 | `inkline notes export a1b2c3d4 -o notes.md` |
| `inkline mcp` | 启动 MCP Server（stdio JSON-RPC 2.0） | `inkline mcp` |

**退出码约定**：`0` 成功；`1` 一般错误；`2` 参数错误；`3` 书籍/文件不存在；`4` EPUB 格式/安全校验失败。

---

## 3. MCP Server 契约（`inkline-mcp`）

### 3.1 传输与协议红线
- 传输层：**stdio 行分隔 JSON-RPC 2.0**（每条消息单行 JSON + `\n`）。
- **铁律**：`stdout` 只能输出合法 JSON-RPC 响应，**所有日志/Panic/Debug 信息必须定向到 `stderr`**，否则会直接击毁外部 MCP 客户端解析！
- 实现核心 MCP 方法：`initialize`、`notifications/initialized`、`ping`、`tools/list`、`tools/call`。
- 协议版本协商：支持 `2024-11-05` 及新版协商回落。

### 3.2 暴露工具清单（MVP 8 个原子工具）

| Tool 名称 | 只读/写入 | 核心入参 | 返回摘要与防爆限制 |
| :--- | :--- | :--- | :--- |
| `library_list` | 只读 | `query?: string`, `limit?: int (default 20, max 100)` | 书库列表（含 `book_id`, `title`, `authors`, `overall_percent`） |
| `book_open_or_info` | 只读(可注册) | `book_id?: string`, `file_path?: string`（二选一） | 元数据、进度、总章数 |
| `book_toc` | 只读 | `book_id: string` | 完整嵌套目录（带 `spine_index`） |
| `book_read_chapter` | 只读 | `book_id: string`, `spine_index: int`, `format?: "markdown"\|"text"`, `offset?: int (default 0)`, `max_chars?: int (default 12000, max 30000)` | 章节内容切片 + `has_more` + `next_offset`（防止单次返回撑爆 Agent 上下文） |
| `book_search` | 只读 | `query: string`, `book_id?: string`, `limit?: int (default 10, max 50)` | 命中章节、偏移量与上下文 snippet |
| `book_annotations_list` | 只读 | `book_id: string`, `spine_index?: int` | 全部高亮与批注列表 |
| `book_annotation_add` | 写入(仅DB) | `book_id: string`, `spine_index: int`, `quote_exact: string`, `note?: string`, `color?: string` | 在章内自动定位 `quote_exact` 偏移并落库（不修改原 EPUB） |
| `book_export_notes` | 只读 | `book_id: string` | 返回结构化 Markdown 读书笔记文本 |

---

## 4. Desktop GUI 契约（Tauri v2 + Darkline 极简视觉规范）

### 4.1 Tauri IPC Commands（全部返回 `Result<T, SerializableError>`）
- `cmd_open_book(path: String) -> BookOpenPayload`（返回 `BookDetail` + `protocol_origin`）
- `cmd_open_book_by_id(book_id: String) -> BookOpenPayload`
- `cmd_list_library(query: Option<String>) -> Vec<BookSummary>`
- `cmd_remove_book(book_id: String) -> ()`
- `cmd_ensure_indexed(book_id: String) -> IndexStats`
- `cmd_search_book(book_id: String, query: String, limit: Option<usize>) -> Vec<SearchHit>`
- `cmd_save_progress(input: UpdateProgressInput) -> ReadingProgress`
- `cmd_list_bookmarks(book_id: String) -> Vec<Bookmark>`
- `cmd_add_bookmark(input: CreateBookmarkInput) -> Bookmark`
- `cmd_delete_bookmark(bookmark_id: String) -> ()`
- `cmd_list_annotations(book_id: String, spine_index: Option<usize>) -> Vec<Annotation>`
- `cmd_add_annotation(input: CreateAnnotationInput) -> Annotation`
- `cmd_update_annotation(input: UpdateAnnotationInput) -> Annotation`
- `cmd_delete_annotation(annotation_id: String) -> ()`
- `cmd_export_annotations_markdown(book_id: String) -> String`
- `cmd_get_settings() -> ReaderSettings`
- `cmd_save_settings(settings: ReaderSettings) -> ()`
- `cmd_get_workspace_tabs() -> WorkspaceTabsState` / `cmd_save_workspace_tabs(state: WorkspaceTabsState) -> ()`（记住上次打开的多标签页）

### 4.2 iframe ↔ 主窗口 `postMessage` 桥接契约
为了保证双向通信可审查且防伪造：
- 每条消息携带 `channel: "inkline-bridge-v1"` 与当前 `bookId` / `spineIndex`。
- **iframe → 主窗口事件**：
  - `bridge:ready`（附带总页数/章节高度）
  - `bridge:progress`（节流 400ms 上报 `{ charOffset, scrollRatio, currentPage, totalPages }`）
  - `bridge:selection`（用户划词后上报 `{ startChar, endChar, quoteExact, quotePrefix, quoteSuffix, rect }`，用于弹出极简高亮浮层）
  - `bridge:annotation-click`（点击已有 `<mark>` 上报 `{ annotationId, rect }`，用于查看/编辑/删除批注）
  - `bridge:navigate-internal`（点击书内交叉引用链接，如脚注/跨章链接，交主窗口跳章或跳锚点）
  - `bridge:navigate-external`（点击外部 `https://` 链接，由主窗口提示或系统打开）
  - `bridge:chapter-edge`（分页模式下在第一页按左/最后一页按右，自动无缝切上/下一章）
- **主窗口 → iframe 指令**：
  - `host:apply-settings`（实时无刷新更新主题/字号/行高/宽度/分页模式）
  - `host:render-annotations`（传入该章 `Annotation[]`，执行多段安全高亮）
  - `host:jump-to`（跳转到 `charOffset` / `fragment` / `scrollRatio`）
  - `host:turn-page`（`direction: "prev" | "next"`）

### 4.3 Darkline 风格视觉与交互规范

```text
┌────────────────────────────────────────────────────────────────────────────┐
│ [书库]  │ 深入理解计算机系统 × │ 设计数据密集型应用 × │ +   [Aa] [搜] [侧栏]│ ← 36px 紧凑多标签顶栏
├──────────────────────┬─────────────────────────────────────────────────────┤
│ [目录] [批注] [搜索] │                                                     │
│ ──────────────────── │                  第三章  存储与检索                  │
│ ▾ 第一部分 数据基石   │                                                     │
│   1. 可靠性与可扩展性 │     在最基础的层面上，数据库只需要做两件事情：       │
│   2. 数据模型与查询   │     当你给它数据时，它应当把数据保存下来……          │
│ ▸ 3. 存储与检索  ◀   │     [选中文本时浮现极简 5 色点 + 批注 + 复制浮条]     │
│   4. 编码与演化       │                                                     │
│                      │                                                     │
├──────────────────────┴─────────────────────────────────────────────────────┤
│  第 3 / 12 章 · 存储与检索                              42% · 3 / 18 页    │ ← 26px 极静状态栏
└────────────────────────────────────────────────────────────────────────────┘
```

#### 三套克制主题色板（严禁刺眼高饱和霓虹色）

| Token | Dark（默认，Darkline 灵感） | Sepia（护眼纸感） | Light（纯净冷白） |
| :--- | :--- | :--- | :--- |
| `--bg-chrome`（顶栏/侧栏） | `#111214` | `#EDE6D6` | `#F4F5F7` |
| `--bg-canvas`（阅读画布） | `#16171A` | `#F6F1E5` | `#FFFFFF` |
| `--border-subtle` | `#26282E` | `#DDD3BE` | `#E4E7EC` |
| `--text-primary` | `#E4E6EB` | `#362E24` | `#1C1E21` |
| `--text-secondary` | `#8E939E` | `#7A6E5D` | `#606770` |
| `--accent` | `#5B8DEF` | `#9E6B3B` | `#2563EB` |
| `--hl-amber`（高亮底色） | `rgba(245, 180, 65, 0.28)` | `rgba(230, 165, 40, 0.30)` | `rgba(253, 224, 71, 0.45)` |

#### 必备快捷键（Keyboard-First）
- `Ctrl+O`：打开本地 `.epub` 文件（支持直接拖拽 `.epub` 到窗口打开）
- `Ctrl+W` / `Ctrl+Tab`：关闭当前标签 / 切换标签
- `Ctrl+F`：聚焦书内全文搜索面板
- `Ctrl+B`：切换左侧边栏（目录 / 批注 / 搜索）
- `Ctrl+D`：在当前位置添加/移除书签
- `←` / `→` 或 `PageUp` / `PageDown` / `Space`：翻页（分页模式）或滚屏（滚动模式）
- `Ctrl+=` / `Ctrl+-`：增大/减小字号
- `F11`：沉浸全屏阅读（自动隐藏顶栏与状态栏，悬停顶部唤出）
