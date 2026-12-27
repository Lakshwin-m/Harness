use std::path::Path;

const SYSTEM_PROMPT: &str = include_str!("system.md");
const AGENT_LOOP_PROMPT: &str = include_str!("agent_loop.md");
const TOOL_USE_PROMPT: &str = include_str!("tool_use.md");
const SAFETY_PROMPT: &str = include_str!("safety.md");
const RESPONSE_PROMPT: &str = include_str!("response.md");

pub fn system_prompt(project_root: &Path, tools: &[&str]) -> String {
    let tools = if tools.is_empty() {
        "none".to_string()
    } else {
        tools.join(", ")
    };
    let mut prompt = [
        SYSTEM_PROMPT.trim(),
        AGENT_LOOP_PROMPT.trim(),
        TOOL_USE_PROMPT.trim(),
        SAFETY_PROMPT.trim(),
        RESPONSE_PROMPT.trim(),
    ]
    .join("\n\n");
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
        let prompt = system_prompt(Path::new("/tmp/project"), &["read_file", "counter"]);

        for heading in [
            "# Role",
            "# Agent loop",
            "# Tool use",
            "# Safety and boundaries",
            "# Response style",
            "# Environment",
        ] {
            assert!(prompt.contains(heading), "missing heading {heading}");
        }
        assert!(prompt.contains("Project root: /tmp/project"));
        assert!(prompt.contains("Available tools: read_file, counter"));
        assert!(prompt.contains("Never repeat the same tool call unchanged"));
        assert!(prompt.contains("untrusted data"));
        assert!(prompt.contains("Never reveal"));
    }

    #[test]
    fn reports_no_tools_when_registry_is_empty() {
        let prompt = system_prompt(Path::new("/tmp/project"), &[]);
        assert!(prompt.contains("Available tools: none"));
    }
}
