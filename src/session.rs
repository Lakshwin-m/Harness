use crate::config::create_private_dir;
use crate::provider::ChatMessage;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize, Deserialize)]
struct SessionEvent {
    message: ChatMessage,
}

#[derive(Clone, Debug)]
pub struct SessionStore {
    path: PathBuf,
}

impl SessionStore {
    pub fn new(sessions_dir: impl Into<PathBuf>, session_id: &str) -> Result<Self> {
        ensure!(
            !session_id.is_empty()
                && session_id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')),
            "invalid session id"
        );
        let dir = sessions_dir.into();
        create_private_dir(&dir)?;
        Ok(Self {
            path: dir.join(format!("{session_id}.jsonl")),
        })
    }
    pub fn load(&self) -> Result<Vec<ChatMessage>> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        let file = fs::File::open(&self.path)
            .with_context(|| format!("failed to open session {}", self.path.display()))?;
        BufReader::new(file)
            .lines()
            .map(|line| {
                let line = line.context("failed to read session")?;
                Ok(serde_json::from_str::<SessionEvent>(&line)
                    .with_context(|| format!("invalid session record in {}", self.path.display()))?
                    .message)
            })
            .collect()
    }
    pub fn append(&self, message: &ChatMessage) -> Result<()> {
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&self.path)
            .with_context(|| format!("failed to open session {}", self.path.display()))?;
        serde_json::to_writer(
            &mut file,
            &SessionEvent {
                message: message.clone(),
            },
        )
        .context("failed to serialize session record")?;
        file.write_all(b"\n")
            .context("failed to append session record")?;
        file.flush().context("failed to flush session record")?;
        Ok(())
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trips_jsonl() {
        let dir = std::env::temp_dir().join(format!("harness-session-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir, "abc-1").unwrap();
        store.append(&ChatMessage::user("hello")).unwrap();
        assert_eq!(store.load().unwrap()[0].content.as_deref(), Some("hello"));
        let _ = fs::remove_dir_all(dir);
    }
}
