use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineChange {
    pub line_no: usize,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub added: Vec<LineChange>,
    pub removed: Vec<LineChange>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub old_path: Option<String>,
    pub new_path: String,
    pub is_new: bool,
    pub is_deleted: bool,
    pub is_binary: bool,
    pub hunks: Vec<Hunk>,
}

impl FileDiff {
    pub fn added_line_numbers(&self) -> BTreeSet<usize> {
        let mut set = BTreeSet::new();
        for h in &self.hunks {
            for a in &h.added {
                set.insert(a.line_no);
            }
        }
        set
    }

    pub fn added_lines_map(&self) -> BTreeMap<usize, &str> {
        let mut map = BTreeMap::new();
        for h in &self.hunks {
            for a in &h.added {
                map.insert(a.line_no, a.content.as_str());
            }
        }
        map
    }

    pub fn added_count(&self) -> usize {
        self.hunks.iter().map(|h| h.added.len()).sum()
    }
}

/// Parse a unified `git diff --unified=0` (or standard unified diff) into structured file diffs.
pub fn parse_unified_diff(input: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut current: Option<FileDiff> = None;
    let mut current_hunk: Option<Hunk> = None;
    let mut old_line = 0usize;
    let mut new_line = 0usize;

    let flush_hunk = |cur: &mut Option<FileDiff>, hunk: &mut Option<Hunk>| {
        if let (Some(f), Some(h)) = (cur.as_mut(), hunk.take()) {
            f.hunks.push(h);
        }
    };

    for raw_line in input.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        if let Some(rest) = line.strip_prefix("diff --git ") {
            flush_hunk(&mut current, &mut current_hunk);
            if let Some(f) = current.take() {
                files.push(f);
            }
            let (old_p, new_p) = parse_diff_git_header(rest);
            current = Some(FileDiff {
                old_path: Some(old_p),
                new_path: new_p,
                is_new: false,
                is_deleted: false,
                is_binary: false,
                hunks: Vec::new(),
            });
            continue;
        }

        let Some(file) = current.as_mut() else {
            continue;
        };

        if line.starts_with("new file mode ") {
            file.is_new = true;
            file.old_path = None;
            continue;
        }
        if line.starts_with("deleted file mode ") {
            file.is_deleted = true;
            continue;
        }
        if line.starts_with("Binary files ") || line == "GIT binary patch" {
            file.is_binary = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("rename from ") {
            file.old_path = Some(unquote_git_path(rest));
            continue;
        }
        if let Some(rest) = line.strip_prefix("rename to ") {
            file.new_path = unquote_git_path(rest);
            continue;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            if rest == "/dev/null" {
                file.is_new = true;
                file.old_path = None;
            } else {
                file.old_path = Some(strip_ab_prefix(&unquote_git_path(rest)));
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            if rest == "/dev/null" {
                file.is_deleted = true;
            } else {
                file.new_path = strip_ab_prefix(&unquote_git_path(rest));
            }
            continue;
        }
        if line.starts_with("@@ ") {
            if let Some(h) = current_hunk.take() {
                file.hunks.push(h);
            }
            if let Some((os, oc, ns, nc)) = parse_hunk_header(line) {
                old_line = os;
                new_line = ns;
                current_hunk = Some(Hunk {
                    old_start: os,
                    old_count: oc,
                    new_start: ns,
                    new_count: nc,
                    added: Vec::new(),
                    removed: Vec::new(),
                });
            }
            continue;
        }

        if let Some(hunk) = current_hunk.as_mut() {
            if line == "\\ No newline at end of file" {
                continue;
            }
            if let Some(added) = line.strip_prefix('+') {
                hunk.added.push(LineChange {
                    line_no: new_line,
                    content: added.to_string(),
                });
                new_line += 1;
            } else if let Some(removed) = line.strip_prefix('-') {
                hunk.removed.push(LineChange {
                    line_no: old_line,
                    content: removed.to_string(),
                });
                old_line += 1;
            } else if line.starts_with(' ') {
                old_line += 1;
                new_line += 1;
            }
        }
    }

    flush_hunk(&mut current, &mut current_hunk);
    if let Some(f) = current.take() {
        files.push(f);
    }
    files
}

fn parse_diff_git_header(rest: &str) -> (String, String) {
    // Handle both `a/foo b/foo` and `"a/foo bar" "b/foo bar"`.
    if rest.starts_with('"') {
        let mut parts = Vec::new();
        let mut cur = String::new();
        let mut in_quotes = false;
        let mut escaped = false;
        for ch in rest.chars() {
            if escaped {
                cur.push(ch);
                escaped = false;
                continue;
            }
            match ch {
                '\\' if in_quotes => {
                    cur.push(ch);
                    escaped = true;
                }
                '"' => {
                    in_quotes = !in_quotes;
                    if !in_quotes {
                        parts.push(unquote_git_path(&format!("\"{cur}\"")));
                        cur.clear();
                    }
                }
                ' ' if !in_quotes => {}
                _ => cur.push(ch),
            }
        }
        if parts.len() >= 2 {
            return (strip_ab_prefix(&parts[0]), strip_ab_prefix(&parts[1]));
        }
    }
    if let Some((a, b)) = rest.split_once(" b/") {
        return (strip_ab_prefix(a), b.to_string());
    }
    let mut split = rest.split_whitespace();
    let a = split.next().unwrap_or("");
    let b = split.next().unwrap_or(a);
    (strip_ab_prefix(a), strip_ab_prefix(b))
}

fn strip_ab_prefix(p: &str) -> String {
    p.strip_prefix("a/")
        .or_else(|| p.strip_prefix("b/"))
        .unwrap_or(p)
        .to_string()
}

fn unquote_git_path(s: &str) -> String {
    let trimmed = s.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        let mut bytes = Vec::with_capacity(inner.len());
        let raw = inner.as_bytes();
        let mut i = 0;
        while i < raw.len() {
            if raw[i] == b'\\' && i + 1 < raw.len() {
                match raw[i + 1] {
                    b'n' => {
                        bytes.push(b'\n');
                        i += 2;
                    }
                    b't' => {
                        bytes.push(b'\t');
                        i += 2;
                    }
                    b'\\' => {
                        bytes.push(b'\\');
                        i += 2;
                    }
                    b'"' => {
                        bytes.push(b'"');
                        i += 2;
                    }
                    b'0'..=b'7' if i + 3 < raw.len() => {
                        if let Ok(oct) = std::str::from_utf8(&raw[i + 1..i + 4]) {
                            if let Ok(val) = u8::from_str_radix(oct, 8) {
                                bytes.push(val);
                                i += 4;
                                continue;
                            }
                        }
                        bytes.push(raw[i]);
                        i += 1;
                    }
                    _ => {
                        bytes.push(raw[i + 1]);
                        i += 2;
                    }
                }
            } else {
                bytes.push(raw[i]);
                i += 1;
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        trimmed.to_string()
    }
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    // Format: @@ -old_start[,old_count] +new_start[,new_count] @@ ...
    let rest = line.strip_prefix("@@ ")?;
    let end = rest.find(" @@")?;
    let body = &rest[..end];
    let mut parts = body.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let (os, oc) = parse_range(old_part)?;
    let (ns, nc) = parse_range(new_part)?;
    Some((os, oc, ns, nc))
}

fn parse_range(s: &str) -> Option<(usize, usize)> {
    if let Some((a, b)) = s.split_once(',') {
        Some((a.parse().ok()?, b.parse().ok()?))
    } else {
        Some((s.parse().ok()?, 1))
    }
}

#[derive(Debug, Clone)]
pub enum DiffTarget {
    /// Working tree vs HEAD (includes both staged and unstaged changes for tracked files, plus untracked new files optionally).
    WorkingTree,
    /// Staged changes only (`git diff --cached`).
    Staged,
    /// Compare against a base ref (`<base>...HEAD` or `<base>..HEAD`).
    Base(String),
    /// Compare an explicit range (`a..b` or `a...b`).
    Range(String),
}

pub fn git_repo_root(cwd: &Path) -> Result<std::path::PathBuf, String> {
    let out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "not a git repository: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok(std::path::PathBuf::from(root))
}

pub fn collect_git_diff(repo_root: &Path, target: &DiffTarget) -> Result<String, String> {
    let mut args = vec![
        "-c",
        "core.quotepath=false",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--unified=0",
    ];
    let range_owned: String;
    match target {
        DiffTarget::Staged => args.push("--cached"),
        DiffTarget::WorkingTree => {
            // Check whether HEAD exists; on unborn branches fall back to `--cached`.
            let head_ok = Command::new("git")
                .args(["rev-parse", "--verify", "HEAD"])
                .current_dir(repo_root)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            if head_ok {
                args.push("HEAD");
            } else {
                args.push("--cached");
            }
        }
        DiffTarget::Base(base) => {
            range_owned = format!("{base}...HEAD");
            args.push(&range_owned);
        }
        DiffTarget::Range(range) => {
            range_owned = range.clone();
            args.push(&range_owned);
        }
    }

    let out = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output()
        .map_err(|e| format!("failed to run git diff: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git diff failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Batch-read target file contents in a single `git cat-file --batch` call (or direct disk reads for WorkingTree).
pub fn read_target_files(
    repo_root: &Path,
    target: &DiffTarget,
    rel_paths: &[String],
) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::with_capacity(rel_paths.len());
    if rel_paths.is_empty() {
        return out;
    }

    if matches!(target, DiffTarget::WorkingTree) {
        for rel in rel_paths {
            if let Ok(content) = std::fs::read_to_string(repo_root.join(rel)) {
                out.insert(rel.clone(), content);
            }
        }
        return out;
    }

    let rev_prefix: String = match target {
        DiffTarget::Staged => String::new(),
        DiffTarget::Base(_) => "HEAD".to_string(),
        DiffTarget::Range(r) => r
            .rsplit_once("...")
            .or_else(|| r.rsplit_once(".."))
            .map(|(_, rhs)| if rhs.is_empty() { "HEAD" } else { rhs })
            .unwrap_or("HEAD")
            .to_string(),
        DiffTarget::WorkingTree => unreachable!(),
    };

    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::Stdio;

    let Ok(mut child) = Command::new("git")
        .args(["cat-file", "--batch"])
        .current_dir(repo_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return out;
    };

    if let Some(mut stdin) = child.stdin.take() {
        for rel in rel_paths {
            let _ = writeln!(stdin, "{rev_prefix}:{rel}");
        }
    }

    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        for rel in rel_paths {
            let mut header = String::new();
            if reader.read_line(&mut header).unwrap_or(0) == 0 {
                break;
            }
            let h = header.trim_end();
            if h.ends_with(" missing") {
                continue;
            }
            let size: usize = h
                .rsplit_once(' ')
                .and_then(|(_, sz)| sz.parse().ok())
                .unwrap_or(0);
            let mut buf = vec![0u8; size];
            if reader.read_exact(&mut buf).is_err() {
                break;
            }
            // Consume trailing LF separator after object bytes.
            let mut lf = [0u8; 1];
            let _ = reader.read_exact(&mut lf);
            out.insert(rel.clone(), String::from_utf8_lossy(&buf).into_owned());
        }
    }
    let _ = child.wait();
    out
}

/// Read the content of a file at the current target revision (working tree, index, or HEAD).
pub fn read_target_file(repo_root: &Path, target: &DiffTarget, rel_path: &str) -> Option<String> {
    read_target_files(repo_root, target, &[rel_path.to_string()]).remove(rel_path)
}

/// Check whether HEAD (or range commits) are cryptographically signed.
/// Accepts git `%G?` `G`/`U`, and also inspects raw `gpgsig ` headers for SSH-signed commits when
/// local `gpg.ssh.allowedSignersFile` is not configured.
pub fn check_unsigned_commits(
    repo_root: &Path,
    target: &DiffTarget,
) -> Result<Vec<String>, String> {
    let range = match target {
        DiffTarget::Base(base) => format!("{base}..HEAD"),
        DiffTarget::Range(r) => r.clone(),
        DiffTarget::WorkingTree | DiffTarget::Staged => "-n1".to_string(),
    };
    let mut cmd = Command::new("git");
    cmd.current_dir(repo_root)
        .args(["log", "--pretty=format:%H %h %G? %s"]);
    if range == "-n1" {
        cmd.arg("-n").arg("1");
    } else {
        cmd.arg(&range);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("failed to run git log: {e}"))?;
    if !out.status.success() {
        return Ok(Vec::new());
    }
    let mut unsigned = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.splitn(4, ' ');
        let full_sha = parts.next().unwrap_or("");
        let short_sha = parts.next().unwrap_or("");
        let sig = parts.next().unwrap_or("");
        let subj = parts.next().unwrap_or("");
        if full_sha.is_empty() || matches!(sig, "G" | "U") {
            continue;
        }
        // When SSH allowedSignersFile is absent locally, git reports `N` even on signed commits.
        if sig == "N" && commit_has_signature_header(repo_root, full_sha) {
            continue;
        }
        unsigned.push(format!("{short_sha} ({subj})"));
    }
    Ok(unsigned)
}

fn commit_has_signature_header(repo_root: &Path, sha: &str) -> bool {
    let Ok(out) = Command::new("git")
        .args(["cat-file", "-p", sha])
        .current_dir(repo_root)
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if line.is_empty() {
            break;
        }
        if line.starts_with("gpgsig -----BEGIN ") {
            return true;
        }
    }
    false
}
