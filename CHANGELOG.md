# Changelog

## 0.2.0 — 2026-12-31

Coding Agent Loop Verify release: zero-friction Stop Hook protocol adapters, anti-meta-reward-hacking guards, and agent-context output budgets—with zero new runtime dependencies.

- **`diffvet hook` Subcommand (`install` / `status` / `uninstall` / `run`)**:
  - Idempotent, backup-safe (`*.bak`), `--dry-run`-capable installation and surgical uninstall for `claude-code` (`.claude/settings.json`), `antigravity` (`.agents/hooks.json` / `~/.gemini/config/hooks.json`), and `git-pre-commit` (`.git/hooks/pre-commit`), failing closed (exit `2`) on corrupted JSON without clobbering existing user hooks.
  - Native Stop Hook protocol runners: `--protocol claude-stop` (official `{"decision":"block","reason":"..."}` JSON with exit `0` + `stop_hook_active` infinite-loop breaker), `--protocol antigravity-stop` (official `{"decision":"continue","reason":"..."}` JSON with exit `0` + `continuationActive` loop breaker), and `--protocol generic` (`--format agent` JSON + configurable `--block-exit-code`).
- **2 New Anti-Meta-Reward-Hacking Rules (`loop-guard`, now 24 built-in rules)**:
  - `loop-guard/suppression-added` (`error`): blocks newly added unconditional `diffvet:allow`, wildcard `diffvet:allow(*)`, and inline suppressions targeting `test-integrity/*`, `pr-hygiene/secret-leak`, or `loop-guard/*`, while allowing targeted suppressions of non-critical rules (e.g. `slop-guard/rust-unwrap`) and ignoring Markdown docs and string literals.
  - `loop-guard/gate-tampering` (`error`): blocks weakening `diffvet.toml` (`disable_rules`, `ignore`, `enabled = false`, `check_* = false`, or relaxing `strict_unwrap`/`require_signed`) or `.github/workflows/*.yml|yaml` (`continue-on-error: true`, deleting/commenting out `diffvet` steps) in the same diff as code/test edits, while allowing standalone config maintenance and gate-tightening commits.
  - Hardcoded invariant: `loop-guard/*` rules can never be suppressed via inline `diffvet:allow`.
- **Agent Output Budget (`--max-findings` & `truncated`)**:
  - Added `--max-findings N` to `diffvet check` (unlimited by default) and `diffvet hook run` (default `20`), preserving errors ahead of warnings and emitting top-level `"truncated"` only when non-zero (100% v0.1 JSON backward compatible).

## 0.1.0 — 2026-12-21

Initial open-source release of `diffvet`, a deterministic 50ms diff & PR gate for AI-generated code (zero LLM calls, zero runtime dependencies, single `~6.9 MiB` Rust binary).

- **22 Built-in Diff-Only Rules** (zero config required):
  - **Test Integrity (5)**: `deleted-assertion`, `skipped-test`, `assertionless-test`, plus cross-file `mutated-assertion` and `deleted-test` guards tied to production edits in the same diff.
  - **Slop Guard (8)**: `empty-catch`, `empty-except`, `bare-except`, `rust-debug-or-todo`, `rust-unwrap`, `ts-as-any`, `ts-ignore`, and `debugger`.
  - **PR Hygiene (5)**: `abs-path`, `secret-leak`, `forbidden-email`, `lockfile-drift`, and `unsigned-commit` (incl. SSH `gpgsig`).
  - **Architecture & Scope (4)**: declarative AST `forbid-import`, `paired-file`, `max-files`, and `outside-allowed`.
- **Tree-sitter AST Support**: Rust, TypeScript / TSX / JavaScript, and Python out of the box; hygiene, paired-file, and scope checks apply to every file type.
- **Agent-Native Output (`--format auto`)**: Crisp human report in interactive terminals; auto-switches to single-line `--format agent` JSON inside AI coding agents (Claude Code, Codex, Antigravity, Cursor, Gemini CLI, OpenCode, `AI_AGENT`).
- **Ready-to-Use Integrations**: Templates for Claude Code Stop Hook, Antigravity Hook, Git pre-commit, and GitHub Actions (`hooks/`).
- **Prebuilt Binaries**: Cross-platform releases for macOS (`arm64`/`x64`), Linux (`x64`/`arm64`), and Windows (`x64`) with `SHA256SUMS.txt`.
