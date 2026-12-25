# Milestone 3 对抗审查报告（Red-Team Audit）+ M2-11 复验

- **审查对象**：M2-11 回归修复 + Milestone 3（`crates/inkline-mcp` + `crates/inkline-cli`）
- **M2-11 复验结论**：**PASS（M2 正式清零关闭）**
- **M3 审查结论**：**CONDITIONAL PASS（0 P0 Blocker、1 个 P1 Major、2 个 P2 Minor；合计仅 ~10 行修补，放行进入 Milestone 4，随 M4 首步顺手修完并在 M4 终审时一并复验）**
- **自动化验证**：
  - 既有门禁：`cargo test --workspace`（**114 passed / 0 failed**：core 58 + ops 32 + store 9 + mcp 9 + cli 6）、`cargo clippy --workspace --all-targets -- -D warnings`（0 warnings）、`cargo fmt --all -- --check`（clean）。
  - 独立红队真进程 E2E 实测：运行 6 组端到端红队用例（M2-11 无后缀资源复验、2 MiB 超大请求行 + 非法 UTF-8 + 截断 JSON + 恢复能力、10 万字中英文+Emoji 巨章分页重建、MCP 写批注 → CLI 跨进程读取校验、CLI 全部退出码矩阵、MCP `params: null` 与非法 `id` 类型探测），**4/6 通过、2 项协议边角问题当场复现**。

---

## 1. 亮点与合规肯定

M3 是目前为止单轮交付质量最高的一期（**首轮 0 P0**）：
- **依赖 DAG 与静态红线 100% 达标**：`inkline-mcp` 仅依赖 `inkline-core` + `inkline-ops`；`inkline-cli` 仅依赖 `inkline-core` + `inkline-ops` + `inkline-mcp`，零 `rusqlite` / `inkline-store` 直连；生产代码零 `unwrap` / `expect` / `panic!` / `unsafe` / `println!`。
- **M2-11 复验通过**：`assets.rs#L128` 恢复 `item.href.eq_ignore_ascii_case(path)`，红队实测无扩展名封面（`image/jpeg`）、无扩展名字体（`font/woff2`）与无扩展名 `IMAGE/SVG+XML`（已净化）全部精确还原 MIME 并通过净化。
- **MCP 抗滥用与纯净度非常扎实**：
  - `serve()` 用 `take(MAX_LINE_BYTES)` + `skip_line()` 流式丢弃超长行（实测 2 MiB 单行零 OOM，返回 `-32600` 后立刻恢复响应后续请求）；
  - `catch_unwind` 兜底工具异常，防止单次异常打挂常驻进程；
  - 10 万字中英文 + 4 字节 Emoji 巨章经 `max_chars = 999999` 强制截断为 30,000 字/页，4 页拼接 100% 零丢字零重复；
  - MCP `book_annotation_add`（前缀 ID + Emoji 引文）写入后，CLI 进程 `notes list --json` 立即可见且 `start_char` / `end_char` 精确到 Unicode 标量。
- **CLI 契约严丝合缝**：全部 10 个子命令、`-c`/`-o`/`--json`/`--data-dir`（支持子命令前后任意位置）、退出码 `0`/`1`/`2`/`3`/`4` 均对齐 `docs/03` 第 2 节。

---

## 2. 发现清单（实测复现）

| 编号 | 级别 | 攻击面 | 文件与行号 | 缺陷描述 | 复现输入与实测结果 | 修复建议 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **M3-01** | **P1** | E（MCP 客户端兼容） | `crates/inkline-mcp/src/protocol.rs#L70-L73` | **`"params": null` 被拒且导致通知消息污染 `stdout`**：真实 MCP 客户端（Python/TS SDK 等）常将省略的可选 `params` 序列化为 `"params": null`。当前 `protocol.rs` 未像 `tools.rs` 对 `arguments` 那样将 `Null` 视为空对象 `{}`，导致 `tools/list` / `ping` 携 `"params": null` 报 `-32600`，更严重的是 `notifications/initialized` 携 `"params": null` 时向 `stdout` 吐出了一条不请自来的 `{"id":null,"error":{"code":-32600,...}}`。 | 实测发送 `tools/list`、`ping`、`notifications/initialized` 三条均带 `"params": null`，`stdout` 收到 3 条 `-32600` 错误（通知消息违规回复）。 | 将 L70 改为 `match fields.get("params") { None \| Some(Value::Null) => json!({}), Some(v @ Value::Object(_)) => v.clone(), Some(_) => return Err(...) }`。 |
| **M3-02** | **P2** | E（JSON-RPC 规范） | `crates/inkline-mcp/src/protocol.rs#L53` | **未校验请求 `id` 的合法类型**：JSON-RPC 2.0 规定 `id` 仅可为字符串、数字或 `null`（MCP 进一步限定为字符串或数字），严禁对象/数组/布尔值。当前 `{"id":{"evil":1}}`、`{"id":[1,2]}`、`{"id":true}` 均被接受并原样回显。 | 实测 4 种非法 `id` 类型均返回 `result: {}` 而非 `-32600`。 | 当 `fields.get("id")` 存在时，仅允许 `Value::String(_) \| Value::Number(_)`（或兼容 `Value::Null`），其余返回 `Rejected::Invalid { id: Value::Null, reason: "\"id\" has to be a string or number" }`。 |
| **M3-03** | **P2** | E（`stdout` 边界） | `crates/inkline-cli/src/main.rs#L29` | 若启动 `inkline --json mcp` 且 `open_app` 失败（如数据目录无权限），`Output::new(cli.json).error(&error)` 会把普通 CLI JSON 错误写到 `stdout` 而非 `stderr`。 | 代码审查确认。 | `main()` 报错分支对 `matches!(cli.command, Command::Mcp)` 强制走 `Output::new(false).error(&error)`（始终写 `stderr`）。 |

---

## 3. 架构契约与依赖合规核验

- [x] M2-11 已彻底修复并复测通过（M2 全部闭环）
- [x] Workspace DAG 严格合规（`mcp` / `cli` 仅依赖 `ops` + `core`，零 `store` / `rusqlite` 直连）
- [x] 生产代码零 `unwrap()` / `expect()` / `panic!()` / `unsafe` / `#[allow(...)]`
- [x] CLI 全部子命令 / 退出码与 MCP 8 个工具 Schema 100% 对齐 `docs/03`
- [x] **0 P0 Blocker**，签发 **CONDITIONAL PASS，放行 M4**（M3-01 ~ M3-03 随 M4 首步一并修完复验）

---

## 4. Round 2 复验结论（随 M4 交付一并验证）

- **复验状态**：**PASS（M3 正式清零关闭）**
- **实测验证结果**（直接针对编译产物 `target/debug/inkline.exe` 执行独立端到端进程测试）：
  - **M3-01 [已关闭]**：`crates/inkline-mcp/src/protocol.rs#L79-L83` 已将 `None | Some(Value::Null)` 统一视为 `{}`。实测发送带 `"params": null` 的 `ping`、`tools/list`、`notifications/initialized` 与 `tools/call`，`stdout` 精确返回 3 条正常响应，通知消息零回复、零污染。
  - **M3-02 [已关闭]**：`crates/inkline-mcp/src/protocol.rs#L56-L65` 已收紧 `id` 类型校验为 `String | Number | Null`。实测发送 `id: {}`、`id: []`、`id: true` 均返回 `-32600`，`id: "ok-str"` 正常返回结果。
  - **M3-03 [已关闭]**：`crates/inkline-cli/src/main.rs#L31` 已强制 `let json = cli.json && !matches!(cli.command, Command::Mcp);`。实测执行 `inkline --json --data-dir <普通文件路径> mcp` 启动失败时，退出码为 `1`，`stdout` 严格为空（0 字节），错误仅输出到 `stderr`。
