use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    Python,
    Other,
}

impl Lang {
    pub fn from_path(path: &str) -> Self {
        let ext = Path::new(path)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "rs" => Lang::Rust,
            "ts" | "mts" | "cts" => Lang::TypeScript,
            "tsx" => Lang::Tsx,
            "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
            "py" | "pyi" => Lang::Python,
            _ => Lang::Other,
        }
    }

    pub fn is_supported_ast(self) -> bool {
        !matches!(self, Lang::Other)
    }
}

/// Conservative heuristic: is this file clearly a test / fixture / benchmark file?
pub fn is_test_file(path: &str) -> bool {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('/').collect();
    if parts.iter().any(|p| {
        matches!(
            *p,
            "tests"
                | "test"
                | "__tests__"
                | "spec"
                | "specs"
                | "e2e"
                | "fixtures"
                | "benches"
                | "examples"
        )
    }) {
        return true;
    }
    let file = parts.last().copied().unwrap_or("");
    file.starts_with("test_")
        || file.ends_with("_test.rs")
        || file.ends_with("_tests.rs")
        || file.ends_with("_test.py")
        || file.ends_with("_tests.py")
        || file.contains(".test.")
        || file.contains(".spec.")
        || file == "conftest.py"
}

pub fn is_lockfile(path: &str) -> bool {
    let file = Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    matches!(
        file,
        "Cargo.lock"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "uv.lock"
            | "poetry.lock"
            | "Pipfile.lock"
            | "bun.lockb"
            | "bun.lock"
    )
}

/// Returns true for non-test source/script/query files that count as production code changes
/// when gating cross-file test-tampering checks.
pub fn is_prod_code_path(path: &str) -> bool {
    if is_test_file(path) || is_lockfile(path) {
        return false;
    }
    let ext = Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "rs" | "ts"
            | "mts"
            | "cts"
            | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "py"
            | "pyi"
            | "go"
            | "java"
            | "kt"
            | "kts"
            | "c"
            | "cc"
            | "cpp"
            | "cxx"
            | "h"
            | "hpp"
            | "cs"
            | "rb"
            | "php"
            | "swift"
            | "scala"
            | "zig"
            | "ex"
            | "exs"
            | "lua"
            | "sql"
            | "sh"
            | "bash"
            | "zsh"
            | "svelte"
            | "vue"
            | "astro"
            | "html"
            | "css"
            | "scss"
    )
}
