# Changelog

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
