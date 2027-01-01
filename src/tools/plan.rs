use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};

use crate::plan::{Plan, PlanHandle, PlanStep, StepStatus, replace};
use crate::provider::ToolDefinition;
use crate::tools::{Tool, ToolContext, ToolFuture, format_arguments};

const MAX_PLAN_STEPS: usize = 20;
const MAX_STEP_CHARS: usize = 200;

pub struct UpdatePlanTool {
    plan: PlanHandle,
}

impl UpdatePlanTool {
    pub fn new(plan: PlanHandle) -> Self {
        Self { plan }
    }
}

impl Tool for UpdatePlanTool {
    fn name(&self) -> &str {
        "update_plan"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            self.name(),
            "Replace the optional task plan shown to the user. Use it for multi-step work, keep at most one step in_progress, and mark steps completed as you finish them. Pass an empty plan to clear it.",
            json!({
                "type": "object",
                "properties": {
                    "explanation": {
                        "type": "string",
                        "description": "Short optional note about why the plan changed."
                    },
                    "plan": {
                        "type": "array",
                        "maxItems": MAX_PLAN_STEPS,
                        "items": {
                            "type": "object",
                            "properties": {
                                "step": {
                                    "type": "string",
                                    "description": "Short description of one step."
                                },
                                "status": {
                                    "type": "string",
                                    "enum": ["pending", "in_progress", "completed"]
                                }
                            },
                            "required": ["step", "status"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["plan"],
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
        format!("update_plan {}", format_arguments(args))
    }

    fn plan_handle(&self) -> Option<PlanHandle> {
        Some(self.plan.clone())
    }

    fn execute<'a>(&'a self, args: &'a Value, _ctx: &'a ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let (plan, explanation) = parse_plan(args)?;
            let updated = replace(&self.plan, plan);
            if updated.is_empty() {
                return Ok("Plan cleared.".to_string());
            }
            let mut output = String::from("Plan updated.");
            if let Some(explanation) = explanation {
                output.push(' ');
                output.push_str(&explanation);
            }
            output.push('\n');
            output.push_str(&updated.render_plain());
            Ok(output)
        })
    }
}

fn parse_plan(args: &Value) -> Result<(Plan, Option<String>)> {
    let raw = args
        .get("plan")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing required array argument 'plan'"))?;
    ensure!(
        raw.len() <= MAX_PLAN_STEPS,
        "'plan' cannot contain more than {MAX_PLAN_STEPS} steps"
    );
    let explanation = match args.get("explanation") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Some(_) => return Err(anyhow!("'explanation' must be a string")),
    };

    let mut steps = Vec::with_capacity(raw.len());
    let mut in_progress = 0usize;
    for (index, item) in raw.iter().enumerate() {
        let number = index + 1;
        let object = item
            .as_object()
            .ok_or_else(|| anyhow!("plan step {number} must be an object"))?;
        let step = object
            .get("step")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|step| !step.is_empty())
            .ok_or_else(|| anyhow!("plan step {number} is missing a non-empty 'step' string"))?;
        ensure!(
            step.chars().count() <= MAX_STEP_CHARS,
            "plan step {number} is too long (limit {MAX_STEP_CHARS} characters)"
        );
        let status_text = object
            .get("status")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("plan step {number} is missing a 'status' string"))?;
        let status = StepStatus::parse(status_text).ok_or_else(|| {
            anyhow!(
                "plan step {number} has invalid status '{status_text}'; expected pending, in_progress, or completed"
            )
        })?;
        if status == StepStatus::InProgress {
            in_progress += 1;
        }
        steps.push(PlanStep {
            step: step.to_string(),
            status,
        });
    }
    ensure!(in_progress <= 1, "at most one plan step may be in_progress");
    Ok((Plan::new(steps), explanation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    use crate::plan::{active_step_number, new_plan_handle, snapshot};

    fn temp_project(label: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("harness-plan-tool-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn parses_valid_plan_and_rejects_invalid_steps() {
        let (plan, explanation) = parse_plan(&json!({
            "explanation": "Starting",
            "plan": [
                {"step": "Read code", "status": "completed"},
                {"step": "Edit code", "status": "in_progress"}
            ]
        }))
        .unwrap();
        assert_eq!(plan.steps.len(), 2);
        assert_eq!(plan.active_step_number(), Some(2));
        assert_eq!(explanation.as_deref(), Some("Starting"));

        let error = parse_plan(&json!({
            "plan": [
                {"step": "A", "status": "in_progress"},
                {"step": "B", "status": "in_progress"}
            ]
        }))
        .unwrap_err()
        .to_string();
        assert!(error.contains("at most one"), "{error}");

        let error = parse_plan(&json!({
            "plan": [{"step": "A", "status": "done"}]
        }))
        .unwrap_err()
        .to_string();
        assert!(error.contains("invalid status"), "{error}");

        let error = parse_plan(&json!({"plan": [{"step": "  ", "status": "pending"}]}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("non-empty"), "{error}");

        let error = parse_plan(&json!({})).unwrap_err().to_string();
        assert!(error.contains("missing required"), "{error}");
    }

    #[tokio::test]
    async fn updates_and_clears_the_shared_plan() {
        let handle = new_plan_handle();
        let tool = UpdatePlanTool::new(handle.clone());
        let project = temp_project("update");
        let context = ToolContext::new(&project).unwrap();

        let output = tool
            .execute(
                &json!({
                    "plan": [
                        {"step": "Inspect", "status": "completed"},
                        {"step": "Change", "status": "in_progress"}
                    ]
                }),
                &context,
            )
            .await
            .unwrap();
        assert!(output.contains("Plan updated"), "{output}");
        assert_eq!(active_step_number(&handle), Some(2));
        assert_eq!(snapshot(&handle).completed_steps(), 1);

        let output = tool.execute(&json!({"plan": []}), &context).await.unwrap();
        assert_eq!(output, "Plan cleared.");
        assert!(snapshot(&handle).is_empty());

        let error = tool
            .execute(
                &json!({"plan": [{"step": "A", "status": "in_progress"}, {"step": "B", "status": "in_progress"}]}),
                &context,
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("at most one"), "{error}");
        assert!(snapshot(&handle).is_empty());
        let _ = fs::remove_dir_all(&project);
    }
}
