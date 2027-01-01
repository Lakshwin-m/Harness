use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_DIFF_CHARS: usize = 120_000;
const MAX_SUMMARY_CHARS: usize = 8_000;

static NEXT_EDIT_INDEX: AtomicU64 = AtomicU64::new(0);

pub struct EditSnapshot {
    project_root: PathBuf,
    index_path: PathBuf,
    ready: bool,
}

impl EditSnapshot {
    pub fn capture(project_root: &Path) -> Self {
        let id = NEXT_EDIT_INDEX.fetch_add(1, Ordering::Relaxed);
        let index_path =
            std::env::temp_dir().join(format!("harness-edit-index-{}-{id}", std::process::id()));
        let _ = std::fs::remove_file(&index_path);
        let mut snapshot = Self {
            project_root: project_root.to_path_buf(),
            index_path,
            ready: false,
        };
        let inside = git_output_with_index(
            &snapshot.project_root,
            &snapshot.index_path,
            &["rev-parse", "--is-inside-work-tree"],
        )
        .map(|output| {
            output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "true"
        })
        .unwrap_or(false);
        if inside
            && let Ok(output) = git_output_with_index(
                &snapshot.project_root,
                &snapshot.index_path,
                &["add", "-A", "--", "."],
            )
            && output.status.success()
        {
            snapshot.ready = true;
        }
        snapshot
    }

    pub fn diff(&self) -> Option<String> {
        if !self.ready {
            return None;
        }
        let _ = git_output_with_index(
            &self.project_root,
            &self.index_path,
            &["add", "-N", "--", "."],
        );
        let output = git_output_with_index(
            &self.project_root,
            &self.index_path,
            &[
                "-c",
                "core.quotepath=false",
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--unified=3",
                "--",
                ".",
            ],
        )
        .ok()?;
        if !output.status.success() {
            return None;
        }
        let diff = String::from_utf8_lossy(&output.stdout);
        let diff = clip_chars(&diff, MAX_DIFF_CHARS);
        (!diff.trim().is_empty()).then_some(diff)
    }
}

impl Drop for EditSnapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.index_path);
        let lock_path = PathBuf::from(format!("{}.lock", self.index_path.display()));
        let _ = std::fs::remove_file(lock_path);
    }
}

fn git_output_with_index(
    project_root: &Path,
    index_path: &Path,
    args: &[&str],
) -> std::io::Result<Output> {
    let mut command = Command::new("git");
    command
        .arg("--no-pager")
        .arg("-C")
        .arg(project_root)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_INDEX_FILE", index_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.output()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeSet {
    pub summary: String,
    pub diff: String,
    pub notice: Option<String>,
    pub in_repository: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    File,
    Hunk,
    Added,
    Removed,
    Context,
    Meta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
}

pub fn collect(project_root: &Path) -> ChangeSet {
    let inside = match git_output(project_root, &["rev-parse", "--is-inside-work-tree"]) {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim() == "true"
        }
        Ok(_) => false,
        Err(error) => {
            return ChangeSet {
                summary: "Git changes unavailable".to_string(),
                diff: String::new(),
                notice: Some(format!("Could not run git: {error}")),
                in_repository: false,
            };
        }
    };
    if !inside {
        return ChangeSet {
            summary: "Git changes unavailable".to_string(),
            diff: String::new(),
            notice: Some("This project is not a Git working tree.".to_string()),
            in_repository: false,
        };
    }

    let status = git_text(
        project_root,
        &[
            "-c",
            "core.quotepath=false",
            "status",
            "--short",
            "--untracked-files=all",
        ],
    );
    let mut notice = None;
    let status_text = match status {
        Ok(text) => text,
        Err(error) => {
            notice = Some(format!("Could not read git status: {error}"));
            String::new()
        }
    };
    let has_head = git_output(project_root, &["rev-parse", "--verify", "HEAD"])
        .map(|output| output.status.success())
        .unwrap_or(false);
    let mut diff = if has_head {
        match git_text(
            project_root,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--unified=3",
                "HEAD",
                "--",
            ],
        ) {
            Ok(text) => text,
            Err(error) => {
                notice = Some(format!("Could not read git diff: {error}"));
                String::new()
            }
        }
    } else {
        let mut combined = String::new();
        match git_text(
            project_root,
            &[
                "diff",
                "--cached",
                "--no-color",
                "--no-ext-diff",
                "--unified=3",
                "--",
            ],
        ) {
            Ok(text) => combined.push_str(&text),
            Err(error) => notice = Some(format!("Could not read staged diff: {error}")),
        }
        match git_text(
            project_root,
            &["diff", "--no-color", "--no-ext-diff", "--unified=3", "--"],
        ) {
            Ok(text) => combined.push_str(&text),
            Err(error) => notice = Some(format!("Could not read unstaged diff: {error}")),
        }
        combined
    };
    diff = clip_chars(&diff, MAX_DIFF_CHARS);

    let summary = if status_text.trim().is_empty() {
        "Working tree clean.".to_string()
    } else {
        format!(
            "Changed files (read-only preview; staged and unstaged):\n{}",
            clip_chars(status_text.trim_end(), MAX_SUMMARY_CHARS)
        )
    };
    if has_untracked(&status_text) {
        let note =
            "Untracked files appear in the file list but are not included in the unified diff.";
        notice = Some(match notice {
            Some(existing) => format!("{existing} {note}"),
            None => note.to_string(),
        });
    }

    ChangeSet {
        summary,
        diff,
        notice,
        in_repository: true,
    }
}

fn has_untracked(status: &str) -> bool {
    status
        .lines()
        .any(|line| line.starts_with("?? ") || line.starts_with("??"))
}

fn git_output(project_root: &Path, args: &[&str]) -> std::io::Result<Output> {
    let mut command = Command::new("git");
    command
        .arg("--no-pager")
        .arg("-C")
        .arg(project_root)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.output()
}

fn git_text(project_root: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_output(project_root, args).map_err(|error| error.to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("git exited with {}", output.status)
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    let note = format!("\n...[truncated: showing part of {total} chars]...\n");
    if max_chars <= note.chars().count() + 2 {
        return text.chars().take(max_chars).collect();
    }
    let available = max_chars - note.chars().count();
    let head_count = available / 2;
    let tail_count = available - head_count;
    let head: String = text.chars().take(head_count).collect();
    let mut tail: Vec<char> = text.chars().rev().take(tail_count).collect();
    tail.reverse();
    let tail: String = tail.into_iter().collect();
    format!("{head}{note}{tail}")
}

pub fn parse_unified_diff(text: &str) -> Vec<DiffLine> {
    let mut lines = Vec::new();
    let mut old_line: Option<u32> = None;
    let mut new_line: Option<u32> = None;
    let mut in_hunk = false;

    for raw in text.lines() {
        if raw.starts_with("diff --git ")
            || raw.starts_with("diff --cc ")
            || raw.starts_with("diff --combined ")
        {
            in_hunk = false;
            old_line = None;
            new_line = None;
            lines.push(diff_line(DiffLineKind::File, raw, None, None));
            continue;
        }
        if raw.starts_with("@@") {
            if let Some((old_start, new_start)) = parse_hunk_header(raw) {
                old_line = Some(old_start);
                new_line = Some(new_start);
                in_hunk = true;
                lines.push(diff_line(DiffLineKind::Hunk, raw, None, None));
            } else {
                in_hunk = false;
                lines.push(diff_line(DiffLineKind::Meta, raw, None, None));
            }
            continue;
        }
        if in_hunk {
            let first = raw.chars().next();
            match first {
                Some('+') => {
                    let line = new_line;
                    lines.push(diff_line(DiffLineKind::Added, raw, None, line));
                    new_line = new_line.and_then(|value| value.checked_add(1));
                    continue;
                }
                Some('-') => {
                    let line = old_line;
                    lines.push(diff_line(DiffLineKind::Removed, raw, line, None));
                    old_line = old_line.and_then(|value| value.checked_add(1));
                    continue;
                }
                Some(' ') | None => {
                    lines.push(diff_line(DiffLineKind::Context, raw, old_line, new_line));
                    old_line = old_line.and_then(|value| value.checked_add(1));
                    new_line = new_line.and_then(|value| value.checked_add(1));
                    continue;
                }
                Some('\\') => {
                    lines.push(diff_line(DiffLineKind::Meta, raw, None, None));
                    continue;
                }
                Some(_) => {
                    in_hunk = false;
                }
            }
        }
        if raw.starts_with("--- ") || raw.starts_with("+++ ") {
            lines.push(diff_line(DiffLineKind::File, raw, None, None));
        } else {
            lines.push(diff_line(DiffLineKind::Meta, raw, None, None));
        }
    }
    lines
}

fn diff_line(
    kind: DiffLineKind,
    text: &str,
    old_line: Option<u32>,
    new_line: Option<u32>,
) -> DiffLine {
    DiffLine {
        kind,
        text: text.to_string(),
        old_line,
        new_line,
    }
}

fn parse_hunk_header(line: &str) -> Option<(u32, u32)> {
    let mut old_start = None;
    let mut new_start = None;
    for token in line.split_whitespace() {
        if let Some(rest) = token.strip_prefix('-') {
            old_start = Some(parse_range_start(rest)?);
        } else if let Some(rest) = token.strip_prefix('+') {
            new_start = Some(parse_range_start(rest)?);
        }
        if old_start.is_some() && new_start.is_some() {
            return Some((old_start?, new_start?));
        }
    }
    None
}

fn parse_range_start(value: &str) -> Option<u32> {
    value.split(',').next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_project(label: &str) -> std::path::PathBuf {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "harness-changes-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn parses_unified_diff_lines_and_line_numbers() {
        let diff = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -10,4 +10,5 @@ fn main() {
 context one
-removed line
+added line
+added line two
 context two
";
        let lines = parse_unified_diff(diff);
        assert_eq!(lines[0].kind, DiffLineKind::File);
        let hunk = lines
            .iter()
            .find(|line| line.kind == DiffLineKind::Hunk)
            .unwrap();
        assert!(hunk.text.contains("-10,4 +10,5"));
        let removed = lines
            .iter()
            .find(|line| line.kind == DiffLineKind::Removed)
            .unwrap();
        assert_eq!(removed.old_line, Some(11));
        assert_eq!(removed.new_line, None);
        let added: Vec<&DiffLine> = lines
            .iter()
            .filter(|line| line.kind == DiffLineKind::Added)
            .collect();
        assert_eq!(added[0].new_line, Some(11));
        assert_eq!(added[1].new_line, Some(12));
        let last_context = lines
            .iter()
            .rev()
            .find(|line| line.kind == DiffLineKind::Context)
            .unwrap();
        assert_eq!(last_context.old_line, Some(12));
        assert_eq!(last_context.new_line, Some(13));
    }

    #[test]
    fn non_repository_is_reported_without_panicking() {
        let project = temp_project("non-repo");
        let changes = collect(&project);
        assert!(!changes.in_repository);
        assert!(changes.notice.is_some());
        assert!(changes.diff.is_empty());
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn clips_large_diff_material() {
        let text = "x".repeat(200);
        let clipped = clip_chars(&text, 80);
        assert!(clipped.chars().count() <= 80);
        assert!(clipped.contains("truncated"));
        let tiny = clip_chars(&text, 10);
        assert!(tiny.chars().count() <= 10);
    }

    #[test]
    fn edit_snapshot_reports_only_changes_made_after_capture() {
        let project = temp_project("snapshot");
        let init = Command::new("git")
            .arg("-C")
            .arg(&project)
            .arg("init")
            .arg("-q")
            .status();
        if !init.map(|status| status.success()).unwrap_or(false) {
            let _ = fs::remove_dir_all(&project);
            return;
        }
        fs::write(project.join("existing.txt"), "before\n").unwrap();
        fs::write(project.join("untouched.txt"), "same\n").unwrap();

        let snapshot = EditSnapshot::capture(&project);
        assert!(snapshot.ready);
        fs::write(project.join("existing.txt"), "after\n").unwrap();
        fs::write(project.join("created.txt"), "new file\n").unwrap();

        let diff = snapshot.diff().expect("expected an edit diff");
        assert!(diff.contains("-before"), "{diff}");
        assert!(diff.contains("+after"), "{diff}");
        assert!(diff.contains("created.txt"), "{diff}");
        assert!(diff.contains("+new file"), "{diff}");
        assert!(!diff.contains("untouched.txt"), "{diff}");
        drop(snapshot);
        let _ = fs::remove_dir_all(&project);
    }
}
