# Inkline — Local-First Native EPUB Reader (Rust + Tauri v2 + CLI + MCP)

> 灵感源自 [Darkline](https://github.com/anomalyco/darkline) 的极简本地优先阅读体验与「单核驱动三端（Desktop GUI + CLI + MCP）」工程架构，面向 EPUB 2 / EPUB 3 电子书打造。

## 核心特性

1. **极简本地优先（Local-First）**：无账号、无云端强制同步、零遥测、毫秒级打开；原生支持多标签页阅读、深色（Dark）/ 护眼米黄（Sepia）/ 浅色（Light）三套克制主题、滚动与分页双模式、双锚点高亮批注与 Markdown 笔记导出。
2. **无损只读原文件（Non-Destructive）**：绝不修改磁盘上的 `.epub` 原文件；阅读进度、书签、高亮批注与全文索引统一存储在本地 SQLite（WAL 模式，FTS5 trigram + 短词回退）。
3. **单核三端（One Rust Core, Three Surfaces）**：
   - **Desktop GUI (`inkline-desktop`)**：Tauri v2 原生窗口 + OS 原生 WebView（Windows WebView2 / macOS WebKit / Linux WebKitGTK），支持双击 `.epub` 关联打开与单实例多标签转发。
   - **CLI (`inkline`)**：脚本友好的命令行工具，支持书库管理、信息与目录提取、章节阅读、全文检索与笔记导出（全命令支持 `--json`）。
   - **MCP Server (`inkline mcp`)**：标准 stdio JSON-RPC 2.0 服务（8 个工具），让 AI Agent 安全检索、阅读并管理你的本地书籍与批注。
4. **零信任安全默认（Zero-Trust EPUB）**：所有 EPUB 视为不可信输入，在 Rust 侧完成 ZIP 炸弹/穿越防御、路径归一化、XHTML/SVG/CSS 深度净化，并在自定义协议层强制独立 per-render CSP `nonce` 与 `frame-ancestors` 隔离。

---

## 快速开始

### 环境要求
- Rust `1.89+`（Cargo Workspace，Edition 2024）
- Node.js `20+`（仅构建桌面前端需要）
- Windows 10/11（WebView2 运行时，系统默认自带）

### 1. 运行桌面端

首次运行前安装前端依赖并构建静态资源：
```powershell
npm --prefix apps/desktop/ui install
npm --prefix apps/desktop/ui run build
```

**直接运行独立桌面程序（内嵌前端，无需启动 Vite）**：
```powershell
cargo run -p inkline-desktop --release --features custom-protocol
```

**开发模式（自动启动 Vite 热重载 + Tauri 窗口）**：
```powershell
cd apps\desktop\src-tauri
..\ui\node_modules\.bin\tauri dev
```

**构建 Windows 安装包（`.exe` / `.msi`，自动注册 `.epub` 文件关联）**：
```powershell
cd apps\desktop\src-tauri
..\ui\node_modules\.bin\tauri build
```
构建产物位于 `target/release/bundle/nsis/` 与 `target/release/bundle/msi/`。安装后右键任意 `.epub` 文件 → **打开方式** → **Inkline（始终）** 即可设为默认阅读器。

### 2. 使用 CLI (`inkline`)

```powershell
# 编译 CLI
cargo build -p inkline-cli --release

# 常用命令（支持传本地 .epub 路径或已入库书 ID / 唯一前缀）
inkline library list
inkline info path\to\book.epub
inkline toc path\to\book.epub
inkline read path\to\book.epub -c 0 --format markdown
inkline search path\to\book.epub "关键词" --json
inkline notes list <book_id>
inkline notes export <book_id> -o notes.md
```

### 3. 接入 MCP Server (`inkline mcp`)

在支持 stdio MCP 的客户端（如 Claude Desktop / Cursor / Antigravity）中添加配置：

```json
{
  "mcpServers": {
    "inkline": {
      "command": "C:\\path\\to\\inkline.exe",
      "args": ["mcp"]
    }
  }
}
```

暴露的 8 个工具：`library_list`、`book_info`、`book_toc`、`book_read_chapter`、`book_search`、`book_annotations_list`、`book_annotation_add`、`book_export_notes`。

### 4. 运行全量测试与代码检查

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
npm --prefix apps/desktop/ui run build
```

---

## 协作分工模式（三角色闭环）

本项目采用 **「架构设计 → 编码实现 → 对抗审查」** 的严格分工闭环：

| 阶段 | 负责角色 | 职责与产出 |
| :--- | :--- | :--- |
| **1. 架构与方案设计** | Architect（Antigravity） | 输出不可含糊的架构蓝图、数据模型、接口契约、安全红线与分阶段任务单（`docs/01`–`04`） |
| **2. 代码实现** | Builder（Zcode） | 严格按 Milestone 与契约实现 Rust Workspace、CLI、MCP、Tauri Desktop，并自测通过所有 DoD |
| **3. 对抗审查（Red-Team）** | Auditor（Antigravity） | 每完成一个 Milestone，独立审计代码并构造恶意/边界用例实测打穿，输出 P0/P1/P2 缺陷单（见 `docs/05`） |

## 架构文档与审查归档

- [`docs/01-architecture.md`](docs/01-architecture.md) — 系统总架构、Cargo Workspace 依赖拓扑、关键架构决策（ADR-01 ~ ADR-06）
- [`docs/02-core-and-storage.md`](docs/02-core-and-storage.md) — EPUB 2/3 解析规范、XHTML 安全净化、SQLite + FTS5（含中文检索策略）、双锚点高亮与主题重排注入
- [`docs/03-contracts-gui-cli-mcp.md`](docs/03-contracts-gui-cli-mcp.md) — `inkline-ops` Rust 服务契约、Tauri IPC 与自定义协议、Darkline 风格 UI 规范、CLI 与 MCP Tool Schema
- [`docs/04-zcode-implementation-plan.md`](docs/04-zcode-implementation-plan.md) — 分阶段 Milestone（M1–M4）、Zcode 编码红线、Kickoff Prompt 与 DoD 验收标准
- [`docs/05-adversarial-review-protocol.md`](docs/05-adversarial-review-protocol.md) — 对抗审查协议、7 大攻击面测试矩阵、放行门禁与审计报告模板
- `docs/reviews/` — [M1](docs/reviews/M1-review.md) / [M2](docs/reviews/M2-review.md) / [M3](docs/reviews/M3-review.md) / [M4](docs/reviews/M4-review.md) 全部四轮红队审查闭环报告

## 目标平台与范围（v1）

- **开发与验收优先平台**：Windows 10/11（x64），代码与路径处理严格保持跨平台兼容（macOS / Linux 可编译运行）。
- **v1 不包含（显式裁剪）**：Web/Wasm 编译目标、移动端（iOS/Android）、DRM 破解、EPUB 原文件编辑回写、云同步、内置 LLM 对话框（AI 能力通过标准 MCP 暴露给外部 Agent）。

## License

[MIT](LICENSE)
