pub mod slop;
pub mod test_integrity;

use crate::lang::Lang;
use tree_sitter::{Node, Parser, Tree};

pub fn parse_source(lang: Lang, source: &str) -> Option<Tree> {
    let mut parser = Parser::new();
    let ts_lang: tree_sitter::Language = match lang {
        Lang::Rust => tree_sitter_rust::LANGUAGE.into(),
        Lang::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        Lang::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
        Lang::Python => tree_sitter_python::LANGUAGE.into(),
        Lang::Other => return None,
    };
    parser.set_language(&ts_lang).ok()?;
    parser.parse(source, None)
}

pub fn node_text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or("")
}

fn is_rust_cfg_test_attr(attr: &str) -> bool {
    let compact: String = attr.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.starts_with("#[test]") || compact.ends_with("::test]") || compact.contains("::test(")
    {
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

/// Returns true if a Rust AST node sits inside a `#[cfg(test)]` or `#[cfg(all(test, ...))]` item.
pub fn inside_rust_cfg_test(node: Node<'_>, source: &str) -> bool {
    let mut cur = Some(node);
    while let Some(n) = cur {
        if matches!(n.kind(), "mod_item" | "function_item" | "impl_item")
            && has_preceding_rust_attr(n, source, is_rust_cfg_test_attr)
        {
            return true;
        }
        cur = n.parent();
    }
    false
}

/// Checks adjacent preceding `attribute_item` siblings in Rust AST.
pub fn has_preceding_rust_attr<F>(node: Node<'_>, source: &str, pred: F) -> bool
where
    F: Fn(&str) -> bool,
{
    let mut sib = node.prev_named_sibling();
    while let Some(s) = sib {
        if s.kind() == "attribute_item" {
            if pred(node_text(s, source)) {
                return true;
            }
            sib = s.prev_named_sibling();
        } else if s.kind() == "line_comment" || s.kind() == "block_comment" {
            sib = s.prev_named_sibling();
        } else {
            break;
        }
    }
    false
}

/// Extract import/use module specifiers on added lines using AST for accuracy.
pub fn collect_added_imports(
    lang: Lang,
    source: &str,
    added_lines: &std::collections::BTreeSet<usize>,
) -> Vec<(usize, String)> {
    let Some(tree) = parse_source(lang, source) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        let start_line = node.start_position().row + 1;
        let end_line = node.end_position().row + 1;
        let touches_added = added_lines.range(start_line..=end_line).next().is_some();

        let is_import_node = match lang {
            Lang::Rust => {
                node.kind() == "use_declaration" || node.kind() == "extern_crate_declaration"
            }
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
                node.kind() == "import_statement"
                    || (node.kind() == "call_expression"
                        && node
                            .child_by_field_name("function")
                            .map(|f| node_text(f, source) == "require")
                            .unwrap_or(false))
            }
            Lang::Python => {
                node.kind() == "import_statement" || node.kind() == "import_from_statement"
            }
            Lang::Other => false,
        };

        if is_import_node && touches_added {
            out.push((start_line, node_text(node, source).to_string()));
            continue;
        }

        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    out.sort_by_key(|(line, _)| *line);
    out
}
