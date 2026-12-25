# 05 — 对抗审查协议与红队测试矩阵（Adversarial Review Protocol）

本文档定义 **Architect / Auditor（Antigravity）** 在 Zcode 完成每个 Milestone 后执行的独立对抗审查标准。

> 核心原则（标尺隔离）：**不听信 Builder 的自述“测试全通过”，一律直接阅读实现代码 + 独立构造恶意/极端输入实测打穿**。

---

## 1. 缺陷分级与放行门禁

| 等级 | 定义 | 放行规则 |
| :--- | :--- | :--- |
| **P0 — Blocker** | 安全逃逸（XSS/脚本执行/路径穿越/Zip Bomb OOM）、数据损坏或丢失、修改原始 EPUB、跨进程锁死、库代码 Panic、破坏接口契约或 MCP `stdout` 污染 | **一票否决**：必须由 Zcode 修复并通过复测后方可进入下一 Milestone |
| **P1 — Major** | 中文搜索漏检/错位、高亮锚点漂移、跨节点高亮破坏 DOM、常见合法 EPUB2/3 解析失败、Windows 路径/协议不兼容、内存或句柄泄漏 | **原则上当期修复**；仅经用户明确同意才可登记债务延后 |
| **P2 — Minor** | 视觉细节偏移、非关键边界提示不够清晰、可简化的过度抽象代码 | 汇总给出修改建议，不阻塞推进 |

---

## 2. 七大对抗攻击面（Red-Team Checklist）

### 攻击面 A：恶意 ZIP 与 EPUB 结构攻击（重点审 M1）
1. **Zip Slip 路径穿越**：构造 OPF/Manifest/HTML 含 `../../../Windows/win.ini`、`..\secret.txt`、`%2e%2e/%2e%2e/x`、双重编码 `%252e%252e/`、含 NUL 字节路径。
   - **预期**：全部返回 `PathTraversal`，绝不触碰宿主机文件系统。
2. **Zip Bomb / 内存耗尽**：构造 10KB 压缩体解压出 100MB 全零文本的章节、或含 25,000 个空条目的 ZIP。
   - **预期**：流式触发 `ResourceTooLarge` / `ZipBombSuspected` / `ArchiveLimitExceeded`，进程峰值内存可控，绝不 OOM。
3. **XXE / XML 实体膨胀（Billion Laughs）**：在 `container.xml` / `content.opf` / `toc.ncx` 注入 `<!DOCTYPE>` 外部实体与嵌套实体炸弹。
   - **预期**：被安全拒绝或忽略，绝不读取本地文件或卡死 CPU。
4. **现实畸形 EPUB 压力集**：
   - 缺 `dc:title`、多作者、UTF-8 BOM 头 XML、目录指向带 `#fragment` 锚点、文件名含空格/中文/括号（`第 1 章 (修订版).xhtml`）、Spine 含死链 `idref`、空章节、含 DRM `encryption.xml`、同时缺 `nav.xhtml` 与 `toc.ncx`。
   - **预期**：优雅降级或返回明确类型化错误，零 Panic。

### 攻击面 B：XHTML / SVG / CSS 注入与 WebView 逃逸（重点审 M1 + M4）
构造“毒书”章节验证是否能在 WebView iframe 内执行任意脚本或发外网请求：
1. `<script>alert(1)</script>`、大小写混淆 `<ScRiPt>`、嵌套 `<<script>script>`；
2. `<img src=x onerror=alert(1)>`、`<body onload=...>`、`<details open ontoggle=...>`；
3. `<a href="javascript:alert(1)">`、`<a href="  JaVaScRiPt:alert(1)">`、`<a href="data:text/html,<script>alert(1)</script>">`；
4. 内联 `<svg><script>...</script><foreignObject>...</foreignObject><image xlink:href="javascript:..."/></svg>` 以及**独立 `.svg` 资源文件内嵌 `<script>`**；
5. CSS 注入：`<style>@import url("https://evil.test/track.css"); body { background: url("https://evil.test/pixel.png"); }</style>`；
6. 外链跟踪图片 `<img src="https://evil.test/beacon.gif">` 与 `<meta http-equiv="refresh" content="0;url=https://evil.test">`；
7. 伪造 `postMessage` 或尝试绕过 `nonce` CSP 执行内联脚本；
8. 试图利用 `inkline://` 协议跨 `book_id` 或越权访问本地路径。
- **预期**：全部被 Rust 净化器 + CSP 双层彻底阻断，零脚本执行、零外网请求。

### 攻击面 C：Unicode / CJK / 偏移量与检索精度（重点审 M1 + M2 + M4）
1. **Emoji 与代理对（Surrogate Pairs）**：章节含中英文混排 + 4 字节 UTF-8 Emoji（如 `🚀`、`👨‍👩‍👧‍👦`），验证：
   - Rust `extract_chapter_text` 的 `char_offset` 与 JS Bridge Script 计算的 `char_offset` 是否逐字严格一致？（抓出经典的 JS UTF-16 `.length` vs Rust Unicode 标量值错位 Bug！）
2. **中文短词与特殊字符检索**：
   - 搜 1 字（「书」）、2 字（「架构」）、3 字+（「系统架构」）；
   - 搜 FTS5 危险字符：`"hello"`, `a*b`, `foo OR bar`, `(test)`, `NOT -1`, `C++`, `100%`, `a_b`（SQL `LIKE` 通配符 `%` 和 `_` 是否正确转义！）。
   - **预期**：零 SQL 错误，命中精确且 snippet 不在 UTF-8 多字节字符中间切片导致 Panic！

### 攻击面 D：跨端并发与存储健壮性（重点审 M2 + M3）
1. **多进程并发读写**：GUI / CLI / MCP 同时对同一 `inkline.db` 执行导入、搜索、写批注、更新进度。
   - **预期**：WAL + `busy_timeout` 平稳通过，无 `database is locked` 失败或数据丢失。
2. **文件移动与哈希稳定性**：导入 `a.epub` 并写入进度与 3 条批注 → 重命名/移动到新目录 `sub/b.epub` → 重新打开。
   - **预期**：`book_id` 不变，原进度、书签、批注 100% 完整保留，`file_path` 自动刷新。
3. **只读保护**：把 `.epub` 设为操作系统只读属性并打开阅读/检索/加批注/移除书库。
   - **预期**：所有操作成功，移除书库后原 `.epub` 文件安然无恙。

### 攻击面 E：MCP 协议合规与 Agent 安全（重点审 M3）
1. `stdout` 纯净度测试：传入非法路径、坏 EPUB、不存在的 `book_id`，捕获 `stdout` 逐行解析 JSON，确认**零日志/警告泄漏到 `stdout`**。
2. 超大章节防爆测试：对 20 万字单章调用 `book_read_chapter`，验证 `max_chars` 上限生效且分页连续拼接无丢字/重复字。
3. 错误协议包健壮性：向 `stdin` 发送半截 JSON、未知方法名、缺必填字段、超大请求行。
   - **预期**：返回标准 JSON-RPC Error（`-32700` / `-32601` / `-32602`），服务不崩溃退出。

### 攻击面 F：依赖架构与代码质量漂移（全阶段审查）
1. 检查 `Cargo.toml` 依赖图是否违背 DAG（例如 `inkline-cli` 直接引 `rusqlite`，或 `inkline-core` 引了 UI/DB 依赖）。
2. 全局扫描库代码中的 `unwrap(` / `expect(` / `panic!` / `todo!` / `unsafe`。
3. 检查是否有过度设计、死代码、硬编码路径或 Windows `\` 与 `/` 混用 Bug。

### 攻击面 G：阅读体验与跨节点高亮回归（重点审 M4）
1. 跨 `<em>`、`<strong>`、`<a>`、跨两个 `<p>` 段落划词高亮 → 刷新/切章再切回 → 高亮是否完整重绘且 DOM 无错乱？
2. 同一段文字上叠加或相邻两条高亮 → 点击各自高亮是否精准唤起对应批注、删除其一不影响另一条？
3. 切换 Dark / Sepia / Light、改字号、切换滚动/分页模式 → 阅读位置是否平滑保持，不跳回章首？
4. Windows WebView2 下相对路径图片、内嵌字体、书内目录锚点链接、书内脚注跳转是否全部正常工作？

---

## 3. 每轮对抗审查输出报告模板

每轮审查结束，Auditor 将在 `docs/reviews/M{n}-review.md` 输出结构化结论：

```markdown
# Milestone {n} 对抗审查报告

- **审查结论**：PASS / CONDITIONAL PASS / BLOCKED (含 X 个 P0)
- **自动化验证**：`cargo test` / `clippy` / 红队对抗测试脚本结果

## 发现清单
| 编号 | 级别 | 攻击面 | 文件与行号 | 漏洞/缺陷描述 | 复现步骤 | 修复建议 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |

## 架构契约与依赖合规核验
- [ ] Workspace DAG 无违规依赖
- [ ] 库层零 `unwrap()`/`expect()`/`panic!()`
- [ ] 与 `docs/02` & `docs/03` 契约一致
```
