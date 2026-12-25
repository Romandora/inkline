# 01 — 系统架构蓝图与关键决策（ADR）

## 1. 架构目标与核心不变量

Inkline 借鉴 Darkline 的核心工程哲学：**把全部业务逻辑收口到一个纯 Rust 核心引擎中，GUI、CLI、MCP 只是零业务逻辑的薄适配层**。

任何阶段的代码都必须守住以下 **6 条架构不变量（Invariants）**：

1. **原文件绝对不可变**：任何模块都不得以写模式打开用户的 `.epub` 文件。
2. **依赖单向无环**：`core` 不依赖 `store`；`ops` 编排 `core` + `store`；`cli` / `mcp` / `desktop` 只能调用 `ops` 与 `core` 的公开类型，严禁跨层直接拼装 SQL 或直接操作 ZIP。
3. **零临时解压目录**：EPUB 资源按需从 ZIP 流式读取并缓存于内存 LRU，严禁将整本书解压到系统 `%TEMP%` 目录（避免磁盘泄漏、大书卡顿与路径穿越攻击面）。
4. **不可信内容必须先净化再渲染**：任何进入 WebView 的 XHTML/SVG 必须经过 Rust 侧白名单净化与严格 CSP 限制，阻断 `<script>`、`javascript:`、`on*` 事件与外链网络请求。
5. **跨端状态一致性**：桌面端、CLI、MCP 共用同一本地 SQLite 数据库（WAL 模式 + `busy_timeout`），避免多进程并发锁死。
6. **库代码零 Panic**：`inkline-core`、`inkline-store`、`inkline-ops` 禁止对外部输入使用 `unwrap()` / `expect()` / `panic!()`，所有错误必须返回结构化 `InklineError`。

---

## 2. Cargo Workspace 目录与依赖拓扑

```text
inkline/
├── Cargo.toml                      # Workspace 根配置，统一管理依赖版本与 lints
├── docs/                           # 架构、契约、任务单与对抗审查文档
├── fixtures/                       # 测试用合法与边界 EPUB 样例（单元测试自动生成/加载）
├── crates/
│   ├── inkline-core/               # 纯 Rust：EPUB 2/3 解析、ZIP 防御、资源流、XHTML 净化、文本抽取
│   ├── inkline-store/              # 纯 Rust：SQLite (WAL) Schema、迁移、书库/进度/批注 CRUD、FTS5 索引
│   ├── inkline-ops/                # 纯 Rust：用例编排层（BookService / LibraryService / SearchService / AnnotationService）
│   ├── inkline-cli/                # Rust 二进制：CLI 入口 + 子命令（支持 --json），同时挂载 `inkline mcp`
│   └── inkline-mcp/                # 纯 Rust 库：MCP Server（stdio JSON-RPC 2.0），供 CLI `inkline mcp` 启动
└── apps/
    └── desktop/
        ├── src-tauri/              # Tauri v2 Rust 宿主：窗口、IPC Command、自定义协议 `inkline://`
        └── ui/                     # 极简前端（Vite + React + TypeScript + CSS Variables，零重型 UI 框架）
```

### 依赖 DAG（强制约束）

```mermaid
flowchart TD
    GUI["apps/desktop (Tauri v2 + UI)"] --> OPS["inkline-ops"]
    CLI["inkline-cli"] --> OPS
    CLI --> MCP["inkline-mcp"]
    MCP --> OPS
    OPS --> CORE["inkline-core"]
    OPS --> STORE["inkline-store"]
    STORE --> CORE
```

- `inkline-core`：**零数据库依赖、零 UI 依赖、零网络依赖**。输入为文件路径或 `Read + Seek`，输出为领域模型与净化后的字节流。
- `inkline-store`：仅依赖 `inkline-core` 的值类型（`BookId`、`BookMetadata`、`SpineItem`、`Anchor` 等）和 `rusqlite`（bundled SQLite + FTS5）。
- `inkline-ops`：唯一对外暴露完整业务用例的门面（Facade），负责协调「打开书籍 → 计算 SHA-256 → 写入/更新书库 → 按需建索引 → 读写进度与批注」。
- `inkline-cli` & `inkline-mcp`：仅做参数解析、JSON/文本格式化与 MCP 协议封包；**不得包含业务逻辑**。
- `apps/desktop/src-tauri`：管理 Tauri 窗口生命周期、已打开书籍的 `Arc<BookSession>` 缓存表、IPC 转发与 `inkline://` 协议资源响应。

---

## 3. 关键架构决策记录（ADR）

### ADR-01：混合原生路线（Pure Rust Core + Tauri v2 原生 WebView）
- **背景**：Darkline 处理 PDF（固定画布，适合纯 GPU 光栅化），而 EPUB 本质是打包的 XHTML + CSS + SVG + 字体 + 图片 + CJK 排印。
- **决策**：核心全部用 Rust 编写；桌面端采用 **Tauri v2**，复用操作系统原生 WebView（Windows 为系统自带 WebView2）渲染章节 XHTML 与极简 UI 壳层。
- **收益**：安装体积 ~10MB、内存远低于 Electron、EPUB2/3 排版还原度 99%、Zcode 可在合理周期内稳定交付。
- **Windows 关键坑点（强制注意）**：
  - 在 Tauri v2 中，自定义协议 `inkline://` 在 **Windows WebView2** 下会被映射为 `http://inkline.localhost/...`（而 macOS/Linux 为 `inkline://localhost/...`）。
  - 因此：
    1. 章节内容通过独立的 `<iframe sandbox="allow-same-origin allow-scripts" src="...">` 加载自定义协议 URL，**禁止**将章节 HTML 直接 `innerHTML` 塞进主 App DOM（防止书籍 CSS 污染壳层 UI，且保留相对路径图片/字体自动解析能力）。
    2. 前端不得硬编码 `inkline://localhost`，必须通过 Tauri 提供的 `convertFileSrc` 思路或后端统一返回当前平台的 `protocol_origin`（Windows: `http://inkline.localhost`，Unix: `inkline://localhost`），保证章节内相对路径（如 `../Images/cover.jpg`、`../Styles/main.css`）由浏览器按同源相对解析自动命中自定义协议！
    3. 为什么 iframe 需要 `allow-scripts`？**不是为了执行书籍脚本**（书籍脚本已被 Rust 净化器彻底剥离），而是为了让 Inkline 自己注入的一小段受控 **Reader Bridge Script** 运行在 iframe 内，处理：分页列宽计算、滚轮/键盘翻页、文字选中上报、高亮 DOM 渲染与定位点击回传。通过严格的 `Content-Security-Policy` 搭配一次性随机 `nonce`（`script-src 'nonce-<random>'`），确保**只有** Inkline 注入的桥接脚本能运行，任何漏网内联脚本都无法执行！

### ADR-02：本地 SQLite（WAL）+ 单库多端共享
- **决策**：使用 `rusqlite`（开启 `bundled` 特性，避免用户机器缺少系统 SQLite 或 FTS5 支持），数据目录遵循 OS 标准：
  - Windows: `%APPDATA%\Inkline\inkline.db`
  - macOS: `~/Library/Application Support/Inkline/inkline.db`
  - Linux: `~/.local/share/inkline/inkline.db`
  - 同时支持环境变量 `INKLINE_DATA_DIR` 覆盖（**极其关键**：用于自动化测试隔离、CLI 脚本隔离与对抗审查沙箱！）。
- **并发策略**：启动连接必设 `PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;`，支持 GUI 打开阅读的同时，CLI 或 MCP 并发检索/添加笔记不报 `SQLITE_BUSY`。

### ADR-03：书籍身份标识（Content SHA-256 `BookId`）
- **决策**：每本 EPUB 的主键 `BookId` 为文件内容的 **SHA-256 十六进制哈希（64 字符小写）**，而非文件路径或 OPF `dc:identifier`（现实中大量盗版/自制 EPUB 的 `dc:identifier` 重复或为空）。
- **好处**：
  - 书籍移动文件夹后重新打开，自动关联回原有进度、书签与所有批注，同时更新 `file_path`。
  - 天然去重，CLI/MCP/GUI 均可通过 `book_id`（支持前 8 位以上唯一前缀匹配）或文件路径精准定位同一本书。

### ADR-04：双锚点定位（W3C Web Annotation 混合锚点）
- **背景**：纯 EPUB CFI 在不同渲染引擎或 DOM 净化前后极易失效；纯字符偏移在段落微调时脆弱。
- **决策**：高亮与书签采用 **Spine Index + 文本偏移 + 上下文三元组（Exact + Prefix + Suffix）** 的双保险锚点：
  - 主定位：`spine_index` + 章节纯文本 UTF-16/Unicode 标量偏移区间 `[start_char, end_char)`（统一约定为 **Unicode 标量值索引 `char_offset`**，消除 Rust UTF-8 字节索引与 JS UTF-16 码元索引不一致的经典 CJK Bug！）。
  - 容错重锚：`quote_exact`（选中文本）+ `quote_prefix`（前 32 字符）+ `quote_suffix`（后 32 字符）。当偏移因净化微调失配时，在上下文窗口内精确匹配并自愈。

### ADR-05：中文友好的全文检索（SQLite FTS5 `trigram` + 短词回退）
- **背景**：SQLite 默认 FTS5 分词器 `unicode61` 按空格分词，对中文/日文几乎完全失效（搜「架构」搜不到「系统架构设计」）。
- **决策**：
  - 索引表采用 FTS5 `tokenize = 'trigram'`，对长度 ≥ 3 字符的中英文子串实现毫秒级原生倒排检索。
  - 当用户输入查询长度 **< 3 个字符**（例如搜中文 1~2 字「暗黑」「架构」或英文缩写「AI」）时，`inkline-store` 自动降级走按书过滤的 `LIKE`（带 ESCAPE 转义）或 `instr` 扫描，并保持返回结构与高亮片段格式完全一致。
  - **异步/按需建索引**：导入书架时不阻塞打开阅读，优先立即渲染首章，索引在后台线程或首次搜索时完成并记录 `indexed_at`。

### ADR-06：前端极简主义（Darkline 视觉气质）
- **决策**：`apps/desktop/ui` 使用 `Vite + React 18/19 + TypeScript`，**不引入** Ant Design / MUI / Chakra 等重型组件库，仅用精简原生 CSS 变量系统实现 Darkline 风格的克制、冷峻、高信息密度但零干扰阅读界面。
- **状态归属**：前端只持有纯视图状态（当前打开的 Tabs、侧边栏折叠态、选区浮层坐标）；所有持久化数据（进度、批注、书库、偏好设置）一律走 Tauri IPC 读写 Rust 后端。

---

## 4. 数据流全景

### 4.1 打开并阅读一本书（Desktop GUI）
```mermaid
sequenceDiagram
    participant UI as Desktop UI (React)
    participant Tauri as Tauri Host (Rust)
    participant Ops as inkline-ops
    participant Core as inkline-core (ZIP + Sanitizer)
    participant DB as inkline-store (SQLite)

    UI->>Tauri: invoke("open_book", { path })
    Tauri->>Ops: open_book(path)
    Ops->>Core: compute_sha256 + parse_epub_metadata_toc_spine
    Ops->>DB: upsert_book + get_reading_progress
    Ops-->>Tauri: BookOpenResult { book, toc, spine, progress, protocol_origin }
    Tauri->>Tauri: 缓存 Arc<EpubArchive> 到 SessionPool (LRU)
    Tauri-->>UI: 返回书籍元信息与当前 spine_index
    UI->>Tauri: <iframe src="{origin}/book/{book_id}/chapter/{spine_index}">
    Tauri->>Core: 读取原始 XHTML → 净化 → 注入主题 CSS + Nonce Bridge JS
    Tauri-->>UI: HTTP 200 (Content-Type: text/html; charset=utf-8 + CSP Header)
    Note over UI: iframe 内相对路径图片/CSS 自动请求 {origin}/book/{book_id}/asset/{rel_path}
```

### 4.2 AI Agent 通过 MCP 读取与检索书籍
```mermaid
sequenceDiagram
    participant Agent as External AI Agent
    participant MCP as inkline mcp (stdio JSON-RPC)
    participant Ops as inkline-ops
    participant DB as SQLite (WAL)
    participant Core as inkline-core

    Agent->>MCP: tools/call: book_search { book_id, query }
    MCP->>Ops: search_book(book_id, query, limit)
    Ops->>DB: 确保已建索引 → FTS5 trigram / short-query 查询
    DB-->>Ops: Vec<SearchHit> (含 spine_index, chapter_title, snippet)
    Ops-->>MCP: 结构化结果
    MCP-->>Agent: JSON-RPC Result
    Agent->>MCP: tools/call: book_read_chapter { book_id, spine_index, max_chars }
    MCP->>Ops: read_chapter_text(book_id, spine_index, offset, max_chars)
    Ops->>Core: 读取并提取纯文本/轻量 Markdown（带字符截断防爆上下文）
    Ops-->>MCP: ChapterTextSlice
    MCP-->>Agent: JSON-RPC Result
```

---

## 5. 推荐 Rust 依赖选型（最小、成熟、无 C 工具链噩梦）

> 遵循最小依赖原则，优先纯 Rust crate，确保 Windows `msvc` 环境下 `cargo build` 一次过、无 OpenSSL / 系统库链接地狱。

| 职责 | 推荐 Crate | 选用理由 |
| :--- | :--- | :--- |
| ZIP 读取 | `zip`（仅启用 `deflate` / `bzip2` / `zstd` 必要特性） | 纯 Rust 成熟实现，支持按 entry 流式读取与大小校验 |
| XML 解析（OPF/NCX/container） | `roxmltree` | 纯 Rust、零拷贝、防 XXE（不支持外部实体展开） |
| HTML 解析与净化 | `lol_html` 或 `html5ever` + `scraper` / `ammonia` | 详见 `02-core-and-storage.md`：推荐 `kuchikiki` / `scraper` + 明确白名单净化器，或 `ammonia` + 自定义后处理 |
| 哈希 | `sha2` | 纯 Rust SHA-256 计算 `BookId` |
| SQLite + FTS5 | `rusqlite`（`features = ["bundled", "modern_sqlite"]`） | 内置最新版 SQLite 含 FTS5 trigram，Windows 零外部 DLL 依赖 |
| 序列化 | `serde`, `serde_json` | 全项目统一契约序列化 |
| 错误定义 | `thiserror` | 库层清晰枚举错误 |
| CLI 解析 | `clap`（`derive`） | 成熟、易生成 `--help` |
| 路径规范化 | `dirs`（或 `directories`）+ 自研纯逻辑虚拟路径归一化 | 跨平台数据目录 + 严格 ZIP 内路径防穿越 |
| 桌面壳层 | `tauri` v2（`tauri-plugin-dialog`） | 仅按需引入文件选择对话框，拒绝多余插件 |
| 日志 | `tracing`, `tracing-subscriber` | 结构化日志；**注意 MCP 模式下日志必须全部写 `stderr`，严禁污染 `stdout`！** |
