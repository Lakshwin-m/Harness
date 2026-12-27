use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::Value;

use crate::config::create_private_dir;
use crate::provider::Usage;
use crate::redact::Redactor;

#[derive(Debug, Clone, Serialize)]
pub struct AuditRecord {
    pub time: String,
    pub session_id: String,
    pub event: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub tool: Option<String>,
    pub arguments: Option<Value>,
    pub plan_step: Option<usize>,
    pub decision: Option<String>,
    pub result: Option<String>,
    pub tokens: Option<Usage>,
}

impl AuditRecord {
    pub fn new(session_id: &str, event: &str) -> Self {
        Self {
            time: utc_now_rfc3339(),
            session_id: session_id.to_string(),
            event: event.to_string(),
            provider: None,
            model: None,
            tool: None,
            arguments: None,
            plan_step: None,
            decision: None,
            result: None,
            tokens: None,
        }
    }

    pub fn with_model(mut self, provider: &str, model: &str, usage: Usage) -> Self {
        self.provider = Some(provider.to_string());
        self.model = Some(model.to_string());
        self.tokens = Some(usage);
        self
    }

    pub fn with_tool(mut self, tool: &str, arguments: Value) -> Self {
        self.tool = Some(tool.to_string());
        self.arguments = Some(arguments);
        self
    }

    pub fn with_decision(mut self, decision: &str) -> Self {
        self.decision = Some(decision.to_string());
        self
    }

    pub fn with_result(mut self, result: impl Into<String>) -> Self {
        self.result = Some(result.into());
        self
    }
}

#[derive(Clone)]
pub struct AuditLog {
    dir: PathBuf,
    session_id: String,
    redactor: Redactor,
}

impl AuditLog {
    pub fn new(dir: PathBuf, session_id: impl Into<String>, redactor: Redactor) -> Result<Self> {
        create_private_dir(&dir)?;
        Ok(Self {
            dir,
            session_id: session_id.into(),
            redactor,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn today_path(&self) -> PathBuf {
        self.path_for_time(&utc_now_rfc3339())
    }

    fn path_for_time(&self, time: &str) -> PathBuf {
        let date = time
            .get(..10)
            .filter(|date| date.len() == 10)
            .unwrap_or("unknown");
        self.dir.join(format!("{date}.jsonl"))
    }

    pub fn record(&self, mut record: AuditRecord) -> Result<()> {
        record.session_id = self.session_id.clone();
        record.provider = record.provider.map(|value| self.redactor.redact(&value));
        record.model = record.model.map(|value| self.redactor.redact(&value));
        record.tool = record.tool.map(|value| self.redactor.redact(&value));
        record.decision = record.decision.map(|value| self.redactor.redact(&value));
        record.result = record.result.map(|value| self.redactor.redact(&value));
        if let Some(arguments) = &mut record.arguments {
            self.redactor.redact_value(arguments);
        }

        let path = self.path_for_time(&record.time);
        let mut line =
            serde_json::to_string(&record).context("failed to serialize audit record")?;
        line = self.redactor.redact(&line);
        line.push('\n');

        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&path)
            .with_context(|| format!("failed to open audit log {}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
                .with_context(|| format!("failed to secure audit log {}", path.display()))?;
        }
        file.write_all(line.as_bytes())
            .with_context(|| format!("failed to append audit log {}", path.display()))?;
        file.flush()
            .with_context(|| format!("failed to flush audit log {}", path.display()))?;
        Ok(())
    }

    pub fn recent_lines(&self, limit: usize) -> Result<Vec<String>> {
        let path = self.today_path();
        if !path.exists() {
            return Ok(Vec::new());
        }
        let mut raw = String::new();
        fs::File::open(&path)
            .and_then(|mut file| file.read_to_string(&mut raw))
            .with_context(|| format!("failed to read audit log {}", path.display()))?;
        let lines: Vec<String> = raw.lines().map(str::to_string).collect();
        let start = lines.len().saturating_sub(limit);
        Ok(lines[start..].to_vec())
    }
}

pub fn utc_now_rfc3339() -> String {
    format_system_time(SystemTime::now())
}

fn format_system_time(time: SystemTime) -> String {
    let duration = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    format_unix(duration.as_secs(), duration.subsec_millis())
}

fn format_unix(seconds: u64, millis: u32) -> String {
    let days = (seconds / 86_400) as i64;
    let seconds_of_day = seconds % 86_400;
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

// Howard Hinnant's civil_from_days, with day 0 = 1970-01-01.
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

pub fn validate_audit_location(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty() {
        bail!("audit directory cannot be empty");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("harness-audit-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn formats_known_timestamps() {
        assert_eq!(format_unix(0, 0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_unix(1_700_000_000, 123), "2023-11-14T22:13:20.123Z");
        assert_eq!(format_unix(1_709_164_800, 0), "2024-02-29T00:00:00.000Z");
    }

    #[test]
    fn appends_jsonl_and_redacts_secrets() {
        let dir = temp_dir("append");
        let secret = "sk-or-v1-supersecret-123456";
        let redactor = Redactor::new([secret]);
        let audit = AuditLog::new(dir.join("audit"), "session-test", redactor).unwrap();

        audit
            .record(
                AuditRecord::new("ignored", "tool_call")
                    .with_tool("read_file", json!({"path": secret}))
                    .with_decision("allowed")
                    .with_result(format!("read {secret}")),
            )
            .unwrap();
        audit
            .record(AuditRecord::new("ignored", "model_call").with_model(
                "openrouter",
                "fake",
                Usage::default(),
            ))
            .unwrap();

        let path = audit.today_path();
        let raw = fs::read_to_string(&path).unwrap();
        assert_eq!(raw.lines().count(), 2);
        assert!(!raw.contains(secret), "{raw}");
        assert!(raw.contains("[REDACTED]"), "{raw}");

        let first: Value = serde_json::from_str(raw.lines().next().unwrap()).unwrap();
        assert_eq!(first["session_id"], "session-test");
        assert_eq!(first["tool"], "read_file");
        assert_eq!(first["decision"], "allowed");
        assert_eq!(first["arguments"]["path"], "[REDACTED]");

        let recent = audit.recent_lines(1).unwrap();
        assert_eq!(recent.len(), 1);
        assert!(recent[0].contains("model_call"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_lines_returns_empty_before_first_record() {
        let dir = temp_dir("empty");
        let audit = AuditLog::new(dir.join("audit"), "s", Redactor::default()).unwrap();
        assert!(audit.recent_lines(5).unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
