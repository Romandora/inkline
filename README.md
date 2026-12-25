# Inkline — Local-First Native EPUB Reader (Rust + Tauri v2 + CLI + MCP)

> 工作代号：**Inkline**（可随时重命名）。灵感源自 [Darkline](https://github.com/anomalyco/darkline) 的极简本地优先体验与「单核驱动三端（Desktop GUI + CLI + MCP）」工程架构，面向 EPUB 2 / EPUB 3 电子书打造。

## 项目定位与设计哲学

1. **极简本地优先（Local-First）**：无账号、无云端同步强制绑定、零遥测、毫秒级打开；原生支持多标签页阅读、深色 / 护眼米黄（Sepia）/ 浅色三套克制主题、丝滑重排与批注。
2. **无损只读原文件（Non-Destructive）**：绝不修改用户磁盘上的 `.epub` 原始文件；阅读进度、书签、高亮批注与全文索引全部持久化到本地 SQLite（WAL 模式）。
3. **单核三端（One Rust Core, Three Surfaces）**：
   - **Desktop GUI**：基于 Tauri v2 原生窗口 + OS 原生 WebView（Windows WebView2 / macOS WebKit / Linux WebKitGTK），包体 ~10MB，99% 还原 EPUB XHTML/CSS/图片/表格/注音排版。
   - **CLI (`inkline`)**：脚本友好的命令行工具，支持信息查询、目录提取、章节阅读、全文检索、笔记导出（支持 `--json`）。
   - **MCP Server (`inkline mcp`)**：标准 stdio JSON-RPC 2.0 服务，让 AI Agent 可在本地安全检索、阅读与整理你的书籍和批注。
4. **零信任安全默认（Zero-Trust EPUB）**：所有 EPUB 视为不可信输入，在 Rust 侧完成 ZIP 防御、路径归一化与 XHTML 净化，禁止脚本执行与外部跟踪请求。

## 协作分工模式（三角色闭环）

本项目采用 **「架构设计 → 编码实现 → 对抗审查」** 的严格分工闭环：

| 阶段 | 负责角色 | 职责与产出 |
| :--- | :--- | :--- |
| **1. 架构与方案设计** | Architect（Antigravity） | 输出不可含糊的架构蓝图、数据模型、接口契约、安全红线与分阶段任务单（`docs/01`–`04`） |
| **2. 代码实现** | Builder（Zcode） | 严格按 Milestone 与契约实现 Rust Workspace、CLI、MCP、Tauri Desktop，并自测通过所有 DoD |
| **3. 对抗审查（Red-Team）** | Auditor（Antigravity） | 每完成一个 Milestone，独立审计代码并构造恶意/边界用例实测打穿，输出 P0/P1/P2 缺陷单（见 `docs/05`） |

## 架构文档索引

- [`docs/01-architecture.md`](docs/01-architecture.md) — 系统总架构、Cargo Workspace 依赖拓扑、关键架构决策（ADR-01 ~ ADR-06）
- [`docs/02-core-and-storage.md`](docs/02-core-and-storage.md) — EPUB 2/3 解析规范、XHTML 安全净化、SQLite + FTS5（含中文检索策略）、双锚点高亮与主题重排注入
- [`docs/03-contracts-gui-cli-mcp.md`](docs/03-contracts-gui-cli-mcp.md) — `inkline-ops` Rust 服务契约、Tauri IPC 与自定义协议、Darkline 风格 UI 规范、CLI 与 MCP Tool Schema
- [`docs/04-zcode-implementation-plan.md`](docs/04-zcode-implementation-plan.md) — 分阶段 Milestone（M1–M4）、Zcode 编码红线、每阶段可直接复制的 Kickoff Prompt 与 DoD 验收标准
- [`docs/05-adversarial-review-protocol.md`](docs/05-adversarial-review-protocol.md) — 对抗审查协议、7 大攻击面测试矩阵、放行门禁与审计报告模板

## 目标平台与范围（v1 MVP）

- **开发与验收优先平台**：Windows 10/11（x64），代码与路径处理严格保持跨平台兼容（macOS / Linux 可编译运行）。
- **v1 不包含（显式裁剪）**：Web/Wasm 编译目标、移动端（iOS/Android）、DRM 破解、EPUB 原文件编辑回写、云同步、内置 LLM 对话框（AI 能力通过标准 MCP 暴露给外部 Agent）。
