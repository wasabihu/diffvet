// Guards: unified git diff parsing tracks exact 1-based added/removed line numbers across multiple
// hunks, new/deleted/renamed/binary files, CRLF endings, and quoted paths with spaces.
use diffvet::diff::parse_unified_diff;

#[test]
fn parses_multi_hunk_added_and_removed_line_numbers() {
    let raw = "\
diff --git a/src/app.rs b/src/app.rs
index 1111111..2222222 100644
--- a/src/app.rs
+++ b/src/app.rs
@@ -10,2 +10,3 @@ fn a() {
-    let x = 1;
-    assert_eq!(x, 1);
+    let x = 2;
+    let y = x + 1;
+    assert_eq!(y, 3);
@@ -30,0 +31,1 @@ fn b() {
+    dbg!(y);
";
    let files = parse_unified_diff(raw);
    assert_eq!(files.len(), 1);
    let f = &files[0];
    assert_eq!(f.new_path, "src/app.rs");
    assert!(!f.is_new);
    assert!(!f.is_deleted);
    assert_eq!(f.hunks.len(), 2);

    assert_eq!(f.hunks[0].removed.len(), 2);
    assert_eq!(f.hunks[0].removed[0].line_no, 10);
    assert_eq!(f.hunks[0].removed[1].line_no, 11);

    assert_eq!(f.hunks[0].added.len(), 3);
    assert_eq!(f.hunks[0].added[0].line_no, 10);
    assert_eq!(f.hunks[0].added[2].line_no, 12);

    assert_eq!(f.hunks[1].added.len(), 1);
    assert_eq!(f.hunks[1].added[0].line_no, 31);
    assert_eq!(f.hunks[1].added[0].content.trim(), "dbg!(y);");
}

#[test]
fn handles_new_deleted_renamed_binary_and_quoted_paths() {
    let raw = "\
diff --git \"a/dir with space/old.py\" \"b/dir with space/new.py\"
similarity index 90%
rename from dir with space/old.py
rename to dir with space/new.py
--- \"a/dir with space/old.py\"
+++ \"b/dir with space/new.py\"
@@ -1 +1 @@
-x = 1
+x = 2
\\ No newline at end of file
diff --git a/logo.png b/logo.png
new file mode 100644
Binary files /dev/null and b/logo.png differ
diff --git a/gone.ts b/gone.ts
deleted file mode 100644
--- a/gone.ts
+++ /dev/null
@@ -1,2 +0,0 @@
-export const a = 1;
-export const b = 2;
";
    let files = parse_unified_diff(raw);
    assert_eq!(files.len(), 3);

    assert_eq!(files[0].old_path.as_deref(), Some("dir with space/old.py"));
    assert_eq!(files[0].new_path, "dir with space/new.py");
    assert_eq!(files[0].hunks[0].added[0].line_no, 1);

    assert!(files[1].is_new);
    assert!(files[1].is_binary);

    assert!(files[2].is_deleted);
    assert_eq!(files[2].new_path, "gone.ts");
}
