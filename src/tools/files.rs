use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};

use crate::provider::ToolDefinition;
use crate::tools::{Tool, ToolContext, ToolFuture, format_arguments};

const MAX_READ_BYTES: u64 = 512 * 1024;

pub struct ReadFileTool;

impl Tool for ReadFileTool {
    fn name(&self) -> &str {
        "read_file"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            self.name(),
            "Read a UTF-8 text file inside the project. Returns line-numbered content. Paths outside the project, symlink escapes, .git, .harness, and secret files such as .env are refused.",
            json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Project-relative path to the file to read."
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        )
    }

    fn requires_approval(&self, _args: &Value) -> bool {
        false
    }

    fn modifies_working_tree(&self) -> bool {
        false
    }

    fn approval_preview(&self, args: &Value) -> String {
        format!("read_file {}", format_arguments(args))
    }

    fn execute<'a>(&'a self, args: &'a Value, ctx: &'a ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let requested = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("missing required string argument 'path'"))?;
            let root = ctx.project_root();
            let canonical = resolve_existing_project_file(root, requested)?;

            let metadata = fs::metadata(&canonical)
                .with_context(|| format!("failed to inspect {}", requested))?;
            ensure!(metadata.is_file(), "{} is not a regular file", requested);
            ensure!(
                metadata.len() <= MAX_READ_BYTES,
                "{} is too large to read ({} bytes; limit {} bytes)",
                requested,
                metadata.len(),
                MAX_READ_BYTES
            );

            let content = fs::read_to_string(&canonical)
                .with_context(|| format!("failed to read {} as UTF-8 text", requested))?;
            ensure!(
                !content.contains('\0'),
                "{} looks like a binary file",
                requested
            );

            if content.is_empty() {
                return Ok(format!("{requested}: empty file"));
            }

            let mut output = String::new();
            let line_count = content.lines().count();
            for (index, line) in content.lines().enumerate() {
                output.push_str(&format!("{:>5}\t{}\n", index + 1, line));
            }
            if !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(&format!("({line_count} lines)"));
            Ok(output)
        })
    }
}

fn resolve_existing_project_file(root: &Path, requested: &str) -> Result<PathBuf> {
    let relative = validate_relative_path(requested)?;
    if is_protected_path(&relative) {
        bail!("access to protected or secret path '{requested}' is denied");
    }

    let candidate = root.join(&relative);
    let canonical = candidate
        .canonicalize()
        .with_context(|| format!("file not found or inaccessible: {requested}"))?;
    ensure!(
        canonical.starts_with(root),
        "path '{requested}' resolves outside the project"
    );
    let canonical_relative = canonical
        .strip_prefix(root)
        .context("failed to compute project-relative path")?;
    ensure!(
        !is_protected_path(canonical_relative),
        "path '{requested}' resolves to a protected or secret file"
    );
    Ok(canonical)
}

fn validate_relative_path(requested: &str) -> Result<PathBuf> {
    ensure!(!requested.trim().is_empty(), "path cannot be empty");
    ensure!(!requested.contains('\0'), "path contains a NUL byte");
    let path = Path::new(requested);
    ensure!(
        !path.is_absolute(),
        "absolute paths are not allowed; use a project-relative path"
    );

    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir => bail!("path must not contain '..'"),
            Component::RootDir | Component::Prefix(_) => {
                bail!("absolute paths are not allowed; use a project-relative path")
            }
        }
    }
    ensure!(!clean.as_os_str().is_empty(), "path cannot be empty");
    Ok(clean)
}

fn is_protected_path(path: &Path) -> bool {
    for component in path.components() {
        if let Component::Normal(part) = component {
            let part = part.to_string_lossy();
            if part == ".git" || part == ".harness" {
                return true;
            }
        }
    }
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    lower == ".env"
        || lower.starts_with(".env.")
        || lower == "keys.env"
        || lower == "id_rsa"
        || lower == "id_ed25519"
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_project(label: &str) -> (PathBuf, PathBuf) {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let base =
            std::env::temp_dir().join(format!("harness-files-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let project = base.join("project");
        fs::create_dir_all(project.join(".git")).unwrap();
        fs::create_dir_all(project.join(".harness")).unwrap();
        fs::create_dir_all(project.join("src")).unwrap();
        (base, project)
    }

    async fn run(project: &Path, path: &str) -> Result<String> {
        let ctx = ToolContext::new(project).unwrap();
        ReadFileTool.execute(&json!({"path": path}), &ctx).await
    }

    #[tokio::test]
    async fn reads_project_file_with_line_numbers() {
        let (base, project) = temp_project("read");
        fs::write(
            project.join("src/main.rs"),
            "fn main() {\n    println!(\"hi\");\n}\n",
        )
        .unwrap();
        let output = run(&project, "src/main.rs").await.unwrap();
        assert!(output.contains("    1\tfn main() {"), "{output}");
        assert!(output.contains("    2\t    println!(\"hi\");"), "{output}");
        assert!(output.contains("(3 lines)"), "{output}");
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn rejects_traversal_absolute_and_outside_paths() {
        let (base, project) = temp_project("traversal");
        fs::write(base.join("outside.txt"), "outside secret").unwrap();
        fs::write(project.join("inside.txt"), "inside").unwrap();

        for path in [
            "../outside.txt",
            "src/../../outside.txt",
            base.join("outside.txt").to_str().unwrap(),
            "/etc/hostname",
        ] {
            let error = run(&project, path).await.unwrap_err().to_string();
            assert!(
                error.contains("..") || error.contains("absolute") || error.contains("outside"),
                "{path}: {error}"
            );
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn rejects_symlink_escape_and_symlink_to_secret() {
        use std::os::unix::fs::symlink;

        let (base, project) = temp_project("symlink");
        fs::write(base.join("outside.txt"), "outside secret").unwrap();
        symlink(base.join("outside.txt"), project.join("escape.txt")).unwrap();
        fs::write(project.join(".env"), "TOKEN=secret-value").unwrap();
        symlink(project.join(".env"), project.join("innocent.txt")).unwrap();

        let error = run(&project, "escape.txt").await.unwrap_err().to_string();
        assert!(error.contains("outside the project"), "{error}");

        let error = run(&project, "innocent.txt").await.unwrap_err().to_string();
        assert!(error.contains("protected or secret"), "{error}");

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn blocks_git_harness_and_secret_files() {
        let (base, project) = temp_project("protected");
        fs::write(project.join(".git/config"), "[core]\n").unwrap();
        fs::write(project.join(".harness/memory.md"), "memory").unwrap();
        fs::write(project.join(".env"), "TOKEN=secret-value").unwrap();
        fs::write(project.join(".env.local"), "TOKEN=secret-value").unwrap();
        fs::write(project.join("keys.env"), "TOKEN=secret-value").unwrap();
        fs::write(project.join("private.pem"), "key").unwrap();
        fs::write(project.join("id_rsa"), "key").unwrap();

        for path in [
            ".git/config",
            ".harness/memory.md",
            ".env",
            ".env.local",
            "keys.env",
            "private.pem",
            "id_rsa",
        ] {
            let error = run(&project, path).await.unwrap_err().to_string();
            assert!(error.contains("protected or secret"), "{path}: {error}");
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn rejects_missing_directories_and_binary() {
        let (base, project) = temp_project("other");
        fs::write(project.join("binary.bin"), [0u8, 1, 2, 3]).unwrap();

        let error = run(&project, "missing.txt").await.unwrap_err().to_string();
        assert!(error.contains("not found"), "{error}");

        let error = run(&project, "src").await.unwrap_err().to_string();
        assert!(error.contains("not a regular file"), "{error}");

        let error = run(&project, "binary.bin").await.unwrap_err().to_string();
        assert!(
            error.contains("UTF-8") || error.contains("binary"),
            "{error}"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn read_file_does_not_require_approval() {
        assert!(!ReadFileTool.requires_approval(&json!({"path": "a"})));
        assert_eq!(ReadFileTool.definition().function.name, "read_file");
    }
}
