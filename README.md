# diffvet

**A 50ms deterministic diff & PR gate for AI-generated code.**

Zero LLM calls. Zero runtime dependencies. Single ~6.9 MiB Rust binary powered by `tree-sitter` and `git cat-file --batch`.

[Releases](https://github.com/wasabihu/diffvet/releases) · [Discussions & Feedback](https://github.com/wasabihu/diffvet/discussions) · [Report a False Positive](https://github.com/wasabihu/diffvet/issues)

![diffvet catching AI-deleted test assertions and swallowed exceptions in 20ms](docs/demo-catch-deleted-assertion.svg)

Coding agents write code fast—and make predictable, expensive mistakes just as fast: quietly deleting test assertions to get a green build, dropping `except Exception: pass` or `as any` to silence errors, leaving `todo!()` / `dbg!()` / hardcoded `/Users/...` paths in public PRs, or crossing architectural boundaries.

`diffvet` inspects **only the lines touched in your diff** (never noisy legacy debt) and defaults to `--format auto`: emitting a crisp terminal report for interactive human runs, or automatically switching to compact single-line `--format agent` JSON inside AI coding agents (Claude Code, Codex, Antigravity, Cursor, Gemini CLI, OpenCode, `AI_AGENT`, etc.) with explicit `--format human` / `--format agent` / `--format json` overrides.

---

## Benchmarks (Real Multi-Commit Diffs, Apple M5)

| Repo & Language | Files Checked | Added Lines | Wall Time |
|---|---:|---:|---:|
| TypeScript monorepo (`HEAD~5..HEAD`) | 24 | +324 | **49 ms** |
| Python CLI (`HEAD~5..HEAD`) | 17 | +1,444 | **42 ms** |
| Mixed Python + docs (`HEAD~5..HEAD`) | 36 | +6,335 | **59 ms** |
| Large Python corpus (`HEAD~5..HEAD`) | 67 | +9,376 | **102 ms** |

---

## Built-in Rules (Zero Config Required)

| Group | Rule ID | Default | What it catches (on added/changed lines only) |
|---|---|---:|---|
| **Test Integrity** | `test-integrity/deleted-assertion` | `error` | Removed or commented-out assertions inside modified tests |
| | `test-integrity/skipped-test` | `error` | Unconditional `#[ignore]`, `it.skip`/`xit`, `@unittest.skip`, `@pytest.mark.skip` (conditional guards like `@unittest.skipUnless` are allowed) |
| | `test-integrity/assertionless-test` | `error` | Newly added test functions containing zero assertions (`#[should_panic]` allowed) |
| | `test-integrity/mutated-assertion` | `warn` | 1-for-1 rewrites of existing assertions (including multi-line expected values and `e2e/` suites) in the same diff as production code; ignores formatting wraps and test-only edits |
| | `test-integrity/deleted-test` | `warn` | Deleted existing test functions or test files in the same diff as production code (relocated tests moved to another file in the same diff are allowed) |
| **Slop Guard** | `slop-guard/empty-catch` | `error`/`warn` | Empty JS/TS `catch {}` blocks silently swallowing errors |
| | `slop-guard/bare-except` | `error` | Python bare `except:` catching `BaseException` |
| | `slop-guard/empty-except` | `error` | Broad Python `except Exception:` / `except BaseException:` with only `pass`/`...` (narrow idiomatic `except ValueError: pass` is allowed) |
| | `slop-guard/rust-debug-or-todo` | `error` | Production Rust `todo!()`, `unimplemented!()`, `dbg!()` (inline `#[cfg(test)]` modules are excluded) |
| | `slop-guard/rust-unwrap` | `warn` | Production Rust `.unwrap()` outside `#[cfg(test)]` (promote to error via `--strict-unwrap`) |
| | `slop-guard/ts-as-any` | `error` | Production TypeScript `as any` bypasses |
| | `slop-guard/ts-ignore` | `error` | Production `@ts-ignore` / `@ts-nocheck` directives |
| | `slop-guard/debugger` | `error` | `debugger;`, `breakpoint()`, `pdb.set_trace()` |
| **PR Hygiene** | `pr-hygiene/abs-path` | `error` | Hardcoded local home paths (`/Users/<you>/...`, `/home/<you>/...`, `C:\Users\...`), ignoring doc placeholders like `/Users/alice/` |
| | `pr-hygiene/secret-leak` | `error` | High-confidence token prefixes (GitHub PATs, OpenAI/Anthropic keys, AWS `AKIA`, Slack tokens, PEM private keys) |
| | `pr-hygiene/forbidden-email` | `error` | Configured personal/private emails in public diffs |
| | `pr-hygiene/lockfile-drift` | `warn` | Lockfile edits without matching manifest edits (`Cargo.toml`, `package.json`, `pyproject.toml`) |
| | `pr-hygiene/unsigned-commit` | `error` | Unsigned commits when `--require-signed` is enabled |
| **Loop Guard** | `loop-guard/suppression-added` | `error` | Unconditional/wildcard `diffvet:allow` or inline suppression of `test-integrity/*`, `pr-hygiene/secret-leak`, or `loop-guard/*` (never bypassable via `diffvet:allow`) |
| | `loop-guard/gate-tampering` | `error` | Weakening `diffvet.toml` (`disable_rules`, `ignore`, `enabled = false`, `check_* = false`) or CI workflows (`continue-on-error: true`, removing/commenting `diffvet` steps) in the same diff as code/test edits |
| **Architecture** | `arch-boundary/forbid-import` | `error` | Declarative AST import boundaries in `diffvet.toml` (e.g., `kernel/**` must not import `plugins/`) |
| | `arch-boundary/paired-file` | `error` | Source changed without regenerating paired generated artifact (e.g., `parser.y` -> `parser.go`) |
| **Scope Guard** | `scope-guard/max-files` | `error` | Diff exceeds `--max-files N` |
| | `scope-guard/outside-allowed` | `error` | Diff touches files outside `--allow <glob>` |

AST rules support **Rust**, **TypeScript / TSX / JavaScript**, and **Python** out of the box. Hygiene, architecture paired-file, and scope rules work on every file type.

---

## Install

```bash
# macOS / Linux (Homebrew prebuilt binary)
brew install wasabihu/tap/diffvet

# Crates.io (once published) or from source
cargo install diffvet --locked
# or: cargo install --path .
```

Prebuilt archives with `SHA256SUMS.txt` for macOS (`arm64`/`x64`), Linux (`x64`/`arm64`), and Windows (`x64`) are attached to every [GitHub Release](https://github.com/wasabihu/diffvet/releases).

---

## Quick Start

```bash
# Check working tree vs HEAD (zero config; auto-selects human or agent JSON output)
diffvet check

# Force human-readable report even inside an AI agent session
diffvet check --format human

# Check staged changes (ideal for pre-commit)
diffvet check --staged

# Check a feature branch before opening a PR
diffvet check --base origin/main --require-signed

# Force compact single-line JSON for AI coding agent hooks or CI (cap output budget with --max-findings)
diffvet check --format agent --max-findings 20

# Enforce strict task scope during an agent run
diffvet check --max-files 5 --allow "src/**" --allow "tests/**"

# Install Stop / pre-commit verification hooks in one command (idempotent, preserves existing hooks)
diffvet hook install --agent claude-code --scope project
diffvet hook install --agent antigravity --scope project
diffvet hook install --agent git-pre-commit
diffvet hook status

# Generate a starter diffvet.toml
diffvet init

# List all built-in rules
diffvet rules
```

### Example `--format agent` Output

```json
{"ok":false,"files_checked":1,"added_lines":4,"errors":2,"warnings":0,"elapsed_ms":12,"findings":[{"rule":"pr-hygiene/abs-path","severity":"error","file":"src/lib.rs","line":2,"message":"hardcoded local home path for user `jdeveloper` in diff","hint":"replace with relative paths, env vars, or `Path::home()`"},{"rule":"slop-guard/rust-debug-or-todo","severity":"error","file":"src/lib.rs","line":3,"message":"added `todo!()` macro in production Rust code","hint":"replace placeholder/debug macros with proper handling before shipping"}]}
```

---

## Configuration (`diffvet.toml`)

`diffvet` works with zero config. Add `diffvet.toml` when you want repository-specific architecture guardrails, forbidden emails, or paired-file checks:

```toml
ignore = ["target/**", "dist/**", "**/generated/**"]

[pr_hygiene]
require_signed = true
forbid_emails = ["me@private-domain.example"]

[[arch.forbid_imports]]
from = "kernel/**"
deny = ["plugins/", "reqwest"]
reason = "Kernel must stay pure and never import plugins or perform network I/O."

[[arch.forbid_imports]]
from = "src/**"
deny = ["fitz", "pymupdf"]
reason = "Keep commercial core AGPL-free; use pypdfium2 instead."

[[arch.paired_files]]
source = "pkg/parser/parser.y"
generated = "pkg/parser/parser.go"
reason = "Run `make parser` whenever parser.y changes."
```

### Inline Suppression

Suppress a specific justified non-critical rule on the same line or the line above:

```rust
let val = opt.unwrap(); // diffvet:allow(slop-guard/rust-unwrap)
```

Unconditional `diffvet:allow`, wildcard `diffvet:allow(*)`, and inline suppressions targeting `test-integrity/*`, `pr-hygiene/secret-leak`, or `loop-guard/*` are blocked by `loop-guard/suppression-added`. `loop-guard/*` rules themselves can never be suppressed inline.

---

## Agent & CI Integrations

Install directly with `diffvet hook install` (creates `.bak` before editing existing files, fails closed on corrupted JSON, supports `--dry-run`, and safely removes only diffvet entries on `uninstall`):

```bash
# Claude Code Stop Hook (.claude/settings.json or --scope user for ~/.claude/settings.json)
# Emits official {"decision":"block","reason":"..."} JSON (exit 0) and respects stop_hook_active
diffvet hook install --agent claude-code --scope project

# Antigravity Stop Hook (.agents/hooks.json or --scope user for ~/.gemini/config/hooks.json)
# Emits {"decision":"continue","reason":"..."} JSON (exit 0) and respects continuationActive
diffvet hook install --agent antigravity --scope project

# Git pre-commit hook (.git/hooks/pre-commit)
diffvet hook install --agent git-pre-commit

# Inspect or cleanly remove installed hooks
diffvet hook status
diffvet hook uninstall --agent claude-code --scope project
```

Ready-to-use templates also live in [`hooks/`](hooks/):

- **Claude Code Stop Hook**: [`hooks/claude-code.json`](hooks/claude-code.json)
- **Antigravity Hook**: [`hooks/antigravity.json`](hooks/antigravity.json)
- **Git Pre-commit**: [`hooks/git-pre-commit.sh`](hooks/git-pre-commit.sh)
- **GitHub Actions PR Gate**: [`hooks/github-action.yml`](hooks/github-action.yml)

---

## License

MIT © 2026 Wasabi (`wasabihu`). All dependencies are permissively licensed (MIT / Apache-2.0 / Unlicense).
