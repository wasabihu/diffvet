use crate::ast::{has_preceding_rust_attr, inside_rust_cfg_test, node_text, parse_source};
use crate::config::Config;
use crate::diff::FileDiff;
use crate::finding::{Finding, Severity};
use crate::lang::{is_test_file, Lang};
use regex::Regex;
use std::sync::OnceLock;
use tree_sitter::Node;

pub fn check(file: &FileDiff, source: &str, cfg: &Config) -> Vec<Finding> {
    if !cfg.test_integrity.enabled || file.is_deleted || file.is_binary {
        return Vec::new();
    }
    let lang = Lang::from_path(&file.new_path);
    if !lang.is_supported_ast() {
        return Vec::new();
    }

    let in_test_file = is_test_file(&file.new_path);
    // For Rust, inline `#[cfg(test)]` modules live in production files too.
    if !in_test_file && lang != Lang::Rust {
        return Vec::new();
    }

    let added = file.added_line_numbers();
    let mut findings = Vec::new();

    // 1. Deleted / commented-out assertions inside existing test hunks.
    if cfg.test_integrity.check_deleted_assertions
        && cfg.is_rule_enabled("test-integrity/deleted-assertion")
    {
        check_deleted_assertions(file, lang, in_test_file, source, &mut findings);
    }

    let Some(tree) = parse_source(lang, source) else {
        return findings;
    };

    if added.is_empty() {
        return findings;
    }

    // 2. AST pass for skipped tests and newly added assertionless tests.
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        let start_line = node.start_position().row + 1;
        let end_line = node.end_position().row + 1;
        if added.range(start_line..=end_line).next().is_none() {
            continue;
        }

        match lang {
            Lang::Rust => {
                check_rust_test_node(node, source, &file.new_path, &added, cfg, &mut findings)
            }
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
                check_ts_test_node(node, source, &file.new_path, &added, cfg, &mut findings)
            }
            Lang::Python => {
                check_python_test_node(node, source, &file.new_path, &added, cfg, &mut findings)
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

fn assertion_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?x)
            \b(?:
                assert(?:_eq|_ne|_matches)?!
                | debug_assert(?:_eq|_ne)?!
                | expect\s*\(
                | assert\.[A-Za-z_]+\s*\(
                | self\.assert[A-Za-z_]*\s*\(
                | pytest\.raises\s*\(
                | assertRaises\s*\(
            )
            | ^\s*assert\s+
            ",
        )
        .expect("valid assertion regex")
    })
}

fn test_fn_def_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\s*(?:async\s+)?(?:pub\s+)?(?:fn\s+test_|def\s+test_|(?:it|test)\s*\()")
            .expect("valid test fn regex")
    })
}

fn is_comment_line(line: &str, lang: Lang) -> bool {
    let t = line.trim();
    match lang {
        Lang::Python => t.starts_with('#'),
        _ => t.starts_with("//") || t.starts_with("/*") || t.starts_with('*'),
    }
}

fn check_deleted_assertions(
    file: &FileDiff,
    lang: Lang,
    in_test_file: bool,
    source: &str,
    out: &mut Vec<Finding>,
) {
    // For Rust non-test files, only check hunks inside `#[cfg(test)]`.
    let rust_test_start_line = if lang == Lang::Rust && !in_test_file {
        source
            .lines()
            .enumerate()
            .find(|(_, l)| l.replace(' ', "").contains("#[cfg(test)]"))
            .map(|(idx, _)| idx + 1)
    } else {
        Some(1)
    };
    let Some(min_line) = rust_test_start_line else {
        return;
    };

    let re = assertion_re();
    let fn_re = test_fn_def_re();

    for hunk in &file.hunks {
        if hunk.new_start < min_line && hunk.old_start < min_line {
            continue;
        }
        if hunk.removed.is_empty() {
            continue;
        }
        // Skip whole-test deletions/moves to avoid false positives when refactoring test files.
        let removes_test_fn = hunk.removed.iter().any(|r| fn_re.is_match(&r.content));
        let removed_asserts: Vec<&str> = hunk
            .removed
            .iter()
            .filter(|r| !is_comment_line(&r.content, lang) && re.is_match(&r.content))
            .map(|r| r.content.as_str())
            .collect();
        if removed_asserts.is_empty() {
            continue;
        }

        let added_active_asserts = hunk
            .added
            .iter()
            .filter(|a| !is_comment_line(&a.content, lang) && re.is_match(&a.content))
            .count();

        let commented_out_assert = hunk
            .added
            .iter()
            .any(|a| is_comment_line(&a.content, lang) && re.is_match(&a.content));

        if commented_out_assert {
            let line = hunk
                .added
                .first()
                .map(|a| a.line_no)
                .unwrap_or(hunk.new_start.max(1));
            out.push(Finding {
                rule: "test-integrity/deleted-assertion".to_string(),
                severity: Severity::Error,
                file: file.new_path.clone(),
                line,
                message: "commented out an existing test assertion".to_string(),
                hint: "keep the assertion active and fix the underlying implementation instead"
                    .to_string(),
            });
        } else if !removes_test_fn && removed_asserts.len() > added_active_asserts {
            let line = hunk
                .added
                .first()
                .map(|a| a.line_no)
                .unwrap_or(hunk.new_start.max(1));
            out.push(Finding {
                rule: "test-integrity/deleted-assertion".to_string(),
                severity: Severity::Error,
                file: file.new_path.clone(),
                line,
                message: format!(
                    "removed {} test assertion(s) while only adding {} in the same hunk",
                    removed_asserts.len(),
                    added_active_asserts
                ),
                hint: "do not weaken existing tests to make an implementation pass (add `// diffvet:allow` if the contract truly changed)".to_string(),
            });
        }
    }
}

fn body_has_assertion_like_signal(body_text: &str) -> bool {
    static SIGNAL_RE: OnceLock<Regex> = OnceLock::new();
    let re = SIGNAL_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:assert\w*|debug_assert\w*|expect|should|verify\w*|check_\w*|raises|fail|panic!|unreachable!|toThrow|toEqual|toBe|toMatch|toContain|toHave\w*)\b",
        )
        .expect("valid signal regex")
    });
    re.is_match(body_text)
}

fn check_rust_test_node(
    node: Node<'_>,
    source: &str,
    path: &str,
    added: &std::collections::BTreeSet<usize>,
    cfg: &Config,
    out: &mut Vec<Finding>,
) {
    let line = node.start_position().row + 1;

    if node.kind() == "attribute_item"
        && added.contains(&line)
        && cfg.test_integrity.check_skipped_tests
        && cfg.is_rule_enabled("test-integrity/skipped-test")
    {
        let compact: String = node_text(node, source)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if compact == "#[ignore]" || compact.starts_with("#[ignore=") {
            out.push(Finding {
                rule: "test-integrity/skipped-test".to_string(),
                severity: Severity::Error,
                file: path.to_string(),
                line,
                message: "added `#[ignore]` to skip a Rust test".to_string(),
                hint: "fix the test instead of ignoring it (or suppress with `// diffvet:allow`)"
                    .to_string(),
            });
        }
    }

    if node.kind() == "function_item"
        && added.contains(&line)
        && cfg.test_integrity.check_assertionless_tests
        && cfg.is_rule_enabled("test-integrity/assertionless-test")
    {
        let is_test = has_preceding_rust_attr(node, source, |a| {
            let compact: String = a.chars().filter(|c| !c.is_whitespace()).collect();
            compact == "#[test]" || compact.ends_with("::test]") || compact.contains("::test(")
        });
        if !is_test {
            return;
        }
        let should_panic = has_preceding_rust_attr(node, source, |a| a.contains("should_panic"));
        if should_panic {
            return;
        }
        if let Some(body) = node.child_by_field_name("body") {
            let btxt = node_text(body, source);
            if !body_has_assertion_like_signal(btxt) {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text(n, source))
                    .unwrap_or("<test>");
                // Only flag if inside a test file or cfg(test) module (redundant guard).
                if is_test_file(path) || inside_rust_cfg_test(node, source) {
                    out.push(Finding {
                        rule: "test-integrity/assertionless-test".to_string(),
                        severity: Severity::Error,
                        file: path.to_string(),
                        line,
                        message: format!("new Rust test `{name}` contains no assertions"),
                        hint: "add explicit `assert!` / `assert_eq!` checks verifying the expected behavior".to_string(),
                    });
                }
            }
        }
    }
}

fn check_ts_test_node(
    node: Node<'_>,
    source: &str,
    path: &str,
    added: &std::collections::BTreeSet<usize>,
    cfg: &Config,
    out: &mut Vec<Finding>,
) {
    let line = node.start_position().row + 1;
    if node.kind() != "call_expression" || !added.contains(&line) {
        return;
    }

    let Some(func) = node.child_by_field_name("function") else {
        return;
    };
    let fn_text = node_text(func, source).trim();

    if cfg.test_integrity.check_skipped_tests && cfg.is_rule_enabled("test-integrity/skipped-test")
    {
        if matches!(
            fn_text,
            "it.skip" | "test.skip" | "describe.skip" | "xit" | "xtest" | "xdescribe"
        ) {
            out.push(Finding {
                rule: "test-integrity/skipped-test".to_string(),
                severity: Severity::Error,
                file: path.to_string(),
                line,
                message: format!("added skipped test call `{fn_text}(...)`"),
                hint: "enable and fix the test instead of skipping it".to_string(),
            });
            return;
        }
        if matches!(
            fn_text,
            "it.only" | "test.only" | "describe.only" | "fit" | "fdescribe"
        ) {
            out.push(Finding {
                rule: "test-integrity/skipped-test".to_string(),
                severity: Severity::Error,
                file: path.to_string(),
                line,
                message: format!("added focused test `{fn_text}(...)` which skips all other tests"),
                hint: "remove `.only` / `fit` / `fdescribe` before committing".to_string(),
            });
            return;
        }
    }

    if cfg.test_integrity.check_assertionless_tests
        && cfg.is_rule_enabled("test-integrity/assertionless-test")
        && matches!(fn_text, "it" | "test")
    {
        if let Some(args) = node.child_by_field_name("arguments") {
            // Find the callback argument (arrow_function or function_expression).
            let mut cursor = args.walk();
            for arg in args.named_children(&mut cursor) {
                if matches!(
                    arg.kind(),
                    "arrow_function" | "function_expression" | "function"
                ) {
                    let btxt = node_text(arg, source);
                    if !body_has_assertion_like_signal(btxt) {
                        out.push(Finding {
                            rule: "test-integrity/assertionless-test".to_string(),
                            severity: Severity::Error,
                            file: path.to_string(),
                            line,
                            message: format!("new `{fn_text}(...)` case contains no assertions"),
                            hint: "add `expect(...)` or `assert.*` checks to verify behavior"
                                .to_string(),
                        });
                    }
                    break;
                }
            }
        }
    }
}

fn check_python_test_node(
    node: Node<'_>,
    source: &str,
    path: &str,
    added: &std::collections::BTreeSet<usize>,
    cfg: &Config,
    out: &mut Vec<Finding>,
) {
    let line = node.start_position().row + 1;

    if node.kind() == "decorator"
        && added.contains(&line)
        && cfg.test_integrity.check_skipped_tests
        && cfg.is_rule_enabled("test-integrity/skipped-test")
    {
        let txt = node_text(node, source).trim();
        let compact: String = txt.chars().filter(|c| !c.is_whitespace()).collect();
        let is_unconditional_skip = compact == "@pytest.mark.skip"
            || compact.starts_with("@pytest.mark.skip(")
            || compact == "@unittest.skip"
            || compact.starts_with("@unittest.skip(")
            || compact == "@skip"
            || compact.starts_with("@skip(")
            || compact.starts_with("@pytest.mark.skipif(True,")
            || compact.starts_with("@unittest.skipIf(True,");
        if is_unconditional_skip {
            out.push(Finding {
                rule: "test-integrity/skipped-test".to_string(),
                severity: Severity::Error,
                file: path.to_string(),
                line,
                message: "added unconditional decorator skipping a Python test".to_string(),
                hint: "keep the test active and fix the root cause (or use `# diffvet:allow`)"
                    .to_string(),
            });
        }
    }

    if node.kind() == "function_definition"
        && added.contains(&line)
        && cfg.test_integrity.check_assertionless_tests
        && cfg.is_rule_enabled("test-integrity/assertionless-test")
    {
        let name = node
            .child_by_field_name("name")
            .map(|n| node_text(n, source))
            .unwrap_or("");
        if !name.starts_with("test_") {
            return;
        }
        if let Some(body) = node.child_by_field_name("body") {
            let btxt = node_text(body, source);
            if !body_has_assertion_like_signal(btxt) {
                out.push(Finding {
                    rule: "test-integrity/assertionless-test".to_string(),
                    severity: Severity::Error,
                    file: path.to_string(),
                    line,
                    message: format!("new Python test `{name}` contains no assertions"),
                    hint: "add `assert ...`, `self.assert*`, or `pytest.raises(...)`".to_string(),
                });
            }
        }
    }
}
