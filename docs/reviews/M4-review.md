# Milestone 4 对抗审查报告（Red-Team Audit）+ M3-01~03 复验

- **审查对象**：M3-01 ~ M3-03 回归修复 + Milestone 4（`apps/desktop/src-tauri` + `crates/inkline-ops/src/bridge.rs` + `apps/desktop/ui`）
- **M3-01 ~ M3-03 复验结论**：**PASS（M3 正式清零关闭）**
- **M4 审查结论**：**PASS（Round 2 复审全部清零：M4-01 ~ M4-08 均已修复并验证关闭；M1–M4 全里程碑正式验收通过）**
- **自动化验证**：
  - 既有门禁：`cargo test --workspace`（全量通过：`inkline-core` 58 + `inkline-store` 9 + `inkline-ops` 32 + `inkline-ops` bridge jsdom 4 + `inkline-mcp` 10 + `inkline-cli` 7 + `inkline-desktop` 6）、`cargo clippy --workspace --all-targets -- -D warnings`（0 warnings）、`cargo fmt --all -- --check`（clean）、前端 `tsc --noEmit` 与 `vite build`（双 0 错，产物 270.83 kB JS / 15.36 kB CSS）。
  - 静态安全与架构红线扫描：`apps/desktop/src-tauri/src/*.rs` 生产代码零 `unwrap()` / `expect()` / `panic!()` / `unsafe` / `#[allow]`；`apps/desktop/ui/src/**/*.{ts,tsx}` 零 `dangerouslySetInnerHTML` / `innerHTML` / `eval` / `new Function` / `window.open`；依赖 DAG 严格合规（`inkline-desktop` 仅依赖 `inkline-core` + `inkline-ops`，零 `inkline-store` / `rusqlite`）。
  - 独立红队实测：
    1. **M3-01~03 实进程 E2E 复验**：直接驱动 `target/debug/inkline.exe` 全部通过（`m3_01_ok: true`, `m3_02_ok: true`, `m3_03_ok: true`）。
    2. **M4-01 jsdom 实测复现**：加载真实 `BRIDGE_SCRIPT` 并模拟 `Reader.tsx#L172-L174` 的 `bridge:ready` 处理逻辑，实测触发 **无限 `bridge:ready` ↔ `host:apply-settings` 乒乓死循环**（10 次即达防护上限，`{"readyCount":10,"applyCount":9,"infiniteLoopConfirmed":true}`）。

---

## 1. 亮点与合规肯定

尽管存在 3 个 P0 运行时阻断项，M4 的整体架构与安全基本功非常扎实：
- **安全纵深防御到位**：`protocol.rs` 实现了每次章节渲染独立 CSPRNG `nonce`（`Uuid::new_v4()`）、严格 `CSP`（`default-src 'none'; script-src 'nonce-...'`）+ `frame-ancestors` + `X-Content-Type-Options: nosniff` + `Referrer-Policy: no-referrer`；非章节资源统一附带 `Content-Security-Policy: sandbox`；主窗口外请求一律 `403`；`cmd_export_annotations_markdown_to` 主动拒绝写入 `.epub` 路径，守住「永不修改原 EPUB」不变量。
- **Reader Bridge 实现水准很高**：`crates/inkline-ops/src/bridge.rs` 逐字对齐 `inkline-core::text` 的 Unicode 标量寻址规则，使用 `splitText` 跨节点安全包裹 `<mark>`（避开 `surroundContents` 跨元素崩溃），并自带 jsdom 自动化测试 `apps/desktop/ui/tests/bridge-check.mjs`。
- **Darkline 视觉与信息架构还原精准**：三套主题色板、衬线/无衬线/等宽字体栈、三段极简顶栏、左侧四 tab 边栏、沉浸模式与右键/选中浮层全部到位，零重型 UI 库膨胀。

---

## 2. 发现清单（按严重度排序）

| 编号 | 级别 | 攻击面 | 文件与行号 | 缺陷描述 | 复现方式 / 实测证据 | 修复建议 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **M4-01** | **P0** | D（GUI 运行时死循环 / 100% CPU） | `crates/inkline-ops/src/bridge.rs#L607, #L692`<br>`apps/desktop/ui/src/components/Reader.tsx#L172-L186` | **每打开任意章节即陷入 `bridge:ready` ↔ `host:apply-settings` 无限乒乓死循环**：`bridge.rs` 在 `relayout()` 末尾无条件发送 `bridge:ready`（L607），而 `applySettings()` 末尾无条件调用 `relayout()`（L692）。同时 `Reader.tsx` 在 `case 'bridge:ready'` 中无条件调用 `tellFrame.applySettings(...)` 与 `tellFrame.renderAnnotations(...)`（L174-L175），未判断 `!readyRef.current`。导致首帧加载后形成 `init() -> relayout() -> bridge:ready -> host:apply-settings -> applySettings() -> relayout() -> bridge:ready -> ...` 死循环，持续 100% CPU、反复拆建全部 `<mark>` 批注并重置排版。 | **独立 jsdom 实测复现**：直接提取 `BRIDGE_SCRIPT` 并按 `Reader.tsx#L172-L174` 响应 `bridge:ready`，立刻打满上限：`{"readyCount":10,"applyCount":9,"infiniteLoopConfirmed":true}`。 | 双端根治：<br>1. `bridge.rs` 仅在首次初始化完成时发送一次 `bridge:ready`；后续因 `applySettings` 或 `resize` 触发的 `relayout()` 改为上报 `bridge:progress`（或独立布局更新事件），不得重发 `bridge:ready`；<br>2. `Reader.tsx` 在 `case 'bridge:ready'` 中用 `if (!readyRef.current)` 守卫初始化调用（切章重置 `readyRef.current = false`），杜绝任何二次重入。 |
| **M4-02** | **P0** | D（Tauri v2 ACL 权限缺失） | `apps/desktop/src-tauri/capabilities/default.json#L6-L12`<br>`apps/desktop/ui/src/App.tsx#L633` | **导出 Markdown 笔记在运行时必被 Tauri v2 ACL 拦截报错**：`App.tsx#L633` 调用 `@tauri-apps/plugin-dialog` 的 `saveDialog(...)`，但 `capabilities/default.json` 权限白名单仅配置了 `"dialog:allow-open"`，漏配 `"dialog:allow-save"`。用户在桌面端点击「导出 Markdown」时会被 Tauri 权限层直接拒绝（`dialog.save not allowed`）。 | 静态契约核对确认：`capabilities/default.json` 仅 5 项权限，无 `dialog:allow-save`。 | 在 `apps/desktop/src-tauri/capabilities/default.json` 的 `permissions` 数组中补加 `"dialog:allow-save"`。 |
| **M4-03** | **P0** | D / C（已删文件无法移出书库） | `apps/desktop/src-tauri/src/commands.rs#L52-L57`<br>`apps/desktop/ui/src/App.tsx#L675` | **原 `.epub` 文件被移动或删除后，桌面端永久无法移除该僵尸书籍**：`cmd_remove_book` 在删除前先调用 `host.app.get_book(&book_id)`（L53），而 `get_book` 会打开并哈希磁盘上的 `.epub` 文件。当文件已不存在或损坏时，`cmd_remove_book` 直接返回 `file_not_found` / `invalid_epub`，用户再也无法从书库里清理这条记录。此外，移除当前正在阅读的书籍时，`App.tsx#L675`（`onRemoved`）未关闭对应已打开标签页，切回阅读页会留存失效标签。 | 代码链路追踪确认：`commands.rs#L53` → `InklineApp::get_book` → `open_and_verify` 强依赖磁盘文件存在；且 `Library.tsx` `onRemoved()` 未回传 `bookId` 给 `App.tsx` 关闭标签页。 | 1. 让 `InklineApp::remove_book(&self, book_id: &str)` 返回 `Result<String, InklineError>`（已解析的完整 `book_id`）或提供纯 SQLite 解析方法，使 `cmd_remove_book` 全程不触碰磁盘文件并正确调用 `host.forget(&full_id)`；<br>2. `Library` 的 `onRemoved` 回调传入被删 `bookId`，`App.tsx` 同步调用 `closeTab(bookId)`。 |
| **M4-04** | **P1** | D（核心阅读交互断裂） | `apps/desktop/ui/src/components/Reader.tsx#L128-L187, #L244-L256`<br>`apps/desktop/ui/src/App.tsx#L200-L218` | **同章内跳转完全失效**：`Reader.tsx` 仅在 `case 'bridge:ready'` 中执行 `tellFrame.jumpTo(...)`。当目标位置位于**当前已打开章节**（`spineIndex` 不变）时，`src` 不变、iframe 不会重载、`bridge:ready` 不会重发，且组件缺少监听 `tab.pending` 的 `useEffect`。结果：在当前章内点击搜索结果、书签、批注定位、目录二级 `#fragment` 或章内脚注链接全部毫无反应。 | 代码追踪确认：`Reader.tsx` 只有 `settings`（L245）和 `annotations`（L252）两个在线同步 `useEffect`，遗漏 `tab.pending`。 | 在 `Reader.tsx` 增加依赖 `[protocolOrigin, tab.bookId, tab.pending, onRestored]` 的 `useEffect`：当 `readyRef.current && tab.pending` 时，直接调用 `tellFrame.jumpTo(frame, protocolOrigin, tab.pending)` 并调用 `onRestored(tab.bookId)` 消费掉 `pending`。 |
| **M4-05** | **P1** | A / B（协议路径二次解码） | `apps/desktop/src-tauri/src/protocol.rs#L52, #L79, #L112` | **含 `#` 或 `%XX` 的非章节资源（图片/CSS/字体）被二次 percent-decode 导致 HTTP 404**：`address(uri)`（L112）先调用 `normalize_epub_path` 做了一次 percent-decode（例如 `OEBPS/Images/fig%231.png` → `OEBPS/Images/fig#1.png`）；随后 `serve()`（L79）把已解码的 `path` 传给 `state.app.read_book_asset(&book_id, &path)`，而 `assets::read_asset` 内部再次调用 `normalize_epub_path`，把 `#1.png` 当成 URL fragment 截断，最终查找 `OEBPS/Images/fig` 返回 `404`。 | 代码链路追踪确认：`protocol.rs#L112` 解码一次 + `assets.rs#L170` 解码第二次（含 `%2525` 或 `#` 的合法 ZIP 文件名必现 404）。 | 在 `InklineApp` 暴露 `read_book_asset_canonical(&self, book_id: &str, canonical_path: &str)`（直调 `assets::read_canonical_asset`，跳过二次 URL 解码），并在 `protocol.rs#L79` 改用该方法。 |
| **M4-06** | **P1** | D（快捷键焦点吞噬） | `crates/inkline-ops/src/bridge.rs#L810-L820`<br>`apps/desktop/ui/src/App.tsx#L521-L572` | **点击正文后全部全局快捷键失效**：章节运行在跨源 `<iframe>` 中，键盘事件不会冒泡至主窗口。而 `bridge.rs#L811` 直接忽略了所有 `ctrlKey`/`metaKey`/`altKey` 组合键及 `F11`（`if (event.ctrlKey \|\| event.metaKey \|\| event.altKey) return;`），导致用户只要点击或选中过正文，`Ctrl+O/W/Tab/F/B/D`、`Ctrl+/-`、`F11` 全部失灵。 | 代码审查确认：`bridge.rs#onKeyDown` 仅转发翻页键，未向宿主转发全局快捷键。 | 在 `bridge.rs#onKeyDown` 捕获契约定义的全局快捷键（`Ctrl/Cmd` + `o/w/Tab/f/b/d/+/-/=` 及 `F11`），调用 `event.preventDefault()` 并 `post('bridge:shortcut', { key, ctrl, shift, meta })`，由 `Reader.tsx` / `App.tsx` 统一复用同一套快捷键分发器执行。 |
| **M4-07** | **P1** | B / D（SVG 封面破图） | `apps/desktop/src-tauri/src/commands.rs#L187-L196`<br>`apps/desktop/ui/src/components/Library.tsx#L28` | **SVG 格式书籍封面在书库网格中无法渲染**：`cmd_read_book_cover` 丢弃了 `cover.mime_type` 仅返回裸字节流，`Library.tsx#L28` 用 `new Blob([buffer])` 构造无 MIME 类型的 Blob URL。WebView2/Chromium 对无类型 Blob 不会嗅探为 `image/svg+xml`，导致 EPUB 常见的 SVG 封面显示破图。 | 代码审查确认：`commands.rs#L194` 丢弃 `mime_type`，`Library.tsx#L28` 未传 `{ type }`。 | `cmd_read_book_cover` 连同 `mime_type` 一起返回（例如返回 `Option<CoverPayload>` `{ mime_type, bytes }` 或通过自定义响应头传递 `Content-Type`），`Library.tsx` 构造 `new Blob([bytes], { type: mimeType })`。 |
| **M4-08** | **P2** | D（UI 细节缺陷 ×3） | 1. `apps/desktop/ui/src/components/TopBar.tsx#L94`<br>2. `apps/desktop/ui/src/components/Reader.tsx#L298, #L324, #L348, #L370`<br>3. `apps/desktop/ui/src/App.tsx#L634` | 三处轻量 UI 瑕疵：<br>1. 顶栏「侧栏」按钮的高亮态错误绑定了 `immersive` 而非 `sidebar.open`（`TopBar.tsx#L94`）；<br>2. 点击高亮/批注/复制后调用 `window.getSelection()?.removeAllRanges()` 清的是宿主窗口选区而非 iframe 内选区，正文蓝色选中态会残留；<br>3. 导出 Markdown 的默认文件名 `defaultPath: `${active.book.summary.title}.md`` 未过滤 Windows 非法文件名字符（`\ / : * ? " < > \|`），书名含冒号或斜杠时系统保存框可能报错。 | 代码审查逐行确认。 | 1. 将 `sidebarOpen` 传入 `TopBar` 绑定到「侧栏」按钮 `.active`；<br>2. 增加 `host:clear-selection`（或在 `bridge.rs` 收到 `host:render-annotations` 时清选区）清除 iframe 选区；<br>3. `defaultPath` 先用正则把 `[\\/:*?"<>\|]` 替换为 `-` 并裁剪首尾空格与句点。 |

---

## 3. 架构契约与依赖合规核验

- [x] M3-01 ~ M3-03 全部修复并通过实进程复验（**M3 正式 PASS**）
- [x] Workspace 依赖 DAG 严格合规（`inkline-desktop` 仅依赖 `inkline-core` + `inkline-ops`，零 `inkline-store` / `rusqlite`）
- [x] 生产代码零 `unwrap()` / `expect()` / `panic!()` / `unsafe` / `#[allow]`，前端零 `dangerouslySetInnerHTML` / `innerHTML` / `eval` / `window.open`
- [x] 自定义协议 CSP / per-render nonce / `frame-ancestors` / 资源 `sandbox` / 非破坏性写入守卫全部达标
- [x] **M4 Round 2 复审全部清零（0 P0 / 0 P1 / 0 P2）→ 签发最终 PASS，Inkline v1 全里程碑验收通过**

---

## 5. Round 2 复审结论（最终签发 PASS）

- **复审状态**：**PASS（M4-01 ~ M4-08 全部关闭，无新增回归，项目 M1–M4 全部验收通过）**
- **全量门禁复跑结果**：
  - `cargo test --workspace`：**128 passed / 0 failed**（`inkline-core` 58 + `inkline-store` 9 + `inkline-ops` 7 单元 + 25 集成 + 4 bridge jsdom + `inkline-mcp` 10 + `inkline-cli` 7 + `inkline-desktop` 8）。
  - `cargo clippy --workspace --all-targets -- -D warnings`：**0 warnings**。
  - `cargo fmt --all -- --check`：**clean**。
  - 前端：`tsc --noEmit`（0 错）+ `vite build`（0 错，产物 271.72 kB JS / 15.36 kB CSS）。
- **逐项复验清单**：
  - **M4-01 [已关闭]**：`crates/inkline-ops/src/bridge.rs#L608-L618` 以 `readySent` 保证 `bridge:ready` 仅首次发射一次，后续 `applySettings`/`resize` 改为 `reportProgress()`；`apps/desktop/ui/src/components/Reader.tsx#L179` 增加 `if (readyRef.current) break;` 守卫。独立 jsdom 实测回归从 `readyCount=10 (infiniteLoopConfirmed=true)` 变为 `{"readyCount":1,"applyCount":1,"infiniteLoopConfirmed":false}`，`bridge-check.mjs#L387-L399` 已补齐回归断言。
  - **M4-02 [已关闭]**：`apps/desktop/src-tauri/capabilities/default.json#L12` 已补加 `"dialog:allow-save"`。
  - **M4-03 [已关闭]**：`crates/inkline-ops/src/app.rs#L149-L156` 新增 `remove_book_resolved`（纯 SQLite 解析，不碰磁盘文件），`commands.rs#L60-L64` 改用该方法并调用 `host.forget(&full_id)`；`Library.tsx#L93` + `App.tsx#L703-L706` 同步 `closeTab(removedId)`；`tests.rs#L782-L807` 新增实测用例验证删盘后仍可按前缀移除并清缓存。
  - **M4-04 [已关闭]**：`Reader.tsx#L271-L276` 新增监听 `tab.pending` 的 `useEffect`（声明位于重置 `readyRef.current = false` 的 `[src]` effect 之后，无跨章竞态），支持同章内跳转并消费 `pending`。
  - **M4-05 [已关闭]**：`app.rs#L243-L250` 暴露 `read_book_asset_canonical`，`protocol.rs#L79` 改调该方法；`tests.rs#L810-L837` 实测 `OEBPS/Images/fig%231.png` 命中 `OEBPS/Images/fig#1.png` 返回 `200 OK`。
  - **M4-06 [已关闭]**：`bridge.rs#L821-L850` 捕获全局快捷键与 `F11` 并上抛 `bridge:shortcut`，`bridge.ts#L55-L72` / `Reader.tsx#L245-L249` / `App.tsx#L532-L599` 复用统一分发器，`bridge-check.mjs#L400-L422` 已补齐回归断言。
  - **M4-07 [已关闭]**：`commands.rs#L18-L22, #L195-L204` 返回 `Option<CoverPayload>`（含 `mime_type` 与 `data`），`Library.tsx#L29` 传入 `{ type: cover.mime_type }`，`tests.rs#L838-L847` 实测 SVG 封面保留 `image/svg+xml` 且脚本已净化。
  - **M4-08 [已关闭]**：`TopBar.tsx#L94` 改绑 `sidebarOpen`；`bridge.rs#L775-L779` + `Reader.tsx#L278-L281` 实现 `host:clear-selection`（并在 `bridge-check.mjs#L423-L432` 验证）；`App.tsx#L769-L774` 新增 `safeMarkdownFilename` 清洗 Windows 非法字符。

---

## 4. 给 Zcode 的 M4 修复指令（可直接复制）

> 本轮 M3-01 ~ M3-03 已全部复验通过（M3 正式关闭）。M4 审查结论为 **BLOCKED**（详见 `docs/reviews/M4-review.md`），请逐项修复以下 8 个问题并补齐回归测试后重新提交复审：
>
> ### P0 Blocker（必须修复）
> 1. **M4-01（修复章节加载 `bridge:ready` ↔ `host:apply-settings` 无限死循环）**：
>    - `crates/inkline-ops/src/bridge.rs`：`bridge:ready` 仅在首次 `init()` 完成布局后发送一次；后续由 `applySettings` 或 `resize` 触发的 `relayout()` 不得再次发送 `bridge:ready`（改为发送 `bridge:progress` 同步 `currentPage`/`totalPages`）。
>    - `apps/desktop/ui/src/components/Reader.tsx`：在 `case 'bridge:ready'` 中通过 `if (!readyRef.current)` 守卫首次初始化调用（切换 `src` 时重置 `readyRef.current = false`），杜绝任何重复触发。
>    - 补测试：在 `apps/desktop/ui/tests/bridge-check.mjs` 增加回归用例——当宿主收到 `bridge:ready` 并立刻下发 `host:apply-settings` 后，断言 `bridge:ready` 总次数严格为 `1`（无死循环）。
> 2. **M4-02（补齐 Tauri v2 保存对话框 ACL 权限）**：
>    - `apps/desktop/src-tauri/capabilities/default.json` 的 `permissions` 补加 `"dialog:allow-save"`。
> 3. **M4-03（修复原 `.epub` 文件已删除/移动时无法移出书库 & 同步关闭标签页）**：
>    - `crates/inkline-ops/src/app.rs` + `apps/desktop/src-tauri/src/commands.rs`：`cmd_remove_book` 不得调用会读取磁盘 `.epub` 文件的 `get_book`；请直接基于 SQLite 解析完整 `book_id` 并删除记录（例如让 `InklineApp::remove_book` 返回 `Result<String, InklineError>`），再执行 `host.forget(&full_id)`。
>    - `apps/desktop/ui/src/components/Library.tsx` + `App.tsx`：`onRemoved(bookId)` 回传被删书 ID，`App.tsx` 同步调用 `closeTab(bookId)`。
>    - 补测试：在 `apps/desktop/src-tauri/src/tests.rs` 或 `inkline-ops` 测试中验证「导入 EPUB → 删除磁盘 `.epub` 文件 → 移除书库记录成功且 session 缓存已清理」。
>
> ### P1 Major（必须修复）
> 4. **M4-04（修复同章内跳转失效）**：
>    - `apps/desktop/ui/src/components/Reader.tsx`：新增监听 `tab.pending` 的 `useEffect`——当 `readyRef.current && tab.pending` 时，直接调用 `tellFrame.jumpTo(frame, protocolOrigin, tab.pending)` 并调用 `onRestored(tab.bookId)`。
> 5. **M4-05（修复 `protocol.rs` 非章节资源二次 percent-decode 导致 `#`/`%` 文件名 404）**：
>    - `crates/inkline-ops/src/app.rs` 暴露 `read_book_asset_canonical(&self, book_id: &str, canonical_path: &str)`（调用 `assets::read_canonical_asset`），`apps/desktop/src-tauri/src/protocol.rs#L79` 改调该方法。
>    - 补测试：在 `apps/desktop/src-tauri/src/tests.rs` 构造含 `OEBPS/Images/fig#1.png` 的测试 EPUB，通过协议请求 `.../raw/OEBPS/Images/fig%231.png` 断言返回 `200 OK`。
> 6. **M4-06（修复 iframe 获焦后全局快捷键失效）**：
>    - `crates/inkline-ops/src/bridge.rs#onKeyDown` 捕获 `Ctrl/Cmd + O/W/Tab/F/B/D/+/-/=` 与 `F11`，`preventDefault()` 后发送 `bridge:shortcut` 到宿主；`bridge.ts`、`Reader.tsx`、`App.tsx` 接入并复用全局快捷键处理逻辑。
>    - 补测试：在 `bridge-check.mjs` 验证 iframe 内触发 `Ctrl+F` / `F11` 时正确上抛 `bridge:shortcut`。
> 7. **M4-07（修复 SVG 封面在书库中破图）**：
>    - `cmd_read_book_cover` 连同 `mime_type` 一起返回，`Library.tsx` 传 `{ type: mimeType }` 构造 `Blob`。
>
> ### P2 Minor（顺手一并修复）
> 8. **M4-08（3 处 UI 细节）**：
>    - `TopBar.tsx#L94`：「侧栏」按钮 `.active` 改绑 `sidebarOpen` 而非 `immersive`。
>    - 选中浮层点高亮/批注/复制后通过 `host:clear-selection` 清除 iframe 内选区。
>    - `App.tsx#L634`：导出 Markdown 的 `defaultPath` 过滤 Windows 非法文件名字符 `[\\/:*?"<>|]`。
>
> 修复完成后请确保 `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --all -- --check` 以及 `apps/desktop/ui` 的 `tsc --noEmit` / `vite build` / `bridge-check.mjs` 全部通过后提交 M4 Round 2 复审。
