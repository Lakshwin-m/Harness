use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use crate::provider::ToolDefinition;
use crate::tools::{Tool, ToolContext, ToolFuture, format_arguments};

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MIN_TIMEOUT_MS: u64 = 100;
const MAX_TIMEOUT_MS: u64 = 120_000;
const MAX_COMMAND_CHARS: usize = 4_000;
const MAX_OUTPUT_BYTES: usize = 32 * 1024;

pub struct ShellTool;

impl Tool for ShellTool {
    fn name(&self) -> &str {
        "shell"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            self.name(),
            "Run a bash command inside a bubblewrap sandbox. The sandbox has no network, hides host home and drive data, clears the host environment, allows writes only to the project and an isolated /tmp, and hides the project's .harness directory. Every call requires user approval. Returns the exit code plus stdout/stderr.",
            json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "Bash command to run in the project root."
                    },
                    "timeout_ms": {
                        "type": "integer",
                        "minimum": MIN_TIMEOUT_MS,
                        "maximum": MAX_TIMEOUT_MS,
                        "description": "Optional timeout in milliseconds (default 30000, max 120000)."
                    }
                },
                "required": ["command"],
                "additionalProperties": false
            }),
        )
    }

    fn requires_approval(&self, _args: &Value) -> bool {
        true
    }

    fn approval_preview(&self, args: &Value) -> String {
        let command = args
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default();
        format!(
            "shell (sandboxed: no network, writes limited to project and /tmp)\n$ {command}\n{}",
            format_arguments(args)
        )
    }

    fn approval_reason(&self, args: &Value) -> String {
        let command = args
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        let program = command.split_whitespace().next().unwrap_or("this command");
        format!("Do you want to allow `{program}` to run inside the project sandbox?")
    }

    fn execute<'a>(&'a self, args: &'a Value, ctx: &'a ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let command = parse_command(args)?;
            let timeout_ms = parse_timeout(args)?;
            run_sandboxed(&command, timeout_ms, ctx.project_root()).await
        })
    }
}

fn parse_command(args: &Value) -> Result<String> {
    let command = args
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing required string argument 'command'"))?
        .trim();
    ensure!(!command.is_empty(), "command cannot be empty");
    ensure!(!command.contains('\0'), "command contains a NUL byte");
    ensure!(
        command.chars().count() <= MAX_COMMAND_CHARS,
        "command is too long (limit {MAX_COMMAND_CHARS} characters)"
    );
    Ok(command.to_string())
}

fn parse_timeout(args: &Value) -> Result<u64> {
    match args.get("timeout_ms") {
        None | Some(Value::Null) => Ok(DEFAULT_TIMEOUT_MS),
        Some(value) => {
            let Some(timeout) = value.as_u64() else {
                bail!("'timeout_ms' must be an integer");
            };
            ensure!(
                (MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&timeout),
                "'timeout_ms' must be between {MIN_TIMEOUT_MS} and {MAX_TIMEOUT_MS}"
            );
            Ok(timeout)
        }
    }
}

async fn run_sandboxed(command: &str, timeout_ms: u64, project_root: &Path) -> Result<String> {
    let mut process = Command::new("bwrap");
    process
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    process.args(sandbox_args(command, project_root));

    let mut child = process.spawn().with_context(
        || "failed to start bubblewrap (bwrap); install bubblewrap to use the sandboxed shell",
    )?;
    let stdout = child
        .stdout
        .take()
        .context("failed to capture sandbox stdout")?;
    let stderr = child
        .stderr
        .take()
        .context("failed to capture sandbox stderr")?;
    let stdout_task = tokio::spawn(read_capped(stdout, MAX_OUTPUT_BYTES));
    let stderr_task = tokio::spawn(read_capped(stderr, MAX_OUTPUT_BYTES));

    let deadline = tokio::time::sleep(Duration::from_millis(timeout_ms));
    tokio::pin!(deadline);
    let status = tokio::select! {
        result = child.wait() => result.context("failed to wait for sandboxed shell")?,
        _ = &mut deadline => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            stdout_task.abort();
            stderr_task.abort();
            bail!("command timed out after {timeout_ms} ms");
        }
    };

    let (stdout, stdout_truncated) = stdout_task
        .await
        .context("shell stdout reader task failed")??;
    let (stderr, stderr_truncated) = stderr_task
        .await
        .context("shell stderr reader task failed")??;

    Ok(format_output(
        &status,
        &stdout,
        &stderr,
        stdout_truncated,
        stderr_truncated,
    ))
}

fn sandbox_args(command: &str, project_root: &Path) -> Vec<OsString> {
    let mut args = Vec::new();
    push_bind(&mut args, "--ro-bind", "/", "/");
    for path in ["/home", "/root", "/mnt", "/media"] {
        push_one(&mut args, "--tmpfs", path);
    }
    push_one(&mut args, "--dev", "/dev");
    push_one(&mut args, "--proc", "/proc");
    push_one(&mut args, "--tmpfs", "/tmp");
    push_one(&mut args, "--dir", "/tmp/home");

    let toolchain = Toolchain::detect();
    if !toolchain.mounts.is_empty() {
        for parent in toolchain.parent_dirs() {
            push_one(&mut args, "--dir", &parent);
        }
        for (source, destination) in &toolchain.mounts {
            push_bind(&mut args, "--ro-bind", source, destination);
        }
    }

    push_bind(&mut args, "--bind", project_root, project_root);

    // Keep repository control files immutable even though the project itself is
    // writable. Hide common dotenv files so shell commands cannot exfiltrate keys.
    for relative in [
        ".git/config",
        ".git/hooks",
        ".env",
        ".env.local",
        ".env.production",
        ".env.development",
    ] {
        let path = project_root.join(relative);
        if let Ok(metadata) = fs::symlink_metadata(&path)
            && !metadata.file_type().is_symlink()
            && (relative.starts_with(".git/") || metadata.is_file())
        {
            if relative.starts_with(".git/") {
                push_bind(&mut args, "--ro-bind", &path, &path);
            } else {
                push_bind(&mut args, "--ro-bind", "/dev/null", &path);
            }
        }
    }

    let harness_dir = project_root.join(".harness");
    if let Ok(metadata) = fs::symlink_metadata(&harness_dir)
        && metadata.is_dir()
        && !metadata.file_type().is_symlink()
    {
        push_one(&mut args, "--tmpfs", &harness_dir);
    }

    for option in [
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--clearenv",
    ] {
        args.push(OsString::from(option));
    }
    for value in ["--cap-drop", "ALL"] {
        args.push(OsString::from(value));
    }

    let mut env = vec![
        ("HOME", "/tmp/home".to_string()),
        ("LANG", "C.UTF-8".to_string()),
        ("LC_ALL", "C.UTF-8".to_string()),
        ("TERM", "dumb".to_string()),
        ("NO_COLOR", "1".to_string()),
        ("PAGER", "cat".to_string()),
        ("GIT_PAGER", "cat".to_string()),
        ("GIT_TERMINAL_PROMPT", "0".to_string()),
        ("TMPDIR", "/tmp".to_string()),
        ("PATH", toolchain.path()),
    ];
    env.extend(toolchain.env(project_root));
    for (key, value) in env {
        args.push(OsString::from("--setenv"));
        args.push(OsString::from(key));
        args.push(OsString::from(value));
    }

    push_one(&mut args, "--chdir", project_root);
    args.push(OsString::from("/bin/bash"));
    args.push(OsString::from("--noprofile"));
    args.push(OsString::from("--norc"));
    args.push(OsString::from("-c"));
    args.push(OsString::from(command));
    args
}

fn push_one(args: &mut Vec<OsString>, option: &str, path: impl AsRef<Path>) {
    args.push(OsString::from(option));
    args.push(path.as_ref().as_os_str().to_os_string());
}

fn push_bind(
    args: &mut Vec<OsString>,
    option: &str,
    source: impl AsRef<Path>,
    destination: impl AsRef<Path>,
) {
    args.push(OsString::from(option));
    args.push(source.as_ref().as_os_str().to_os_string());
    args.push(destination.as_ref().as_os_str().to_os_string());
}

struct Toolchain {
    home: Option<PathBuf>,
    cargo: Option<PathBuf>,
    rustup: Option<PathBuf>,
    local_bin: Option<PathBuf>,
    local_opt: Option<PathBuf>,
    mounts: Vec<(PathBuf, PathBuf)>,
}

impl Toolchain {
    fn detect() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute());
        let mut toolchain = Self {
            home: home.clone(),
            cargo: None,
            rustup: None,
            local_bin: None,
            local_opt: None,
            mounts: Vec::new(),
        };
        let Some(home) = home else {
            return toolchain;
        };
        for (name, slot) in [
            (".cargo", 0),
            (".rustup", 1),
            (".local/bin", 2),
            (".local/opt", 3),
        ] {
            let candidate = home.join(name);
            let Some(canonical) = canonical_inside(&home, &candidate) else {
                continue;
            };
            toolchain.mounts.push((canonical, candidate.clone()));
            match slot {
                0 => toolchain.cargo = Some(candidate),
                1 => toolchain.rustup = Some(candidate),
                2 => toolchain.local_bin = Some(candidate),
                _ => toolchain.local_opt = Some(candidate),
            }
        }
        toolchain
    }

    fn parent_dirs(&self) -> Vec<PathBuf> {
        let Some(home) = &self.home else {
            return Vec::new();
        };
        let mut dirs = vec![home.clone()];
        if self.local_bin.is_some() || self.local_opt.is_some() {
            dirs.push(home.join(".local"));
        }
        dirs
    }

    fn path(&self) -> String {
        let mut parts = Vec::new();
        if let Some(cargo) = &self.cargo {
            parts.push(cargo.join("bin").to_string_lossy().into_owned());
        }
        if let Some(local_bin) = &self.local_bin {
            parts.push(local_bin.to_string_lossy().into_owned());
        }
        parts.extend([
            "/usr/local/sbin".to_string(),
            "/usr/local/bin".to_string(),
            "/usr/sbin".to_string(),
            "/usr/bin".to_string(),
            "/sbin".to_string(),
            "/bin".to_string(),
        ]);
        parts.join(":")
    }

    fn env(&self, project_root: &Path) -> Vec<(&'static str, String)> {
        let mut env = Vec::new();
        if let Some(cargo) = &self.cargo {
            env.push(("CARGO_HOME", cargo.to_string_lossy().into_owned()));
            env.push((
                "CARGO_TARGET_DIR",
                project_root.join("target").to_string_lossy().into_owned(),
            ));
            env.push(("CARGO_TERM_COLOR", "never".to_string()));
        }
        if let Some(rustup) = &self.rustup {
            env.push(("RUSTUP_HOME", rustup.to_string_lossy().into_owned()));
        }
        env
    }
}

fn canonical_inside(home: &Path, candidate: &Path) -> Option<PathBuf> {
    let canonical = candidate.canonicalize().ok()?;
    (canonical.is_dir() && canonical.starts_with(home)).then_some(canonical)
}

async fn read_capped<R>(mut reader: R, limit: usize) -> std::io::Result<(Vec<u8>, bool)>
where
    R: AsyncRead + Unpin,
{
    let mut output = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut truncated = false;
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        let remaining = limit.saturating_sub(output.len());
        let keep = read.min(remaining);
        output.extend_from_slice(&buffer[..keep]);
        if keep < read {
            truncated = true;
        }
    }
    Ok((output, truncated))
}

fn format_output(
    status: &std::process::ExitStatus,
    stdout: &[u8],
    stderr: &[u8],
    stdout_truncated: bool,
    stderr_truncated: bool,
) -> String {
    let mut output = format!("exit code: {}\n", status.code().unwrap_or(-1));
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    if !stdout.is_empty() {
        output.push_str(&stdout);
        if !stdout.ends_with('\n') {
            output.push('\n');
        }
    }
    if !stderr.is_empty() {
        output.push_str("[stderr]\n");
        output.push_str(&stderr);
        if !stderr.ends_with('\n') {
            output.push('\n');
        }
    }
    if stdout.is_empty() && stderr.is_empty() {
        output.push_str("(no output)\n");
    }
    if stdout_truncated || stderr_truncated {
        output.push_str(&format!(
            "[output truncated at {MAX_OUTPUT_BYTES} bytes per stream]\n"
        ));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_project(label: &str) -> (PathBuf, PathBuf) {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let base =
            std::env::temp_dir().join(format!("harness-shell-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let project = base.join("project");
        fs::create_dir_all(&project).unwrap();
        (base, project)
    }

    fn bwrap_available() -> bool {
        std::process::Command::new("bwrap")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
    }

    async fn run(project: &Path, args: Value) -> Result<String> {
        let ctx = ToolContext::new(project).unwrap();
        ShellTool.execute(&args, &ctx).await
    }

    #[test]
    fn shell_requires_approval() {
        assert!(ShellTool.requires_approval(&json!({"command": "ls"})));
        assert_eq!(ShellTool.definition().function.name, "shell");
    }

    #[tokio::test]
    async fn runs_command_in_project_and_captures_streams() {
        if !bwrap_available() {
            return;
        }
        let (base, project) = temp_project("run");
        let output = run(
            &project,
            json!({"command": "printf 'hello\\n'; printf 'oops\\n' >&2; printf '%s' \"$PWD\"; echo made > made.txt"}),
        )
        .await
        .unwrap();
        assert!(output.contains("exit code: 0"), "{output}");
        assert!(output.contains("hello"), "{output}");
        assert!(output.contains("[stderr]\noops"), "{output}");
        assert!(
            output.contains(&project.to_string_lossy().to_string()),
            "{output}"
        );
        assert_eq!(
            fs::read_to_string(project.join("made.txt")).unwrap().trim(),
            "made"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn hides_harness_directory_and_host_home() {
        if !bwrap_available() {
            return;
        }
        let (base, project) = temp_project("hidden");
        fs::create_dir_all(project.join(".harness")).unwrap();
        fs::write(project.join(".harness/memory.md"), "private memory").unwrap();
        let output = run(
            &project,
            json!({"command": "cat .harness/memory.md; echo 'new' > .harness/new.txt; test ! -e \"$HOME/../.config\" && echo home-clean; printf '%s' \"$HOME\""}),
        )
        .await
        .unwrap();
        assert!(!output.contains("private memory"), "{output}");
        assert!(output.contains("home-clean"), "{output}");
        assert!(
            output.contains("exit code: 0") || output.contains("exit code: 1"),
            "{output}"
        );
        assert!(!project.join(".harness/new.txt").exists());
        assert_eq!(
            fs::read_to_string(project.join(".harness/memory.md")).unwrap(),
            "private memory"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn blocks_network_and_clears_environment() {
        if !bwrap_available() {
            return;
        }
        let (base, project) = temp_project("net");
        let output = run(
            &project,
            json!({"command": "cat /proc/net/dev; env | grep -E '^(OPENROUTER_API_KEY|GEMINI_API_KEY)=' && echo leaked || echo env-clean"}),
        )
        .await
        .unwrap();
        assert!(!output.contains("eth0"), "{output}");
        assert!(!output.contains("wlan"), "{output}");
        assert!(output.contains("env-clean"), "{output}");
        assert!(output.contains("lo:"), "{output}");
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn reports_nonzero_exit_code() {
        if !bwrap_available() {
            return;
        }
        let (base, project) = temp_project("exit");
        let output = run(&project, json!({"command": "echo hi; exit 7"}))
            .await
            .unwrap();
        assert!(output.contains("exit code: 7"), "{output}");
        assert!(output.contains("hi"), "{output}");
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn enforces_timeout_and_output_cap() {
        if !bwrap_available() {
            return;
        }
        let (base, project) = temp_project("limits");
        let started = Instant::now();
        let error = run(&project, json!({"command": "sleep 5", "timeout_ms": 200}))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("timed out"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(3));

        let output = run(
            &project,
            json!({"command": "yes x | head -n 50000", "timeout_ms": 5000}),
        )
        .await
        .unwrap();
        assert!(output.contains("output truncated"), "{}", output.len());
        assert!(output.len() < MAX_OUTPUT_BYTES + 500, "{}", output.len());
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn rejects_invalid_arguments() {
        let (base, project) = temp_project("args");
        for args in [
            json!({}),
            json!({"command": "   "}),
            json!({"command": "echo hi", "timeout_ms": 50}),
            json!({"command": "echo hi", "timeout_ms": "fast"}),
        ] {
            assert!(run(&project, args).await.is_err());
        }
        let error = parse_command(&json!({"command": "a\0b"})).unwrap_err();
        assert!(error.to_string().contains("NUL"), "{error}");
        let _ = fs::remove_dir_all(&base);
    }
}
