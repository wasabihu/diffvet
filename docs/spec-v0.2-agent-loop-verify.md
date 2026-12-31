# `diffvet v0.2` 产品与工程规格书：Coding Agent Loop Verify 闭环升级

> **版本定位**：`v0.1.0` → `v0.2.0`（克制演进，严格受控于 2027 Q1 战略定盘与 Day-45 外部证据翻转门控）  
> **建档日期**：2026-12-31 · **编写角色**：规划师（`@planner`）  
> **仓库**：`wasabihu/diffvet`  
> **核心纪律**：**绝不膨胀通用 Lint/Slop 规则（不跟 `ruff`/`oxlint`/`biome` 拼规则数）**；只打穿 `diffvet` 唯一不可替代的生态位——**50ms 确定性 Coding Agent Loop 防作弊验证器（Anti-Reward-Hacking Verifier）**。

---

## 一、目标黑板（Goal Blackboard）

### 1.1 背景与核心痛点（为什么必须做 `v0.2`）
随着自主编程循环（Claude Code Stop Loop、Codex、OpenCode、Antigravity、Heuristic Learning Loop）普及，开发者面临两个现有 `v0.1.0` 尚未彻底闭环的真实卡点：
1. **接入摩擦与协议断层**：现有 `hooks/claude-code.json` 只是手工拷贝的模板，且直接执行 `diffvet check --format agent` 在失败时返回 **Exit Code `1`**——而在 Claude Code 的 `Stop` Hook 规范中，真正能**阻止 Agent 提前停机并把报错注入下一轮上下文逼它自修**的协议是输出标准 JSON `{"decision":"block","reason":"..."}`（或 Exit Code `2` + stderr），同时必须尊重 `stop_hook_active` 防无限死循环。当前模板在实战中容易“静默失败不拦停”或“无安全阀死循环”。
2. **元作弊（Meta-Reward-Hacking）缺口**：查看 [src/rules/mod.rs](../src/rules/mod.rs#L27-L50) 可知，`is_suppressed()` 当前对任何规则一律放行 `diffvet:allow(*)`，且未检测同一 diff 中篡改 `diffvet.toml` / CI workflow 放水门禁的行为。在自主 Loop 里，聪明的 Agent 收到 `test-integrity/deleted-assertion` 报错后，下一轮完全可能通过**顺手贴一行 `// diffvet:allow(*)`** 或**把规则塞进 `diffvet.toml` 的 `disable_rules`** 来骗过验证器。

### 1.2 核心目标（Goals）
- **G1 · 30 秒零摩擦 Hook 闭环**：提供 `diffvet hook install / status / uninstall / run` 一级子命令，原生支持 Claude Code、Antigravity、Codex/OpenCode、Git `pre-commit` 的幂等安装与正确阻断协议（含防死循环熔断）。
- **G2 · 元作弊双锁（仅新增 2 条高信噪比 Loop Guard 规则）**：补齐 `loop-guard/suppression-added` 与 `loop-guard/gate-tampering`，堵死 Agent 绕过验证器本身的捷径。
- **G3 · Agent 友好输出预算**：为 `--format agent` 增加 `--max-findings N`（默认不截断；Hook 模式默认 `20`）与 `truncated` 字段，防止大 diff 撑爆 Agent 上下文窗口。
- **G4 · 零臃肿与性能红线**：不新增任何第三方运行时 crate（保持 `Cargo.toml` 许可干净、零网络依赖），单二进制仍 `≤ 7.5 MiB`，Apple M5 常规 diff 校验仍 `< 60 ms`。

### 1.3 明确非目标（Non-Goals — 严防范围蔓延）
- **不新增** Go / Java / C++ 等新 `tree-sitter` 语言语法包（等 Day-45 出现真实外部 Issue 需求再议）。
- **不新增**常规风格类 Lint 规则（如命名规范、复杂度、格式化）。
- **不内置**任何 LLM 调用或外部网络请求（保持 100% 离线、0-Token、确定性）。
- **不重写**现有 AST 引擎结构，严格遵守 `diffvet.toml` 架构边界（`src/diff.rs` 不导入 `ast`/`rules`，`src/finding.rs` 保持叶模块）。

---

## 二、核心功能规格

### 2.1 子命令 `diffvet hook`（协议适配 + 一键安装）

```text
diffvet hook install   --agent <claude-code|antigravity|git-pre-commit> [--scope project|user] [--dry-run]
diffvet hook status    [--agent <...>]
diffvet hook uninstall --agent <...> [--scope project|user]
diffvet hook run       --protocol <claude-stop|antigravity-stop|generic> [check options...]
```

#### 关键协议细节（`diffvet hook run`）
- **`--protocol claude-stop`**：
  1. 从 `stdin` 非阻塞/有限字节（上限 256 KiB）尝试读取 Claude Code Hook JSON 载荷。
  2. **防无限循环安全阀**：检查载荷中的 `stop_hook_active == true`；若为 `true` 且未显式传 `--no-loop-breaker`，检查是否已在连续阻断（或超过 `--max-blocks` 默认 `2` 次；或者直接按 Claude Code 官方建议在 `stop_hook_active == true` 时降级为放行并写明提示到 stderr，避免卡死用户会话——**实现前须以当前 Claude Code 官方 Hook 文档为准核实 `stop_hook_active` 语义**）。
  3. 当校验 `report.ok == false` 时，向 `stdout` 输出单行标准 JSON：
     ```json
     {"decision":"block","reason":"diffvet blocked (2 errors in 1 file, 18ms): [test-integrity/deleted-assertion] tests/auth.test.ts:42 ... (fix the root cause; do not suppress or edit diffvet.toml)"}
     ```
     并以退出码 `0` 返回（符合 Claude Code JSON decision 规范），确保模型立刻收到结构化纠偏原因并进入下一轮修复。
  4. 当 `report.ok == true` 或工作区无 diff 时，静默退出码 `0`。
- **`--protocol antigravity-stop` / `generic`**：
  - 校验失败时输出单行 `--format agent` JSON 并返回退出码 `1`（或通过 `--block-exit-code 2` 自定义）。
- **安装安全性要求（`install` / `uninstall`）**：
  - 幂等读写 JSON（合并已有 `hooks` 数组，**严禁覆盖用户原有其它 Hook**）；写入前仅在变更时创建同目录 `.bak` 备份或提供 `--dry-run` 预览。
  - 通过唯一标记（command 含 `diffvet hook run`）识别与卸载，绝不误删其它工具的 Hook。
  - 若目标配置 JSON 损坏，**Fail-closed 报错（Exit 2）并拒绝覆盖**。

### 2.2 元作弊双锁（`loop-guard` 规则组）

在 [src/config.rs](../src/config.rs) 新增 `pub loop_guard: LoopGuardConfig`（默认启用，遵循现有 `enabled` + 细粒度开关模式）：

| Rule ID | 默认级别 | 精准触发条件（仅扫描本次 diff 新增/修改行） | 误报防护（Negative Controls 必测） |
| :--- | :---: | :--- | :--- |
| **`loop-guard/suppression-added`** | `error` | ① Diff 新增行中出现**无条件/通配抑制** `diffvet:allow`（无括号）或 `diffvet:allow(*)`；<br>② Diff 新增行中试图用 `diffvet:allow(...)` 抑制 **`test-integrity/*`、`pr-hygiene/secret-leak`、`loop-guard/*`** 这三类不可静默绕过的高危规则。 | 允许对 `slop-guard/rust-unwrap` 等具体低风险规则写精准带规则名抑制（如 `// diffvet:allow(slop-guard/rust-unwrap)`），不误报；忽略 Markdown 文档与测试夹具说明字符串。 |
| **`loop-guard/gate-tampering`** | `error` | 当 diff **同时修改了非配置源码/测试文件** 与门禁配置文件（`diffvet.toml`、`.github/workflows/*.yml|yaml`），且配置 diff 新增行出现门禁放宽原语：<br>- `diffvet.toml` 新增 `disable_rules`、`ignore` 条目或 `enabled = false` / `check_* = false`；<br>- Workflow 新增 `continue-on-error: true` 或删除/注释掉含 `diffvet` 的 step。 | ① **纯配置维护提交**（diff 仅修改 `diffvet.toml` 或 workflow，未动业务/测试源码）降级为 `warn` 或放行（默认仅在混改生产/测试代码时硬拦）；<br>② 收紧门禁（如将 `strict_unwrap = true`、`require_signed = true`）绝不误报。 |

> **关键不变量**：`loop-guard/*` 规则自身**永远不可被行内 `diffvet:allow` 抑制**（在 `is_suppressed()` 中硬编码豁免检查，形成不可绕过的防作弊底座）。

### 2.3 `--format agent` 轻量化预算增强
- 在 `Commands::Check` 与 `diffvet hook run` 新增 `--max-findings <usize>`（默认无上限；`hook run` 默认 `20`）。
- 当实际 findings 数超过上限时，优先保留 `error` 再保留 `warn`，并在 JSON 顶层增加 `"truncated": <被省略条数>`（为 `0` 时 `skip_serializing_if` 省略，**保持对 v0.1 JSON 消费方 100% 向后兼容**）。

---

## 三、任务依赖图（DAG）与里程碑计划

总工期严格控制在 **≤ 1.5–2 个工作日**（遵守不陷入过度工程化的原则）：

```mermaid
flowchart TD
    M0["M0: 核实 Claude Code Stop Hook 协议细节<br/>& 确认现有 76 单测基线全绿"]
    M1["M1: Config + Finding 扩展<br/>(LoopGuardConfig / truncated / 不可抑制硬约束)"]
    M2["M2: 实现 loop-guard 双规则<br/>(src/rules/loop_guard.rs + 规则注册)"]
    M3["M3: 实现 hook 模块<br/>(src/hook.rs: install/status/uninstall/run)"]
    M4["M4: 负对照测试 + E2E 隔离测试<br/>(negative_controls.rs / cli_e2e.rs)"]
    M5["M5: 更新 hooks/ 模板 + README + 实拍 GIF<br/>& 发布 v0.2.0 + Homebrew Tap"]

    M0 --> M1
    M1 --> M2
    M1 --> M3
    M2 --> M4
    M3 --> M4
    M4 --> M5
```

| 节点 | 涉及文件 | 并行度 | 预估耗时 |
| :--- | :--- | :---: | :---: |
| **M0** | 仅只读核验 | 串行起点 | 15 min |
| **M1** | `src/config.rs`, `src/finding.rs`, `src/rules/mod.rs` | 串行 | 1.5 h |
| **M2** | `src/rules/loop_guard.rs`（新）, `src/rules/mod.rs` | 与 M3 并行 | 2 h |
| **M3** | `src/hook.rs`（新）, `src/main.rs`, `src/lib.rs` | 与 M2 并行 | 3 h |
| **M4** | `tests/negative_controls.rs`, `tests/cli_e2e.rs`, `tests/rules_hygiene_arch.rs` | 汇合 | 2.5 h |
| **M5** | `hooks/claude-code.json`, `hooks/antigravity.json`, `README.md`, `CHANGELOG.md`, `diffvet.toml` | 收口发布 | 1.5 h |

---

## 四、可量化验收契约（Definition of Done）

任何一项未打勾，不得标记 `v0.2.0` 发布完成：

### 4.1 代码与架构红线（遵循 [PITFALLS.md](../PITFALLS.md)）
- [ ] **零新运行时依赖**：`Cargo.toml` 不新增任何第三方依赖（`serde_json`、`clap`、`globset` 等已存在直接复用）。
- [ ] **架构边界全绿**：`src/diff.rs` 不导入 `crate::ast` / `crate::rules` / `crate::hook`；`src/finding.rs` 保持叶模块；本仓自检 `diffvet check --staged --format agent` 0 错误。
- [ ] **负对照测试全覆盖**：`tests/negative_controls.rs` 为 `loop-guard/suppression-added` 与 `loop-guard/gate-tampering` 各补齐「武装捕获精确 Rule ID + 禁用释放且不误伤无关规则」成对单测；明确测试 `// diffvet:allow(loop-guard/suppression-added)` **无法绕过**拦截。
- [ ] **环境隔离测试通过**：所有新增 CLI E2E 测试均使用 `clean_diffvet_cmd()`，确保在 Antigravity / Claude Code / Codex 内运行 `cargo test` 不会污染 `--format auto` 断言。
- [ ] **全量门禁命令全绿**：
  ```bash
  cargo fmt --all -- --check \
    && cargo clippy --workspace --all-targets --all-features -- -D warnings \
    && cargo test --no-fail-fast
  ```

### 4.2 实机真环境验收
- [ ] **Claude Code 真机实测**：在一个临时测试仓里用 `diffvet hook install --agent claude-code --scope project` 安装，模拟 Agent 删掉 1 条测试断言并尝试停机，验证 `diffvet hook run --protocol claude-stop` 输出标准 block JSON 且在 `stop_hook_active: true` 时安全熔断不死循环。
- [ ] **性能与体积回归**：Release 二进制体积 `≤ 7.5 MiB`；对混合 30+ 文件 diff 实测延迟 `< 65 ms`。

### 4.3 外部业务验收（绑定 Day-45 翻转门控 · `2027-02-02`）
- [ ] `v0.2.0` 发布至 GitHub Releases（5 平台 + `SHA256SUMS.txt`）并同步更新 `wasabihu/homebrew-tap`。
- [ ] 发布后**立刻冻结新规则开发**，30 天内只做外部真实误报修复（48h 响应），以 `2027-02-02` 实际外部 CI/Hook 接入数与真实 Issue 数作为是否翻转战略主轴的唯一裁判。
