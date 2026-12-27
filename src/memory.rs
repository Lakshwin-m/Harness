use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, ensure};

use crate::redact::Redactor;

pub const MEMORY_DIR: &str = ".harness";
pub const MEMORY_FILE: &str = "memory.md";
pub const MAX_MEMORY_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMemory {
    path: PathBuf,
    content: Option<String>,
    truncated: bool,
}

impl ProjectMemory {
    pub fn load(project_root: &Path) -> Result<Self> {
        let project_root = project_root.canonicalize().with_context(|| {
            format!("failed to resolve project root {}", project_root.display())
        })?;
        let dir = project_root.join(MEMORY_DIR);
        let path = dir.join(MEMORY_FILE);

        match fs::symlink_metadata(&dir) {
            Ok(metadata) => {
                ensure!(
                    !metadata.file_type().is_symlink(),
                    "project memory directory {} must not be a symlink",
                    dir.display()
                );
                ensure!(
                    metadata.is_dir(),
                    "project memory path {} is not a directory",
                    dir.display()
                );
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    path,
                    content: None,
                    truncated: false,
                });
            }
            Err(error) => {
                return Err(error).with_context(|| format!("failed to inspect {}", dir.display()));
            }
        }

        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    path,
                    content: None,
                    truncated: false,
                });
            }
            Err(error) => {
                return Err(error).with_context(|| format!("failed to inspect {}", path.display()));
            }
        };
        ensure!(
            !metadata.file_type().is_symlink(),
            "project memory {} must not be a symlink",
            path.display()
        );
        ensure!(
            metadata.is_file(),
            "project memory {} is not a regular file",
            path.display()
        );
        let canonical = path
            .canonicalize()
            .with_context(|| format!("failed to resolve {}", path.display()))?;
        ensure!(
            canonical.starts_with(&project_root),
            "project memory {} resolves outside the project",
            path.display()
        );

        let mut file = File::open(&canonical)
            .with_context(|| format!("failed to open project memory {}", path.display()))?;
        let mut bytes = Vec::new();
        Read::by_ref(&mut file)
            .take((MAX_MEMORY_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .with_context(|| format!("failed to read project memory {}", path.display()))?;
        let truncated = bytes.len() > MAX_MEMORY_BYTES;
        if truncated {
            bytes.truncate(MAX_MEMORY_BYTES);
            while !bytes.is_empty() && std::str::from_utf8(&bytes).is_err() {
                bytes.pop();
            }
        }
        let content = String::from_utf8(bytes)
            .map_err(|_| anyhow!("project memory {} is not valid UTF-8", path.display()))?;
        ensure!(
            !content.contains('\0'),
            "project memory {} contains NUL bytes",
            path.display()
        );
        Ok(Self {
            path,
            content: Some(content),
            truncated,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn content(&self) -> Option<&str> {
        self.content.as_deref()
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn prompt_text(&self, redactor: &Redactor) -> Option<String> {
        let content = self.content.as_deref()?.trim();
        if content.is_empty() {
            return None;
        }
        let mut text = redactor.redact(content);
        if self.truncated {
            text.push_str(&format!(
                "\n\n[project memory truncated to {MAX_MEMORY_BYTES} bytes]"
            ));
        }
        Some(text)
    }

    pub fn display(&self, redactor: &Redactor) -> String {
        match self.content.as_deref() {
            Some(content) if !content.trim().is_empty() => {
                let mut text = format!(
                    "Project memory: {}\n\n{}",
                    self.path.display(),
                    redactor.redact(content.trim_end())
                );
                if self.truncated {
                    text.push_str(&format!(
                        "\n\n[project memory truncated to {MAX_MEMORY_BYTES} bytes]"
                    ));
                }
                text
            }
            Some(_) => format!("Project memory file is empty: {}", self.path.display()),
            None => format!(
                "No project memory loaded. Create {} to add persistent project context.",
                self.path.display()
            ),
        }
    }

    pub fn append(project_root: &Path, entry: &str) -> Result<Self> {
        let project_root = project_root.canonicalize().with_context(|| {
            format!("failed to resolve project root {}", project_root.display())
        })?;
        let entry = entry.trim();
        ensure!(!entry.is_empty(), "memory entry cannot be empty");
        ensure!(!entry.contains('\0'), "memory entry contains NUL bytes");
        ensure!(
            entry.len() <= MAX_MEMORY_BYTES,
            "memory entry is too large (limit {MAX_MEMORY_BYTES} bytes)"
        );

        let dir = project_root.join(MEMORY_DIR);
        ensure_memory_dir(&project_root, &dir)?;
        let path = dir.join(MEMORY_FILE);
        if let Ok(metadata) = fs::symlink_metadata(&path) {
            ensure!(
                !metadata.file_type().is_symlink(),
                "project memory {} must not be a symlink",
                path.display()
            );
            ensure!(
                metadata.is_file(),
                "project memory {} is not a regular file",
                path.display()
            );
        }

        let existing = Self::load(&project_root)?;
        ensure!(
            !existing.truncated,
            "project memory already exceeds the {MAX_MEMORY_BYTES} byte limit; edit {} manually",
            path.display()
        );
        let existing_text = existing.content.unwrap_or_default();
        let existing_text = existing_text.trim_end();
        let content = if existing_text.is_empty() {
            entry.to_string()
        } else {
            format!("{existing_text}\n\n{entry}")
        };
        ensure!(
            content.len() <= MAX_MEMORY_BYTES,
            "project memory would exceed the {MAX_MEMORY_BYTES} byte limit; shorten the entry or edit {}",
            path.display()
        );

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temp_path = dir.join(format!(".memory.md.tmp-{}-{nonce}", std::process::id()));
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp_path)
            .with_context(|| format!("failed to create {}", temp_path.display()))?;
        if let Err(error) = file
            .write_all(content.as_bytes())
            .with_context(|| format!("failed to write {}", temp_path.display()))
            .and_then(|()| {
                file.sync_all()
                    .with_context(|| format!("failed to sync {}", temp_path.display()))
            })
        {
            drop(file);
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
        drop(file);
        if let Err(error) = fs::rename(&temp_path, &path)
            .with_context(|| format!("failed to replace {}", path.display()))
        {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }

        Ok(Self {
            path,
            content: Some(content),
            truncated: false,
        })
    }
}

fn ensure_memory_dir(project_root: &Path, dir: &Path) -> Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(metadata) => {
            ensure!(
                !metadata.file_type().is_symlink(),
                "project memory directory {} must not be a symlink",
                dir.display()
            );
            ensure!(
                metadata.is_dir(),
                "project memory path {} is not a directory",
                dir.display()
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(dir).with_context(|| format!("failed to create {}", dir.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
                    .with_context(|| format!("failed to secure {}", dir.display()))?;
            }
        }
        Err(error) => {
            return Err(error).with_context(|| format!("failed to inspect {}", dir.display()));
        }
    }
    let canonical = dir
        .canonicalize()
        .with_context(|| format!("failed to resolve {}", dir.display()))?;
    ensure!(
        canonical.starts_with(project_root),
        "project memory directory {} resolves outside the project",
        dir.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_project(label: &str) -> (PathBuf, PathBuf) {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "harness-memory-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let project = base.join("project");
        fs::create_dir_all(&project).unwrap();
        (base, project)
    }

    #[test]
    fn loads_missing_empty_and_present_memory() {
        let (base, project) = temp_project("load");
        let missing = ProjectMemory::load(&project).unwrap();
        assert!(missing.content().is_none());
        assert!(!missing.truncated());
        assert!(missing.path().ends_with(".harness/memory.md"));

        fs::create_dir_all(project.join(".harness")).unwrap();
        fs::write(project.join(".harness/memory.md"), "  \n").unwrap();
        let empty = ProjectMemory::load(&project).unwrap();
        assert_eq!(empty.content(), Some("  \n"));
        assert!(empty.prompt_text(&Redactor::default()).is_none());

        fs::write(project.join(".harness/memory.md"), "Use tabs for Rust.\n").unwrap();
        let memory = ProjectMemory::load(&project).unwrap();
        assert_eq!(memory.content(), Some("Use tabs for Rust.\n"));
        assert!(
            memory
                .display(&Redactor::default())
                .contains("Use tabs for Rust.")
        );
        assert_eq!(
            memory.prompt_text(&Redactor::default()).as_deref(),
            Some("Use tabs for Rust.")
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn truncates_large_memory_and_redacts_display() {
        let (base, project) = temp_project("truncate");
        fs::create_dir_all(project.join(".harness")).unwrap();
        let mut content = "é".repeat(MAX_MEMORY_BYTES);
        content.push_str("tail");
        fs::write(project.join(".harness/memory.md"), content).unwrap();
        let memory = ProjectMemory::load(&project).unwrap();
        assert!(memory.truncated());
        assert!(memory.content().unwrap().len() <= MAX_MEMORY_BYTES);
        assert!(std::str::from_utf8(memory.content().unwrap().as_bytes()).is_ok());

        let memory = ProjectMemory {
            path: memory.path,
            content: Some("token sk-secret-value".to_string()),
            truncated: false,
        };
        let redactor = Redactor::new(["sk-secret-value"]);
        assert!(!memory.display(&redactor).contains("sk-secret-value"));
        assert!(
            !memory
                .prompt_text(&redactor)
                .unwrap()
                .contains("sk-secret-value")
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn appends_entries_and_enforces_limits() {
        let (base, project) = temp_project("append");
        let memory = ProjectMemory::append(&project, "First fact").unwrap();
        assert_eq!(memory.content(), Some("First fact"));
        let memory = ProjectMemory::append(&project, "Second fact\n").unwrap();
        assert_eq!(memory.content(), Some("First fact\n\nSecond fact"));
        assert_eq!(
            fs::read_to_string(project.join(".harness/memory.md")).unwrap(),
            "First fact\n\nSecond fact"
        );

        let error = ProjectMemory::append(&project, " ")
            .unwrap_err()
            .to_string();
        assert!(error.contains("empty"), "{error}");
        let huge = "x".repeat(MAX_MEMORY_BYTES);
        let error = ProjectMemory::append(&project, &huge)
            .unwrap_err()
            .to_string();
        assert!(error.contains("exceed"), "{error}");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rejects_symlink_escapes_and_directories() {
        use std::os::unix::fs::symlink;

        let (base, project) = temp_project("symlink");
        fs::write(base.join("outside.txt"), "outside memory").unwrap();
        fs::create_dir_all(project.join(".harness")).unwrap();
        symlink(base.join("outside.txt"), project.join(".harness/memory.md")).unwrap();
        let error = ProjectMemory::load(&project).unwrap_err().to_string();
        assert!(error.contains("symlink"), "{error}");
        let error = ProjectMemory::append(&project, "nope")
            .unwrap_err()
            .to_string();
        assert!(error.contains("symlink"), "{error}");

        let (base2, project2) = temp_project("dir");
        fs::create_dir_all(project2.join(".harness/memory.md")).unwrap();
        let error = ProjectMemory::load(&project2).unwrap_err().to_string();
        assert!(error.contains("regular file"), "{error}");
        let error = ProjectMemory::append(&project2, "x")
            .unwrap_err()
            .to_string();
        assert!(error.contains("regular file"), "{error}");

        let (base3, project3) = temp_project("symlink-dir");
        fs::create_dir_all(base3.join("outside-dir")).unwrap();
        symlink(base3.join("outside-dir"), project3.join(".harness")).unwrap();
        let error = ProjectMemory::load(&project3).unwrap_err().to_string();
        assert!(error.contains("symlink"), "{error}");
        let error = ProjectMemory::append(&project3, "x")
            .unwrap_err()
            .to_string();
        assert!(error.contains("symlink"), "{error}");

        let _ = fs::remove_dir_all(&base);
        let _ = fs::remove_dir_all(&base2);
        let _ = fs::remove_dir_all(&base3);
    }
}
