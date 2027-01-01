pub mod browser;
pub mod files;
pub mod memory;
pub mod plan;
pub mod shell;

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::plan::{PlanHandle, new_plan_handle};
use crate::provider::ToolDefinition;
use crate::redact::Redactor;

pub type ToolFuture<'a> = Pin<Box<dyn Future<Output = Result<String>> + Send + 'a>>;

#[derive(Debug, Clone)]
pub struct ToolContext {
    project_root: PathBuf,
}

impl ToolContext {
    pub fn new(project_root: impl Into<PathBuf>) -> Result<Self> {
        let project_root = project_root.into();
        let project_root = project_root.canonicalize().with_context(|| {
            format!("failed to resolve project root {}", project_root.display())
        })?;
        ensure_directory(&project_root)?;
        Ok(Self { project_root })
    }

    pub fn project_root(&self) -> &std::path::Path {
        &self.project_root
    }
}

fn ensure_directory(path: &std::path::Path) -> Result<()> {
    if !path.is_dir() {
        bail!("project root {} is not a directory", path.display());
    }
    Ok(())
}

pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn definition(&self) -> ToolDefinition;

    fn requires_approval(&self, args: &Value) -> bool;
    fn approval_preview(&self, args: &Value) -> String;

    fn approval_reason(&self, _args: &Value) -> String {
        format!("Do you want to allow {} to run?", self.name())
    }

    fn plan_handle(&self) -> Option<PlanHandle> {
        None
    }

    fn status(&self) -> Option<String> {
        None
    }

    fn modifies_working_tree(&self) -> bool {
        true
    }

    fn execute<'a>(&'a self, args: &'a Value, ctx: &'a ToolContext) -> ToolFuture<'a>;
}

pub struct ToolRegistry {
    tools: Vec<Box<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new(tools: Vec<Box<dyn Tool>>) -> Result<Self> {
        for (index, tool) in tools.iter().enumerate() {
            for other in tools.iter().skip(index + 1) {
                if tool.name() == other.name() {
                    bail!("duplicate tool name '{}'", tool.name());
                }
            }
        }
        Ok(Self { tools })
    }

    pub fn with_read_file() -> Result<Self> {
        Self::new(vec![Box::new(files::ReadFileTool)])
    }

    pub fn with_builtin_tools(redactor: Redactor) -> Result<Self> {
        Self::with_extra_tools(redactor, Vec::new())
    }

    pub fn with_extra_tools(redactor: Redactor, extra: Vec<Box<dyn Tool>>) -> Result<Self> {
        let plan = new_plan_handle();
        let mut tools: Vec<Box<dyn Tool>> = vec![
            Box::new(files::ReadFileTool),
            Box::new(plan::UpdatePlanTool::new(plan)),
            Box::new(shell::ShellTool),
            Box::new(memory::RememberTool::new(redactor)),
        ];
        tools.extend(extra);
        Self::new(tools)
    }

    pub fn plan_handle(&self) -> Option<PlanHandle> {
        self.tools.iter().find_map(|tool| tool.plan_handle())
    }

    pub fn definitions(&self) -> Vec<ToolDefinition> {
        self.tools.iter().map(|tool| tool.definition()).collect()
    }

    pub fn names(&self) -> Vec<&str> {
        self.tools.iter().map(|tool| tool.name()).collect()
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools
            .iter()
            .find(|tool| tool.name() == name)
            .map(|tool| tool.as_ref())
    }
}

pub fn format_arguments(args: &Value) -> String {
    serde_json::to_string_pretty(args).unwrap_or_else(|_| args.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::files::ReadFileTool;

    #[test]
    fn registry_rejects_duplicate_names() {
        let result = ToolRegistry::new(vec![Box::new(ReadFileTool), Box::new(ReadFileTool)]);
        assert!(result.is_err());
    }

    #[test]
    fn registry_exposes_read_file() {
        let registry = ToolRegistry::with_read_file().unwrap();
        assert_eq!(registry.names(), vec!["read_file"]);
        let definitions = registry.definitions();
        assert_eq!(definitions[0].function.name, "read_file");
        assert_eq!(definitions[0].r#type, "function");
        assert!(registry.get("missing").is_none());
    }

    #[test]
    fn registry_exposes_builtin_tools_and_plan_handle() {
        let registry = ToolRegistry::with_builtin_tools(Redactor::default()).unwrap();
        assert_eq!(
            registry.names(),
            vec!["read_file", "update_plan", "shell", "remember"]
        );
        assert!(registry.plan_handle().is_some());
        assert!(registry.get("update_plan").is_some());
        assert!(registry.get("shell").is_some());
        assert!(registry.get("remember").is_some());
    }
}
