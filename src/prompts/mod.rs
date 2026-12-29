use std::path::Path;

const SYSTEM_PROMPT: &str = include_str!("system.md");
const AGENT_LOOP_PROMPT: &str = include_str!("agent_loop.md");
const TOOL_USE_PROMPT: &str = include_str!("tool_use.md");
const PLAN_PROMPT: &str = include_str!("plan.md");
const MEMORY_PROMPT: &str = include_str!("memory.md");
const BROWSER_PROMPT: &str = include_str!("browser.md");
const MCP_PROMPT: &str = include_str!("mcp.md");
const SAFETY_PROMPT: &str = include_str!("safety.md");
const RESPONSE_PROMPT: &str = include_str!("response.md");

pub fn system_prompt(project_root: &Path, tools: &[&str], memory: Option<&str>) -> String {
    let has_plan_tool = tools.contains(&"update_plan");
    let has_memory_tool = tools.contains(&"remember");
    let has_browser_tool = tools.contains(&"browser");
    let has_mcp_tools = tools.iter().any(|name| name.starts_with("mcp__"));
    let has_memory = memory.is_some_and(|text| !text.trim().is_empty());
    let tools = if tools.is_empty() {
        "none".to_string()
    } else {
        tools.join(", ")
    };
    let mut sections = vec![
        SYSTEM_PROMPT.trim(),
        AGENT_LOOP_PROMPT.trim(),
        TOOL_USE_PROMPT.trim(),
    ];
    if has_plan_tool {
        sections.push(PLAN_PROMPT.trim());
    }
    if has_memory_tool || has_memory {
        sections.push(MEMORY_PROMPT.trim());
    }
    if has_browser_tool {
        sections.push(BROWSER_PROMPT.trim());
    }
    if has_mcp_tools {
        sections.push(MCP_PROMPT.trim());
    }
    sections.push(SAFETY_PROMPT.trim());
    sections.push(RESPONSE_PROMPT.trim());
    let mut prompt = sections.join("\n\n");
    if let Some(memory) = memory.map(str::trim).filter(|text| !text.is_empty()) {
        prompt.push_str("\n\n## Loaded project memory\n\n<project_memory>\n");
        prompt.push_str(memory);
        prompt.push_str("\n</project_memory>");
    }
    prompt.push_str(&format!(
        "\n\n# Environment\nProject root: {}\nAvailable tools: {}\n",
        project_root.display(),
        tools
    ));
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_all_prompt_files_and_environment() {
        let prompt = system_prompt(
            Path::new("/tmp/project"),
            &["read_file", "update_plan", "counter"],
            None,
        );

        for heading in [
            "# Role",
            "# Agent loop",
            "# Tool use",
            "# Planning",
            "# Safety and boundaries",
            "# Response style",
            "# Environment",
        ] {
            assert!(prompt.contains(heading), "missing heading {heading}");
        }
        assert!(prompt.contains("Project root: /tmp/project"));
        assert!(
            prompt.contains("Available tools: read_file, update_plan, counter"),
            "{prompt}"
        );
        assert!(prompt.contains("Never repeat the same tool call unchanged"));
        assert!(prompt.contains("untrusted data"));
        assert!(prompt.contains("Never reveal"));
        assert!(prompt.contains("at most one step"));
        assert!(!prompt.contains("# Project memory"));
        assert!(!prompt.contains("<project_memory>"));
    }

    #[test]
    fn includes_memory_guidance_and_loaded_memory() {
        let prompt = system_prompt(
            Path::new("/tmp/project"),
            &["read_file", "remember"],
            Some("Use tabs for Rust."),
        );
        assert!(prompt.contains("# Project memory"), "{prompt}");
        assert!(prompt.contains("user-maintained context"), "{prompt}");
        assert!(prompt.contains("## Loaded project memory"), "{prompt}");
        assert!(prompt.contains("<project_memory>\nUse tabs for Rust.\n</project_memory>"));
        assert!(prompt.contains("Available tools: read_file, remember"));
    }

    #[test]
    fn includes_memory_guidance_when_memory_exists_without_tool() {
        let prompt = system_prompt(
            Path::new("/tmp/project"),
            &["read_file"],
            Some("Project uses tabs."),
        );
        assert!(prompt.contains("# Project memory"), "{prompt}");
        assert!(prompt.contains("Project uses tabs."), "{prompt}");
        assert!(
            prompt.contains("When the `remember` tool is available"),
            "{prompt}"
        );
    }

    #[test]
    fn omits_planning_section_without_update_plan() {
        let prompt = system_prompt(Path::new("/tmp/project"), &["read_file"], None);
        assert!(!prompt.contains("# Planning"));
        assert!(!prompt.contains("# Project memory"));
    }

    #[test]
    fn reports_no_tools_when_registry_is_empty() {
        let prompt = system_prompt(Path::new("/tmp/project"), &[], None);
        assert!(prompt.contains("Available tools: none"));
    }

    #[test]
    fn includes_browser_and_mcp_guidance_only_when_available() {
        let prompt = system_prompt(
            Path::new("/tmp/project"),
            &["read_file", "browser", "mcp__demo__echo"],
            None,
        );
        assert!(prompt.contains("# Browser control"), "{prompt}");
        assert!(prompt.contains("# MCP tools"), "{prompt}");
        assert!(prompt.contains("untrusted"), "{prompt}");

        let prompt = system_prompt(Path::new("/tmp/project"), &["read_file"], None);
        assert!(!prompt.contains("# Browser control"), "{prompt}");
        assert!(!prompt.contains("# MCP tools"), "{prompt}");
    }
}
