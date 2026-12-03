# PITFALLS & Routed Verification Matrix

Short operational memory for `diffvet` (inspired by `FileSherlock/k15`). Keep entries to 1–2 lines; add when a mistake costs time, delete when no longer true.

## Routed Verification Matrix

| Touched area | Required commands |
|---|---|
| `src/diff.rs` | `cargo test --test diff_parser --test edge_cases` |
| `src/ast/*` | `cargo test --test rules_ast --test negative_controls` |
| `src/rules/*` or `src/config.rs` | `cargo test --test rules_hygiene_arch --test negative_controls --test edge_cases` |
| `src/agent.rs` | `cargo test --lib agent && cargo test --test cli_e2e` |
| `src/main.rs` or CLI flags | `cargo test --test cli_e2e` |
| Any commit / pre-push gate | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --no-fail-fast && ~/.local/bin/diffvet check --staged --format agent` |

## Pitfalls

- Do not hardcode real `/Users/<owner>/...` or valid secret prefixes verbatim in test fixtures: `diffvet` dogfoods itself (`diffvet.toml`) and will flag raw literals in staged diffs. Build synthetic fixtures via `format!`.
- Every new rule or config toggle must have a **negative-control pair** in `tests/negative_controls.rs` (armed catches exact rule ID; disabled releases exact rule ID without silencing unrelated guards). This already caught a real toggle bug where `slop-guard/rust-debug-or-todo` was wired to `check_rust_unwrap` instead of `check_debug_prints`.
- `src/diff.rs` must never import `crate::ast` or `crate::rules`, and `src/finding.rs` must stay a leaf module (enforced by `diffvet.toml`).
- E2E CLI tests that assert default `human` output must strip inherited AI agent environment variables (`clean_diffvet_cmd()` using `diffvet::agent::KNOWN_AGENT_ENV_VARS` + `TERM_PROGRAM`) so running `cargo test` inside Antigravity, Claude Code, or Codex does not auto-switch `--format auto` to JSON.

## Tried and rejected

- Matching `unwrap()` / `catch {}` with pure regex instead of `tree-sitter` AST: caused unacceptable false positives inside comments, string literals, and `#[cfg(test)]` modules.
- Flagging legacy untouched lines outside diff hunks: broke incremental adoption on real repos; stick strictly to added/modified hunk lines.
