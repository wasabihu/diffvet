use crate::ast::{inside_rust_cfg_test, node_text, parse_source};
use crate::config::Config;
use crate::diff::FileDiff;
use crate::finding::{Finding, Severity};
use crate::lang::{is_test_file, Lang};
use tree_sitter::Node;

pub fn check(file: &FileDiff, source: &str, cfg: &Config) -> Vec<Finding> {
    if !cfg.slop_guard.enabled || file.is_deleted || file.is_binary {
        return Vec::new();
    }
    let lang = Lang::from_path(&file.new_path);
    if !lang.is_supported_ast() || is_test_file(&file.new_path) {
        return Vec::new();
    }

    let added = file.added_line_numbers();
    if added.is_empty() {
        return Vec::new();
    }

    let Some(tree) = parse_source(lang, source) else {
        return Vec::new();
    };

    let mut findings = Vec::new();
    let mut stack = vec![tree.root_node()];

    while let Some(node) = stack.pop() {
        let start_line = node.start_position().row + 1;
        let end_line = node.end_position().row + 1;
        if added.range(start_line..=end_line).next().is_none() {
            continue;
        }

        match lang {
            Lang::Rust => check_rust_node(node, source, &file.new_path, &added, cfg, &mut findings),
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
                check_ts_js_node(node, source, &file.new_path, &added, cfg, &mut findings)
            }
            Lang::Python => {
                check_python_node(node, source, &file.new_path, &added, cfg, &mut findings)
            }
            Lang::Other => {}
        }

        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }

    findings
}

fn check_rust_node(
    node: Node<'_>,
    source: &str,
    path: &str,
    added: &std::collections::BTreeSet<usize>,
    cfg: &Config,
    out: &mut Vec<Finding>,
) {
    let line = node.start_position().row + 1;
    if !added.contains(&line) {
        return;
    }

    // Never flag idiomatic test helpers inside inline `#[cfg(test)] mod tests`.
    if inside_rust_cfg_test(node, source) {
        return;
    }

    if node.kind() == "macro_invocation" && cfg.slop_guard.check_debug_prints {
        if let Some(mac) = node.child_by_field_name("macro") {
            let name = node_text(mac, source);
            if matches!(name, "todo" | "unimplemented" | "dbg") {
                let rule = "slop-guard/rust-debug-or-todo";
                if cfg.is_rule_enabled(rule) {
                    out.push(Finding {
                        rule: rule.to_string(),
                        severity: Severity::Error,
                        file: path.to_string(),
                        line,
                        message: format!("added `{name}!()` macro in production Rust code"),
                        hint:
                            "replace placeholder/debug macros with proper handling before shipping"
                                .to_string(),
                    });
                }
            }
        }
    }

    if node.kind() == "call_expression" && cfg.slop_guard.check_rust_unwrap {
        if let Some(func) = node.child_by_field_name("function") {
            if func.kind() == "field_expression" {
                if let Some(field) = func.child_by_field_name("field") {
                    if node_text(field, source) == "unwrap" {
                        let rule = "slop-guard/rust-unwrap";
                        if cfg.is_rule_enabled(rule) {
                            let sev = if cfg.slop_guard.strict_unwrap {
                                Severity::Error
                            } else {
                                Severity::Warn
                            };
                            out.push(Finding {
                                rule: rule.to_string(),
                                severity: sev,
                                file: path.to_string(),
                                line,
                                message: "added `.unwrap()` in production Rust code".to_string(),
                                hint: "propagate with `?`, use `.unwrap_or*()`, or justify with `.expect(\"invariant\")` / `// diffvet:allow`".to_string(),
                            });
                        }
                    }
                }
            }
        }
    }
}

fn check_ts_js_node(
    node: Node<'_>,
    source: &str,
    path: &str,
    added: &std::collections::BTreeSet<usize>,
    cfg: &Config,
    out: &mut Vec<Finding>,
) {
    let line = node.start_position().row + 1;

    if node.kind() == "catch_clause" && cfg.slop_guard.check_empty_catch {
        let end_line = node.end_position().row + 1;
        if added.range(line..=end_line).next().is_some() {
            if let Some(body) = node.child_by_field_name("body") {
                if is_empty_js_block(body) {
                    let rule = "slop-guard/empty-catch";
                    if cfg.is_rule_enabled(rule) {
                        let has_param = node.child_by_field_name("parameter").is_some();
                        let try_stmts = node
                            .parent()
                            .and_then(|p| p.child_by_field_name("body"))
                            .map(|tb| tb.named_child_count())
                            .unwrap_or(3);
                        let severity = if has_param || try_stmts > 2 {
                            Severity::Error
                        } else {
                            Severity::Warn
                        };
                        out.push(Finding {
                            rule: rule.to_string(),
                            severity,
                            file: path.to_string(),
                            line,
                            message: "added empty `catch {}` block silently swallowing errors"
                                .to_string(),
                            hint: "log, rethrow, or handle the error explicitly (or add `// diffvet:allow` if intentional)".to_string(),
                        });
                    }
                }
            }
        }
    }

    if !added.contains(&line) {
        return;
    }

    if node.kind() == "debugger_statement" && cfg.slop_guard.check_debug_prints {
        let rule = "slop-guard/debugger";
        if cfg.is_rule_enabled(rule) {
            out.push(Finding {
                rule: rule.to_string(),
                severity: Severity::Error,
                file: path.to_string(),
                line,
                message: "added `debugger;` statement".to_string(),
                hint: "remove debugger statement before committing".to_string(),
            });
        }
    }

    if node.kind() == "as_expression" && cfg.slop_guard.check_ts_escape_hatches {
        let text = node_text(node, source);
        // Check last named child is `any` predefined type.
        if let Some(ty) = node.named_child(node.named_child_count().saturating_sub(1)) {
            if node_text(ty, source).trim() == "any" && text.contains("as ") {
                let rule = "slop-guard/ts-as-any";
                if cfg.is_rule_enabled(rule) {
                    out.push(Finding {
                        rule: rule.to_string(),
                        severity: Severity::Error,
                        file: path.to_string(),
                        line,
                        message: "added `as any` type-safety bypass in production code".to_string(),
                        hint: "narrow with `unknown` or a concrete interface instead of `as any`"
                            .to_string(),
                    });
                }
            }
        }
    }

    if node.kind() == "comment" && cfg.slop_guard.check_ts_escape_hatches {
        let text = node_text(node, source);
        if text.contains("@ts-ignore") || text.contains("@ts-nocheck") {
            let rule = "slop-guard/ts-ignore";
            if cfg.is_rule_enabled(rule) {
                out.push(Finding {
                    rule: rule.to_string(),
                    severity: Severity::Error,
                    file: path.to_string(),
                    line,
                    message: "added `@ts-ignore` / `@ts-nocheck` directive".to_string(),
                    hint: "fix the type error or use `@ts-expect-error` with an explanation"
                        .to_string(),
                });
            }
        }
    }
}

fn is_empty_js_block(body: Node<'_>) -> bool {
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        if child.kind() != "comment" {
            return false;
        }
    }
    true
}

fn check_python_node(
    node: Node<'_>,
    source: &str,
    path: &str,
    added: &std::collections::BTreeSet<usize>,
    cfg: &Config,
    out: &mut Vec<Finding>,
) {
    let line = node.start_position().row + 1;

    if node.kind() == "except_clause" && cfg.slop_guard.check_empty_catch {
        let end_line = node.end_position().row + 1;
        if added.range(line..=end_line).next().is_some() {
            // Bare `except:` has no exception type child before `block`.
            let mut exc_type_text = String::new();
            let mut has_type = false;
            let mut block_node: Option<Node<'_>> = None;
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "block" {
                    block_node = Some(child);
                } else if child.kind() != "comment" {
                    has_type = true;
                    exc_type_text.push_str(node_text(child, source));
                }
            }

            if !has_type {
                let rule = "slop-guard/bare-except";
                if cfg.is_rule_enabled(rule) {
                    out.push(Finding {
                        rule: rule.to_string(),
                        severity: Severity::Error,
                        file: path.to_string(),
                        line,
                        message: "added bare `except:` catching BaseException/KeyboardInterrupt"
                            .to_string(),
                        hint: "catch a specific exception class (e.g. `except ValueError:`)"
                            .to_string(),
                    });
                }
            }

            let is_broad_except = !has_type
                || exc_type_text
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .any(|tok| matches!(tok, "Exception" | "BaseException"));

            if is_broad_except {
                if let Some(block) = block_node {
                    if is_noop_python_block(block, source) {
                        let rule = "slop-guard/empty-except";
                        if cfg.is_rule_enabled(rule) {
                            out.push(Finding {
                                rule: rule.to_string(),
                                severity: Severity::Error,
                                file: path.to_string(),
                                line,
                                message:
                                    "added broad `except` block silently swallowing errors (`pass`/`...`)"
                                        .to_string(),
                                hint: "catch a narrow exception type, handle/log it, or add `# diffvet:allow`"
                                    .to_string(),
                            });
                        }
                    }
                }
            }
        }
    }

    if !added.contains(&line) {
        return;
    }

    if node.kind() == "call" && cfg.slop_guard.check_debug_prints {
        if let Some(func) = node.child_by_field_name("function") {
            let fn_name = node_text(func, source);
            if fn_name == "breakpoint" || fn_name == "pdb.set_trace" {
                let rule = "slop-guard/debugger";
                if cfg.is_rule_enabled(rule) {
                    out.push(Finding {
                        rule: rule.to_string(),
                        severity: Severity::Error,
                        file: path.to_string(),
                        line,
                        message: format!("added Python debugger call `{fn_name}()`"),
                        hint: "remove debugger breakpoint before committing".to_string(),
                    });
                }
            }
        }
    }
}

fn is_noop_python_block(block: Node<'_>, source: &str) -> bool {
    let mut cursor = block.walk();
    let mut stmts = Vec::new();
    for child in block.named_children(&mut cursor) {
        if child.kind() != "comment" {
            stmts.push(child);
        }
    }
    if stmts.is_empty() {
        return true;
    }
    stmts.iter().all(|s| {
        s.kind() == "pass_statement"
            || (s.kind() == "expression_statement" && node_text(*s, source).trim() == "...")
    })
}
