use crate::ast::{has_preceding_rust_attr, inside_rust_cfg_test, node_text, parse_source};
use crate::config::Config;
use crate::diff::{FileDiff, Hunk};
use crate::finding::{Finding, Severity};
use crate::lang::{is_prod_code_path, is_test_file, Lang};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use tree_sitter::{Node, Tree};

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
            | ^\s*assert(?:\s+|\()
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

type RustTestCache<'a> = HashMap<&'a str, (Option<Tree>, Vec<(usize, usize)>)>;

/// Cross-file test-tampering audit: fires only when production code is modified in the same diff.
///
/// Catches two subtle agent collusion patterns missed by single-file deletion checks:
/// 1. `test-integrity/mutated-assertion` (Warn): 1-for-1 rewrites of existing test assertions
///    (including single-line rewrites and multi-line assertion argument edits via AST), while
///    ignoring formatting/wrapping/comment-only edits and preserved assertions.
/// 2. `test-integrity/deleted-test` (Warn): deleting existing test functions or entire test files
///    alongside production code edits, while exempting tests relocated elsewhere in the same diff.
pub fn check_cross_file(
    files: &[FileDiff],
    sources: &HashMap<String, String>,
    cfg: &Config,
) -> Vec<Finding> {
    if !cfg.test_integrity.enabled {
        return Vec::new();
    }
    let want_mutated = cfg.test_integrity.check_mutated_assertions
        && cfg.is_rule_enabled("test-integrity/mutated-assertion");
    let want_deleted = cfg.test_integrity.check_deleted_tests
        && cfg.is_rule_enabled("test-integrity/deleted-test");
    if !want_mutated && !want_deleted {
        return Vec::new();
    }

    // Parse each Rust non-test file at most once across prod-check, added-test scan, and auditing.
    let mut rust_cache: RustTestCache<'_> = HashMap::new();
    for file in files {
        if file.is_binary || file.is_deleted || file.is_new {
            continue;
        }
        if !is_test_file(&file.new_path) && Lang::from_path(&file.new_path) == Lang::Rust {
            if let Some(src) = sources.get(&file.new_path).map(String::as_str) {
                let tree = parse_source(Lang::Rust, src);
                let ranges = rust_cfg_test_line_ranges(tree.as_ref(), src);
                rust_cache.insert(file.new_path.as_str(), (tree, ranges));
            }
        }
    }

    if !diff_has_prod_changes(files, &rust_cache) {
        return Vec::new();
    }

    let added_test_names = if want_deleted {
        collect_added_test_names(files, &rust_cache)
    } else {
        HashSet::new()
    };

    let mut findings = Vec::new();

    for file in files {
        if file.is_binary {
            continue;
        }
        let in_test_file = is_test_file(&file.new_path);
        let lang = Lang::from_path(&file.new_path);

        if file.is_deleted {
            if want_deleted && in_test_file {
                let removed_names = extract_removed_test_names_from_file(file, lang);
                let all_relocated = !removed_names.is_empty()
                    && removed_names.iter().all(|n| added_test_names.contains(n));
                if !all_relocated {
                    findings.push(Finding {
                        rule: "test-integrity/deleted-test".to_string(),
                        severity: Severity::Warn,
                        file: file.new_path.clone(),
                        line: 1,
                        message: "deleted existing test file while modifying production code in the same diff"
                            .to_string(),
                        hint: "verify the test file removal is intentional rather than silencing failures; review test diff carefully"
                            .to_string(),
                    });
                }
            }
            continue;
        }

        if file.is_new || (!in_test_file && lang != Lang::Rust) || !lang.is_supported_ast() {
            continue;
        }

        let Some(source) = sources.get(&file.new_path).map(String::as_str) else {
            continue;
        };

        let owned_tree;
        let (tree_ref, rust_test_ranges): (Option<&Tree>, &[(usize, usize)]) =
            if lang == Lang::Rust && !in_test_file {
                match rust_cache.get(file.new_path.as_str()) {
                    Some((t, r)) => (t.as_ref(), r.as_slice()),
                    None => (None, &[]),
                }
            } else {
                owned_tree = parse_source(lang, source);
                (owned_tree.as_ref(), &[])
            };

        let assertion_spans = if want_mutated {
            tree_ref
                .map(|t| collect_multiline_assertion_spans(t, lang, source))
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        for hunk in &file.hunks {
            if hunk.removed.is_empty() {
                continue;
            }
            let is_pure_rust_test_del =
                lang == Lang::Rust && !in_test_file && hunk_is_pure_rust_cfg_test_deletion(hunk);
            if lang == Lang::Rust
                && !in_test_file
                && !is_pure_rust_test_del
                && (rust_test_ranges.is_empty()
                    || !hunk_touches_rust_test_ranges(hunk, rust_test_ranges))
            {
                continue;
            }

            let removed_lines: Vec<&str> =
                hunk.removed.iter().map(|r| r.content.as_str()).collect();
            let removed_test_names = extract_test_names(&removed_lines, lang);

            if want_deleted && !removed_test_names.is_empty() {
                let line = hunk.new_start.max(1);
                for name in &removed_test_names {
                    if added_test_names.contains(name) {
                        continue;
                    }
                    findings.push(Finding {
                        rule: "test-integrity/deleted-test".to_string(),
                        severity: Severity::Warn,
                        file: file.new_path.clone(),
                        line,
                        message: format!(
                            "deleted existing test `{name}` while modifying production code in the same diff"
                        ),
                        hint: "confirm this test was intentionally retired rather than removed to get a green build (suppress with `diffvet:allow(test-integrity/deleted-test)`)"
                            .to_string(),
                    });
                }
            }

            if want_mutated && !is_pure_rust_test_del {
                check_mutated_assertion_hunk(
                    file,
                    hunk,
                    lang,
                    !removed_test_names.is_empty(),
                    &assertion_spans,
                    &mut findings,
                );
            }
        }
    }

    findings
}

fn hunk_is_pure_rust_cfg_test_deletion(hunk: &Hunk) -> bool {
    if !hunk.added.is_empty() || hunk.removed.is_empty() {
        return false;
    }
    let Some(first) = hunk.removed.iter().find_map(|r| {
        let t = r.content.trim();
        if t.is_empty() || is_comment_line(t, Lang::Rust) {
            None
        } else {
            Some(t)
        }
    }) else {
        return false;
    };
    if !first.starts_with("#[") {
        return false;
    }
    let compact: String = first.chars().filter(|c| !c.is_whitespace()).collect();
    if compact == "#[test]" || compact.ends_with("::test]") || compact.contains("::test(") {
        return true;
    }
    if let Some(idx) = compact.find("cfg(") {
        let rest = &compact[idx + 4..];
        return rest
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|tok| tok == "test");
    }
    false
}

fn diff_has_prod_changes(files: &[FileDiff], rust_cache: &RustTestCache<'_>) -> bool {
    for file in files {
        if file.is_binary || !is_prod_code_path(&file.new_path) {
            continue;
        }
        if file.is_deleted || file.is_new {
            return true;
        }
        let lang = Lang::from_path(&file.new_path);
        if lang != Lang::Rust {
            if !file.hunks.is_empty() {
                return true;
            }
            continue;
        }
        let test_ranges = rust_cache
            .get(file.new_path.as_str())
            .map(|(_, r)| r.as_slice())
            .unwrap_or(&[]);
        for hunk in &file.hunks {
            if hunk_is_pure_rust_cfg_test_deletion(hunk) {
                continue;
            }
            if test_ranges.is_empty() || hunk_touches_outside_ranges(hunk, test_ranges) {
                return true;
            }
        }
    }
    false
}

fn rust_cfg_test_line_ranges(tree: Option<&Tree>, source: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    if let Some(t) = tree {
        let mut stack = vec![t.root_node()];
        while let Some(node) = stack.pop() {
            if matches!(node.kind(), "mod_item" | "function_item" | "impl_item")
                && inside_rust_cfg_test(node, source)
            {
                let start = node.start_position().row + 1;
                let end = node.end_position().row + 1;
                ranges.push((start, end));
                continue;
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
    }
    if ranges.is_empty() {
        // Fallback if tree-sitter failed on a syntax-broken Rust file.
        if let Some(start) = source
            .lines()
            .enumerate()
            .find(|(_, l)| l.replace(' ', "").contains("#[cfg(test)]"))
            .map(|(idx, _)| idx + 1)
        {
            let end = source.lines().count().max(start);
            ranges.push((start, end));
        }
    }
    ranges
}

fn line_in_ranges(line: usize, ranges: &[(usize, usize)]) -> bool {
    ranges
        .iter()
        .any(|(start, end)| line >= *start && line <= *end)
}

fn hunk_touches_rust_test_ranges(hunk: &Hunk, ranges: &[(usize, usize)]) -> bool {
    if !hunk.added.is_empty() {
        return hunk.added.iter().any(|a| line_in_ranges(a.line_no, ranges));
    }
    // Pure deletion hunk inside a Rust file: anchor on new_start (or old_start as fallback).
    line_in_ranges(hunk.new_start.max(1), ranges) || line_in_ranges(hunk.old_start.max(1), ranges)
}

fn hunk_touches_outside_ranges(hunk: &Hunk, ranges: &[(usize, usize)]) -> bool {
    if !hunk.added.is_empty() {
        return hunk
            .added
            .iter()
            .any(|a| !line_in_ranges(a.line_no, ranges));
    }
    !line_in_ranges(hunk.new_start.max(1), ranges)
}

fn collect_added_test_names(files: &[FileDiff], rust_cache: &RustTestCache<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for file in files {
        if file.is_binary || file.is_deleted {
            continue;
        }
        let in_test_file = is_test_file(&file.new_path);
        let lang = Lang::from_path(&file.new_path);
        if !in_test_file && lang != Lang::Rust {
            continue;
        }
        if !lang.is_supported_ast() {
            continue;
        }
        let rust_test_ranges: &[(usize, usize)] = if lang == Lang::Rust && !in_test_file {
            match rust_cache.get(file.new_path.as_str()) {
                Some((_, r)) if !r.is_empty() => r.as_slice(),
                _ => continue,
            }
        } else {
            &[]
        };

        for hunk in &file.hunks {
            if hunk.added.is_empty() {
                continue;
            }
            if lang == Lang::Rust
                && !in_test_file
                && !hunk_touches_rust_test_ranges(hunk, rust_test_ranges)
            {
                continue;
            }
            let added_lines: Vec<&str> = hunk.added.iter().map(|a| a.content.as_str()).collect();
            for name in extract_test_names(&added_lines, lang) {
                names.insert(name);
            }
        }
    }
    names
}

fn extract_removed_test_names_from_file(file: &FileDiff, lang: Lang) -> Vec<String> {
    let mut names = Vec::new();
    for hunk in &file.hunks {
        let removed_lines: Vec<&str> = hunk.removed.iter().map(|r| r.content.as_str()).collect();
        names.extend(extract_test_names(&removed_lines, lang));
    }
    names
}

fn rust_fn_name_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?:<|\()",
        )
        .expect("valid rust fn name regex")
    })
}

fn py_test_fn_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\s*(?:async\s+)?def\s+(test_[A-Za-z0-9_]*)\s*\(")
            .expect("valid python test fn regex")
    })
}

fn js_test_call_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"^\s*(?:it|test)(?:\.(?:only|skip|concurrent|todo|each))?\s*\(\s*(?:'([^']+)'|"([^"]+)"|`([^`]+)`)"#,
        )
        .expect("valid js test call regex")
    })
}

fn extract_test_names(lines: &[&str], lang: Lang) -> Vec<String> {
    let mut names = Vec::new();
    let mut seen = HashSet::new();

    match lang {
        Lang::Rust => {
            let fn_re = rust_fn_name_re();
            let mut pending_test_attr = false;
            for line in lines {
                let trimmed = line.trim();
                if trimmed.is_empty() || is_comment_line(trimmed, lang) {
                    continue;
                }
                if trimmed.starts_with("#[") {
                    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
                    if compact == "#[test]"
                        || compact.ends_with("::test]")
                        || compact.contains("::test(")
                    {
                        pending_test_attr = true;
                    }
                    continue;
                }
                if let Some(caps) = fn_re.captures(line) {
                    if let Some(m) = caps.get(1) {
                        let ident = m.as_str();
                        if (pending_test_attr || ident.starts_with("test_"))
                            && seen.insert(ident.to_string())
                        {
                            names.push(ident.to_string());
                        }
                    }
                    pending_test_attr = false;
                } else {
                    pending_test_attr = false;
                }
            }
        }
        Lang::Python => {
            let re = py_test_fn_re();
            for line in lines {
                if is_comment_line(line, lang) {
                    continue;
                }
                if let Some(caps) = re.captures(line) {
                    if let Some(m) = caps.get(1) {
                        let ident = m.as_str();
                        if seen.insert(ident.to_string()) {
                            names.push(ident.to_string());
                        }
                    }
                }
            }
        }
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
            let re = js_test_call_re();
            for line in lines {
                if is_comment_line(line, lang) {
                    continue;
                }
                if let Some(caps) = re.captures(line) {
                    let title = caps
                        .get(1)
                        .or_else(|| caps.get(2))
                        .or_else(|| caps.get(3))
                        .map(|m| m.as_str());
                    if let Some(t) = title {
                        if seen.insert(t.to_string()) {
                            names.push(t.to_string());
                        }
                    }
                }
            }
        }
        Lang::Other => {}
    }

    names
}

fn collect_multiline_assertion_spans(tree: &Tree, lang: Lang, source: &str) -> Vec<(usize, usize)> {
    let re = assertion_re();
    let mut spans = Vec::new();
    let mut stack = vec![tree.root_node()];

    while let Some(node) = stack.pop() {
        let start_line = node.start_position().row + 1;
        let end_line = node.end_position().row + 1;
        if end_line > start_line {
            let is_assertion_node = match lang {
                Lang::Rust => {
                    node.kind() == "macro_invocation"
                        && node
                            .child_by_field_name("macro")
                            .map(|m| {
                                let name = node_text(m, source);
                                name.starts_with("assert") || name.starts_with("debug_assert")
                            })
                            .unwrap_or(false)
                }
                Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
                    node.kind() == "call_expression"
                        && node_text(node, source)
                            .lines()
                            .next()
                            .map(|first| re.is_match(first))
                            .unwrap_or(false)
                }
                Lang::Python => {
                    node.kind() == "assert_statement"
                        || (node.kind() == "call"
                            && node_text(node, source)
                                .lines()
                                .next()
                                .map(|first| re.is_match(first))
                                .unwrap_or(false))
                }
                Lang::Other => false,
            };
            if is_assertion_node {
                spans.push((start_line, end_line));
                continue;
            }
        }

        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }

    spans
}

fn strip_line_comment(line: &str, lang: Lang) -> &str {
    let bytes = line.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    let mut escaped = false;
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if (in_single || in_double || in_backtick) && b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        match b {
            b'\'' if !in_double && !in_backtick => {
                if lang == Lang::Rust {
                    // Skip Rust char literals like `'"'` or `'/'` without confusing lifetimes `'a`.
                    if bytes.get(i + 1) == Some(&b'\\') && bytes.get(i + 3) == Some(&b'\'') {
                        i += 4;
                        continue;
                    }
                    if bytes.get(i + 2) == Some(&b'\'') {
                        i += 3;
                        continue;
                    }
                } else {
                    in_single = !in_single;
                }
            }
            b'"' if !in_single && !in_backtick => in_double = !in_double,
            b'`' if !in_single && !in_double && lang != Lang::Rust && lang != Lang::Python => {
                in_backtick = !in_backtick;
            }
            b'#' if lang == Lang::Python && !in_single && !in_double => {
                return &line[..i];
            }
            b'/' if lang != Lang::Python
                && !in_single
                && !in_double
                && !in_backtick
                && i + 1 < bytes.len()
                && bytes[i + 1] == b'/' =>
            {
                return &line[..i];
            }
            _ => {}
        }
        i += 1;
    }
    line
}

fn normalize_compact(lines: &[&str], lang: Lang) -> String {
    let mut out = String::new();
    for line in lines {
        if is_comment_line(line, lang) {
            continue;
        }
        let code = strip_line_comment(line, lang);
        let mut iter = code.chars().filter(|c| !c.is_whitespace()).peekable();
        while let Some(ch) = iter.next() {
            if ch == ',' && matches!(iter.peek(), Some(')' | ']' | '}')) {
                continue;
            }
            out.push(ch);
        }
    }
    // Strip trailing commas across line boundaries (e.g. `,` at end of one line before `)` on next).
    if out.contains(",)") || out.contains(",]") || out.contains(",}") {
        let mut cleaned = String::with_capacity(out.len());
        let mut iter = out.chars().peekable();
        while let Some(ch) = iter.next() {
            if ch == ',' && matches!(iter.peek(), Some(')' | ']' | '}')) {
                continue;
            }
            cleaned.push(ch);
        }
        out = cleaned;
    }
    while out.ends_with(';') {
        out.pop();
    }
    out
}

fn check_mutated_assertion_hunk(
    file: &FileDiff,
    hunk: &Hunk,
    lang: Lang,
    removes_named_test_fn: bool,
    assertion_spans: &[(usize, usize)],
    out: &mut Vec<Finding>,
) {
    let re = assertion_re();
    let fn_re = test_fn_def_re();
    let removes_test_fn =
        removes_named_test_fn || hunk.removed.iter().any(|r| fn_re.is_match(&r.content));
    if removes_test_fn {
        return;
    }

    let removed_asserts: Vec<&str> = hunk
        .removed
        .iter()
        .filter(|r| !is_comment_line(&r.content, lang) && re.is_match(&r.content))
        .map(|r| r.content.as_str())
        .collect();

    let added_assert_lines: Vec<usize> = hunk
        .added
        .iter()
        .filter(|a| !is_comment_line(&a.content, lang) && re.is_match(&a.content))
        .map(|a| a.line_no)
        .collect();

    let commented_out_assert = hunk
        .added
        .iter()
        .any(|a| is_comment_line(&a.content, lang) && re.is_match(&a.content));

    // Avoid duplicating findings already flagged as `test-integrity/deleted-assertion` (Error).
    if !removed_asserts.is_empty()
        && (commented_out_assert || removed_asserts.len() > added_assert_lines.len())
    {
        return;
    }

    let removed_all: Vec<&str> = hunk.removed.iter().map(|r| r.content.as_str()).collect();
    let added_all: Vec<&str> = hunk.added.iter().map(|a| a.content.as_str()).collect();
    let removed_compact = normalize_compact(&removed_all, lang);
    let added_compact = normalize_compact(&added_all, lang);

    // Pure formatting / line-wrapping / comment-only edits are never assertion mutations.
    if removed_compact.is_empty() || removed_compact == added_compact {
        return;
    }

    if !removed_asserts.is_empty() {
        // Exact per-line normalized match avoids substring escapes like `assert x==1` vs `assert x==10`.
        let added_line_norms: HashSet<String> = hunk
            .added
            .iter()
            .filter(|a| !is_comment_line(&a.content, lang))
            .map(|a| normalize_compact(&[a.content.as_str()], lang))
            .filter(|s| !s.is_empty())
            .collect();
        let all_preserved = removed_asserts.iter().all(|ra| {
            let norm = normalize_compact(&[*ra], lang);
            !norm.is_empty() && added_line_norms.contains(&norm)
        });
        if all_preserved {
            return;
        }
        let line = added_assert_lines
            .first()
            .copied()
            .or_else(|| hunk.added.first().map(|a| a.line_no))
            .unwrap_or_else(|| hunk.new_start.max(1));
        out.push(Finding {
            rule: "test-integrity/mutated-assertion".to_string(),
            severity: Severity::Warn,
            file: file.new_path.clone(),
            line,
            message: format!(
                "rewrote {} existing test assertion(s) while modifying production code in the same diff",
                removed_asserts.len()
            ),
            hint: "verify the specification truly changed rather than adjusting assertions to fit broken code (suppress with `diffvet:allow(test-integrity/mutated-assertion)`)"
                .to_string(),
        });
        return;
    }

    // Multi-line assertion inner edit (including pure line deletion inside an existing assertion).
    let added_line_set: HashSet<usize> = hunk.added.iter().map(|a| a.line_no).collect();
    let mutated_line = if !hunk.added.is_empty() {
        hunk.added.iter().find_map(|a| {
            if is_comment_line(&a.content, lang) {
                return None;
            }
            let inside_existing_assert = assertion_spans.iter().any(|(start, end)| {
                a.line_no > *start && a.line_no <= *end && !added_line_set.contains(start)
            });
            inside_existing_assert.then_some(a.line_no)
        })
    } else {
        // Pure deletion hunk inside a multi-line assertion (e.g., removing an element/clause):
        // in `-U0` unified diff, `new_start` is the surviving line immediately before the deletion.
        let anchor = hunk.new_start;
        let inside_existing_assert = assertion_spans
            .iter()
            .any(|(start, end)| anchor >= *start && anchor < *end);
        inside_existing_assert.then_some(anchor.max(1))
    };

    if let Some(line) = mutated_line {
        out.push(Finding {
            rule: "test-integrity/mutated-assertion".to_string(),
            severity: Severity::Warn,
            file: file.new_path.clone(),
            line,
            message:
                "modified expected/argument line(s) inside an existing multi-line test assertion alongside production code changes"
                    .to_string(),
            hint: "verify the specification truly changed rather than adjusting assertions to fit broken code (suppress with `diffvet:allow(test-integrity/mutated-assertion)`)"
                .to_string(),
        });
    }
}
