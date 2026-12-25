# 04 — Zcode 分阶段开发任务单与验收门禁（Milestones M1–M4）

本文档用于直接指挥 **Zcode** 按阶段实现代码。每个 Milestone 完成后**必须停下来交付给 Architect 做对抗审查**，审查通过（零 P0 问题）后再进入下一阶段，避免后期返工。

---

## 0. Zcode 全局编码红线（每个 Milestone 均须遵守）

1. **契约冻结**：严格遵循 `docs/01`–`03` 中定义的目录拓扑、依赖方向、Schema、错误枚举与接口签名；若发现规范存在技术死胡同，先书面提出变更建议，**禁止静默偏离**。
2. **库层零 Panic**：`inkline-core`、`inkline-store`、`inkline-ops` 生产代码严禁出现 `unwrap()`、`expect()`、`todo!()`、`unimplemented!()`、`panic!()`（测试代码除外）。
3. **编译与静态检查门禁**：每个 Milestone 提交前必须满足：
   - `cargo test --workspace` 全绿；
   - `cargo clippy --workspace --all-targets -- -D warnings` 零警告；
   - `cargo fmt --all -- --check` 格式整洁。
4. **测试夹具自给自足**：不依赖外部下载盗版书；在测试代码中提供确定性的 `EpubBuilder` 辅助工具，程序化动态生成 EPUB 2、EPUB 3、含中文 CJK、含嵌套目录、含相对路径图片/CSS、含恶意脚本与路径穿越的测试 `.epub` 字节流。
5. **不修改原始 EPUB**：任何测试都可验证读取前后 `.epub` 文件的 `mtime` 与 `sha256` 绝对不变。

---

## 1. 四阶段里程碑规划

### Milestone 1：Workspace 骨架 + `inkline-core`（解析 / 防御 / 净化 / 文本抽取）
- **产出范围**：
  - 根 `Cargo.toml`（Workspace + 共享依赖与 lints）。
  - `crates/inkline-core` 完整实现：
    - `SafeZipArchive`（带条目数、解压字节上限与膨胀比防 Zip Bomb 流式守卫）；
    - `normalize_epub_path`（Percent-Decoding、斜杠规范、防 `../` 穿越、防 NUL/协议头）；
    - EPUB 2 & EPUB 3 解析器（`container.xml`、`OPF`、DRM 检测、三级 TOC 回退 `nav.xhtml` -> `toc.ncx` -> `spine`）；
    - XHTML / SVG / CSS 白名单净化器 + 主题样式与 Nonce Bridge 注入器；
    - 统一 Unicode 标量偏移的纯文本抽取器（`extract_chapter_text`）与轻量 Markdown 抽取器（`extract_chapter_markdown`）。
- **Definition of Done (DoD)**：
  - 单元测试覆盖 ≥ 20 个用例：标准 EPUB2/EPUB3、嵌套目录、缺 `dc:title` 回退、DRM 检测、中文文件名 Percent-Encoding、相对路径 `../Images/a.png` 解析、Zip Slip (`../../etc/passwd`) 拦截、超大/膨胀比拦截、`<script>`/`onerror`/`javascript:`/SVG `onload`/外链 `<img>` 净化验证、CJK 文本偏移一致性测试。
  - `cargo test -p inkline-core` 与 `clippy` 全绿。

### Milestone 2：`inkline-store`（SQLite WAL + FTS5）+ `inkline-ops`（业务门面）
- **产出范围**：
  - `crates/inkline-store`：
    - SQLite 连接初始化（WAL + `foreign_keys` + `busy_timeout=5000`）与 `user_version` 幂等迁移；
    - `docs/02` 全部 7 张表与触发器实现；
    - 全文检索双引擎路由（≥ 3 字 FTS5 `trigram` + 语法转义；< 3 字中文/英文回退检索）与统一 snippet 生成；
    - 书库、进度、书签、双锚点批注、偏好设置 CRUD。
  - `crates/inkline-ops`：
    - `InklineApp` 完整门面方法（见 `docs/03` 第 1.3 节）；
    - 内存 LRU `EpubArchive` 会话缓存（默认上限 8 本，避免句柄泄漏）；
    - 书 ID 唯一前缀匹配（`< 6` 位或歧义返回明确错误）；
    - Markdown 读书笔记导出（按章节分组、含引用块与批注）。
- **Definition of Done (DoD)**：
  - 集成测试覆盖：全链路导入 → 移动文件重开自动关联原进度/批注 → 中英文 1 字/2 字/3 字+ 搜索及含 FTS 特殊符号（`"`, `*`, `OR`, `(`）搜索不崩溃 → 双线程并发读写 SQLite 不锁死 → 书签与批注完整 CRUD 与 Markdown 导出验证。

### Milestone 3：`inkline-cli` + `inkline-mcp`（命令行与 AI Agent 接口）
- **产出范围**：
  - `crates/inkline-mcp`：stdio 行分隔 JSON-RPC 2.0 MCP Server，完整实现 `docs/03` 第 3.2 节的 8 个工具与严格参数校验 / 字符上限保护；日志强制写 `stderr`。
  - `crates/inkline-cli`：完整实现 `docs/03` 第 2 节全部子命令、`--json` 输出、`--data-dir` 覆盖、规范退出码及 `inkline mcp` 挂载。
- **Definition of Done (DoD)**：
  - 端到端集成测试（通过 `std::process::Command` 实际拉起 `inkline` 二进制）：
    - 测试 CLI 全部子命令的文本模式与 `--json` 模式（JSON 可反序列化且字段对齐契约）；
    - 测试 `inkline mcp` 子进程交互：`initialize` -> `tools/list` -> 依次调用 8 个工具，断言 `stdout` 每一行都是严格合法的 JSON-RPC 2.0，绝无杂散日志输出；验证 `book_read_chapter` 分页截断与 `book_annotation_add` 落库后可被 CLI `notes list` 查到（验证跨端共享数据库）。

### Milestone 4：`apps/desktop`（Tauri v2 + Darkline 极简阅读界面）
- **产出范围**：
  - `apps/desktop/src-tauri`：
    - 注册 `inkline://` 自定义协议（正确兼容 Windows WebView2 `http://inkline.localhost` 与 Unix `inkline://localhost`），强制注入 CSP 响应头与随机 `nonce`；
    - 暴露 `docs/03` 第 4.1 节全部 Tauri IPC Commands；
    - 文件拖拽打开与系统文件选择器接入。
  - `apps/desktop/ui`（Vite + React + TypeScript + 原生 CSS Variables）：
    - **书库视图**：本地导入、封面/无封面优雅排版占位、阅读进度条、搜索筛选、右键移除；
    - **多标签阅读工作区**：Darkline 风格 36px 极简顶栏 + 多 Tab 切换/持久化 + 26px 极静状态栏；
    - **左侧折叠边栏**：嵌套目录树（当前章高亮） / 书签与批注列表（点击跳转与编辑删除，支持一键导出 Markdown） / 全文检索面板（命中片段点击直达章节与位置）；
    - **阅读渲染器（iframe + Bridge Script）**：
      - Dark / Sepia / Light 三套主题即时无刷新切换；
      - 字体族（衬线/无衬线/等宽）、字号、行高、版心宽度实时调节；
      - **滚动模式 + 左右分页模式**双模式切换（键盘翻页与跨章衔接）；
      - 划词弹出极简 5 色高亮 + 批注 + 复制浮条，跨节点安全 `<mark>` 渲染与双锚点回显；
      - 全部约定快捷键（`Ctrl+O/W/Tab/F/B/D`, `Ctrl+/-`, `←/→`, `F11`）。
- **Definition of Done (DoD)**：
  - `cargo check --workspace`、`cargo test --workspace`、`npm run build`（或 `pnpm build`）全绿，Tauri `cargo tauri build --debug`（或 `dev` 启动）在 Windows 上实测跑通；
  - 前端 TypeScript `tsc --noEmit` 零错误。

---

## 2. 给 Zcode 的可直接复制任务指令（Kickoff Prompts）

### M1 启动指令（首轮直接发给 Zcode）
> 请先完整阅读本项目根目录的 `README.md` 及 `docs/01-architecture.md`、`docs/02-core-and-storage.md`、`docs/03-contracts-gui-cli-mcp.md`、`docs/04-zcode-implementation-plan.md`。
>
> 当前仅执行 **Milestone 1（Workspace 骨架 + `inkline-core`）**，不要提前编写 M2–M4 代码。
> 要求：
> 1. 严格遵守所有架构不变量、安全限额、路径归一化、XHTML/SVG/CSS 白名单净化与 Unicode 标量偏移规范；
> 2. 库代码严禁使用 `unwrap()` / `expect()` / `panic!()`；
> 3. 编写程序化 EPUB 测试夹具构造器，补齐至少 20 个覆盖正常/边界/恶意 EPUB 的单元测试；
> 4. 完成后运行 `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --all -- --check`，确保全部通过后汇报改动清单与测试结果，等待 Architect 对抗审查。

### M2 启动指令（M1 审查通过后发给 Zcode）
> Milestone 1 已通过审查。请严格依据 `docs/02-core-and-storage.md` 与 `docs/03-contracts-gui-cli-mcp.md` 实现 **Milestone 2（`inkline-store` + `inkline-ops`）**。
> 重点要求：SQLite WAL + `user_version` 迁移、FTS5 `trigram` + `<3` 字中文/英文回退检索与 FTS 特殊字符安全转义、`InklineApp` 完整公开契约与 LRU 会话缓存、多测试隔离（`INKLINE_DATA_DIR` / `open_at`）及并发读写集成测试。跑通 `cargo test`、`clippy`、`fmt` 后交付审查。

### M3 启动指令（M2 审查通过后发给 Zcode）
> Milestone 2 已通过审查。请严格依据 `docs/03-contracts-gui-cli-mcp.md` 第 2–3 节实现 **Milestone 3（`inkline-cli` + `inkline-mcp`）**。
> 重点要求：CLI 全部子命令与 `--json`/退出码契约；MCP stdio JSON-RPC 2.0 全部 8 个工具与防上下文爆炸截断；`stdout` 严禁输出任何非 JSON-RPC 日志（全部定向 `stderr`）。必须编写真实子进程 E2E 测试并跑通 `cargo test`、`clippy`、`fmt` 后交付审查。

### M4 启动指令（M3 审查通过后发给 Zcode）
> Milestone 3 已通过审查。请严格依据 `docs/01-architecture.md`（ADR-01/06）与 `docs/03-contracts-gui-cli-mcp.md` 第 4 节实现 **Milestone 4（`apps/desktop` Tauri v2 + Darkline 风格极简 UI）**。
> 重点要求：自定义协议 `inkline://` 兼容 Windows WebView2 `http://inkline.localhost`、强 CSP + 随机 `nonce`、Reader Bridge Script（Unicode 标量偏移对齐、跨节点安全 `<mark>` 高亮、双锚点回显、分页/滚动双模式）、Dark/Sepia/Light 主题与多标签持久化。确保 `tsc --noEmit`、前端 build、`cargo test` 与 `clippy` 全绿后交付审查。
