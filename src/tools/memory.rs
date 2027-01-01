use anyhow::{anyhow, ensure};
use serde_json::{Value, json};

use crate::memory::{self, MAX_MEMORY_BYTES};
use crate::provider::ToolDefinition;
use crate::redact::Redactor;
use crate::tools::{Tool, ToolContext, ToolFuture, format_arguments};

const MAX_ENTRY_CHARS: usize = 4_000;

pub struct RememberTool {
    redactor: Redactor,
}

impl RememberTool {
    pub fn new(redactor: Redactor) -> Self {
        Self { redactor }
    }
}

impl Tool for RememberTool {
    fn name(&self) -> &str {
        "remember"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            self.name(),
            "Append a concise durable project fact, convention, or user preference to .harness/memory.md so it is loaded in future sessions. Use only when the user explicitly asks you to remember something or confirms a stable project convention. Do not store secrets or transient task details. Requires user approval.",
            json!({
                "type": "object",
                "properties": {
                    "content": {
                        "type": "string",
                        "description": "Concise memory entry to append."
                    }
                },
                "required": ["content"],
                "additionalProperties": false
            }),
        )
    }

    fn requires_approval(&self, _args: &Value) -> bool {
        true
    }

    fn modifies_working_tree(&self) -> bool {
        false
    }

    fn approval_preview(&self, args: &Value) -> String {
        let content = args
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default();
        self.redactor.redact(&format!(
            "remember (append to .harness/memory.md)\n{}\n{}",
            clip_chars(content, 1_000),
            format_arguments(args)
        ))
    }

    fn approval_reason(&self, _args: &Value) -> String {
        "Do you want to allow Harness to update the project memory?".to_string()
    }

    fn execute<'a>(&'a self, args: &'a Value, ctx: &'a ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let content = args
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("missing required string argument 'content'"))?;
            let content = content.trim();
            ensure!(!content.is_empty(), "memory content cannot be empty");
            ensure!(
                content.chars().count() <= MAX_ENTRY_CHARS,
                "memory content is too long (limit {MAX_ENTRY_CHARS} characters)"
            );
            let redacted = self.redactor.redact(content);
            ensure!(
                redacted.len() <= MAX_MEMORY_BYTES,
                "memory content is too large (limit {MAX_MEMORY_BYTES} bytes)"
            );
            let updated = memory::ProjectMemory::append(ctx.project_root(), &redacted)?;
            Ok(format!(
                "Saved to project memory ({} bytes total): {}",
                updated.content().map_or(0, str::len),
                updated.path().display()
            ))
        })
    }
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let suffix = "...";
    let keep = max_chars.saturating_sub(suffix.len());
    let mut clipped: String = text.chars().take(keep).collect();
    clipped.push_str(suffix);
    clipped
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_project(label: &str) -> (PathBuf, PathBuf) {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "harness-remember-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let project = base.join("project");
        fs::create_dir_all(&project).unwrap();
        (base, project)
    }

    #[test]
    fn remember_requires_approval_and_redacts_preview() {
        let tool = RememberTool::new(Redactor::new(["sk-secret-value"]));
        let args = json!({"content": "token sk-secret-value"});
        assert!(tool.requires_approval(&args));
        let preview = tool.approval_preview(&args);
        assert!(!preview.contains("sk-secret-value"), "{preview}");
        assert!(preview.contains("[REDACTED]"), "{preview}");
        assert_eq!(tool.definition().function.name, "remember");
    }

    #[tokio::test]
    async fn remembers_redacted_content_and_rejects_bad_input() {
        let (base, project) = temp_project("execute");
        let tool = RememberTool::new(Redactor::new(["sk-secret-value"]));
        let ctx = ToolContext::new(&project).unwrap();
        let output = tool
            .execute(
                &json!({"content": "Use tabs for Rust; token sk-secret-value"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(output.contains("Saved to project memory"), "{output}");
        let saved = fs::read_to_string(project.join(".harness/memory.md")).unwrap();
        assert!(saved.contains("Use tabs for Rust"), "{saved}");
        assert!(!saved.contains("sk-secret-value"), "{saved}");
        assert!(saved.contains("[REDACTED]"), "{saved}");

        for args in [
            json!({}),
            json!({"content": "   "}),
            json!({"content": "x".repeat(MAX_ENTRY_CHARS + 1)}),
        ] {
            assert!(tool.execute(&args, &ctx).await.is_err());
        }
        let _ = fs::remove_dir_all(&base);
    }
}
