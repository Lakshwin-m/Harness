use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::audit::{AuditLog, AuditRecord};
use crate::context;
use crate::memory::ProjectMemory;
use crate::plan::{self, Plan, PlanHandle};
use crate::prompts;
use crate::provider::{ChatMessage, Provider, Usage};
use crate::redact::Redactor;
use crate::session::SessionStore;
use crate::tools::{ToolContext, ToolRegistry};

const DEFAULT_MAX_TOOL_RESULT_CHARS: usize = 6_000;

#[derive(Debug, Clone)]
pub struct AgentSettings {
    pub max_turns: usize,
    pub input_token_budget: usize,
    pub max_tool_result_chars: usize,
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            max_turns: 30,
            input_token_budget: 5_000,
            max_tool_result_chars: DEFAULT_MAX_TOOL_RESULT_CHARS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub tool: String,
    pub arguments: Value,
    pub preview: String,
    pub reason: String,
}

pub trait Approver: Send + Sync {
    fn approve(&self, request: &ApprovalRequest) -> bool;
}

pub struct DenyAll;

impl Approver for DenyAll {
    fn approve(&self, _request: &ApprovalRequest) -> bool {
        false
    }
}

pub trait AgentUi: Send + Sync {
    fn assistant_text(&self, _text: &str) {}
    fn assistant_delta(&self, _delta: &str) {}
    fn assistant_end(&self) {}
    fn plan_updated(&self, _plan: &Plan) {}
    fn tool_call(&self, _name: &str, _arguments: &Value) {}
    fn tool_result(&self, _name: &str, _ok: bool, _text: &str) {}
    fn edit_diff(&self, _diff: &str) {}
    fn notice(&self, _message: &str) {}
}

pub struct SilentUi;

impl AgentUi for SilentUi {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    Completed,
    MaxTurns,
    RepeatedToolCall,
}

#[derive(Debug, Clone)]
pub struct AgentOutcome {
    pub text: Option<String>,
    pub turns: usize,
    pub usage: Usage,
    pub stop_reason: StopReason,
}

pub struct Agent {
    provider: Provider,
    tools: ToolRegistry,
    audit: AuditLog,
    redactor: Redactor,
    context: ToolContext,
    memory: ProjectMemory,
    settings: AgentSettings,
    messages: Vec<ChatMessage>,
    session_id: String,
    plan: Option<PlanHandle>,
    session: Option<SessionStore>,
}

impl Agent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        provider: Provider,
        tools: ToolRegistry,
        audit: AuditLog,
        redactor: Redactor,
        context: ToolContext,
        memory: ProjectMemory,
        settings: AgentSettings,
        session_id: impl Into<String>,
    ) -> Self {
        let session_id = session_id.into();
        let names = tools.names();
        let memory_prompt = memory.prompt_text(&redactor);
        let system =
            prompts::system_prompt(context.project_root(), &names, memory_prompt.as_deref());
        let plan = tools.plan_handle();
        let sessions_dir = audit
            .dir()
            .parent()
            .map(|dir| dir.join("sessions"))
            .unwrap_or_else(|| audit.dir().to_path_buf());
        let session = SessionStore::new(sessions_dir, &session_id).ok();
        let mut messages = vec![ChatMessage::system(system)];
        if let Some(store) = &session
            && let Ok(saved) = store.load()
        {
            messages.extend(saved);
        }
        Self {
            provider,
            tools,
            audit,
            redactor,
            context,
            memory,
            settings,
            messages,
            session_id,
            plan,
            session,
        }
    }

    pub fn plan(&self) -> Option<PlanHandle> {
        self.plan.clone()
    }

    pub fn provider(&self) -> &Provider {
        &self.provider
    }

    pub fn set_provider(&mut self, provider: Provider) {
        self.provider = provider;
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn memory_display(&self) -> String {
        self.memory.display(&self.redactor)
    }

    pub fn browser_display(&self) -> String {
        let text = self
            .tools
            .get("browser")
            .and_then(|tool| tool.status())
            .unwrap_or_else(|| {
                "Browser tools are disabled. Start harness with --browser to enable isolated Chrome control."
                    .to_string()
            });
        self.redactor.redact(&text)
    }

    pub fn settings(&self) -> &AgentSettings {
        &self.settings
    }

    pub fn project_root(&self) -> &std::path::Path {
        self.context.project_root()
    }

    pub async fn run(
        &mut self,
        user_input: &str,
        ui: &dyn AgentUi,
        approver: &dyn Approver,
    ) -> Result<AgentOutcome> {
        let user_message = ChatMessage::user(user_input);
        self.messages.push(user_message.clone());
        self.persist_message(&user_message)?;
        let mut run_usage = Usage::default();
        let mut last_text: Option<String> = None;
        let mut last_tool_signature: Option<String> = None;
        let mut repeated_tool_count = 0usize;
        let mut turns = 0usize;

        for turn in 1..=self.settings.max_turns {
            turns = turn;
            let definitions = self.tools.definitions();
            let request_messages =
                context::fit_messages(&self.messages, self.settings.input_token_budget);
            let streamed = AtomicBool::new(false);
            let on_delta = |delta: &str| {
                streamed.store(true, Ordering::Relaxed);
                ui.assistant_delta(delta);
            };
            let response = match self
                .provider
                .complete_streaming(request_messages, definitions, &on_delta)
                .await
            {
                Ok(response) => {
                    if streamed.load(Ordering::Relaxed) {
                        ui.assistant_end();
                    }
                    response
                }
                Err(error) => {
                    if streamed.load(Ordering::Relaxed) {
                        ui.assistant_end();
                    }
                    let message = self.redactor.redact(&format!("{error:#}"));
                    let mut record = self.audit_base("model_error");
                    record.decision = Some("error".to_string());
                    record.result = Some(message.clone());
                    self.audit.record(record)?;
                    return Err(anyhow!(message));
                }
            };

            run_usage.add(response.usage);

            let was_streamed = streamed.load(Ordering::Relaxed);
            let content = response.content.filter(|text| !text.trim().is_empty());
            if let Some(text) = &content {
                if !was_streamed {
                    ui.assistant_text(text);
                }
                last_text = Some(text.clone());
            }

            let mut model_record = self.audit_base("model_call");
            model_record.tokens = Some(response.usage);
            model_record.result = Some(match &content {
                Some(text) => clip_chars(text, 500),
                None => "(no text)".to_string(),
            });
            self.audit.record(model_record)?;

            let mut tool_calls = response.tool_calls;
            if tool_calls.is_empty() {
                let text = content.unwrap_or_default();
                let assistant_message = ChatMessage::assistant(text.clone());
                self.messages.push(assistant_message.clone());
                self.persist_message(&assistant_message)?;
                return Ok(AgentOutcome {
                    text: (!text.is_empty()).then_some(text),
                    turns,
                    usage: run_usage,
                    stop_reason: StopReason::Completed,
                });
            }

            for (index, call) in tool_calls.iter_mut().enumerate() {
                if call.id.trim().is_empty() {
                    call.id = format!("call_{turn}_{index}");
                }
            }
            self.messages.push(ChatMessage::assistant_with_tools(
                content,
                tool_calls.clone(),
            ));
            if let Some(message) = self.messages.last().cloned() {
                self.persist_message(&message)?;
            }

            let mut stopped_for_loop = false;
            for call in &tool_calls {
                let call_id = call.id.clone();
                let name = call.function.name.clone();
                let raw_arguments = call.function.arguments.clone();
                let parsed_arguments = parse_tool_arguments(&raw_arguments);

                if stopped_for_loop {
                    self.messages.push(ChatMessage::tool(
                        call_id,
                        "Not executed: the harness stopped this run because the model repeated an identical tool call.",
                    ));
                    continue;
                }

                if let Ok(arguments) = &parsed_arguments {
                    let signature = tool_signature(&name, arguments);
                    if last_tool_signature.as_deref() == Some(signature.as_str()) {
                        repeated_tool_count += 1;
                    } else {
                        last_tool_signature = Some(signature);
                        repeated_tool_count = 1;
                    }

                    if repeated_tool_count >= 3 {
                        let message = format!(
                            "Stopped: the model requested the same tool call three times in a row ({name})."
                        );
                        ui.notice(&message);
                        let mut record = self
                            .audit_base("tool_call")
                            .with_tool(&name, arguments.clone())
                            .with_decision("blocked_loop")
                            .with_result(message.clone());
                        record.provider = Some(self.provider.name().to_string());
                        record.model = Some(self.provider.model().to_string());
                        self.audit.record(record)?;
                        self.messages
                            .push(ChatMessage::tool(call_id, format!("Error: {message}")));
                        stopped_for_loop = true;
                        continue;
                    }
                }

                let tool = match self.tools.get(&name) {
                    Some(tool) => tool,
                    None => {
                        let result = format!("Error: unknown tool '{name}'");
                        self.record_tool_call(
                            &name,
                            Value::String(raw_arguments.clone()),
                            "error",
                            &result,
                        )?;
                        ui.tool_call(&name, &Value::String(raw_arguments.clone()));
                        ui.tool_result(&name, false, &result);
                        self.messages.push(ChatMessage::tool(call_id, result));
                        continue;
                    }
                };

                let arguments = match parsed_arguments {
                    Ok(arguments) => arguments,
                    Err(message) => {
                        let result = format!("Error: invalid arguments for {name}: {message}");
                        self.record_tool_call(
                            &name,
                            Value::String(raw_arguments.clone()),
                            "error",
                            &result,
                        )?;
                        ui.tool_call(&name, &Value::String(raw_arguments.clone()));
                        ui.tool_result(&name, false, &result);
                        self.messages.push(ChatMessage::tool(call_id, result));
                        continue;
                    }
                };

                ui.tool_call(&name, &arguments);

                if tool.requires_approval(&arguments) {
                    let request = ApprovalRequest {
                        tool: name.clone(),
                        arguments: arguments.clone(),
                        preview: tool.approval_preview(&arguments),
                        reason: tool.approval_reason(&arguments),
                    };
                    if !approver.approve(&request) {
                        let result = "Error: user denied permission to run this tool.".to_string();
                        self.record_tool_call(&name, arguments, "denied", &result)?;
                        ui.tool_result(&name, false, &result);
                        self.messages.push(ChatMessage::tool(call_id, result));
                        continue;
                    }
                }

                let snapshot = tool
                    .modifies_working_tree()
                    .then(|| crate::changes::EditSnapshot::capture(self.context.project_root()));
                let (ok, raw_result) = match tool.execute(&arguments, &self.context).await {
                    Ok(output) => (true, output),
                    Err(error) => (false, format!("Error: {error:#}")),
                };
                let result = self.redactor.redact(&clip_tool_output(
                    &raw_result,
                    self.settings.max_tool_result_chars,
                ));
                self.record_tool_call(&name, arguments, "allowed", &result)?;
                ui.tool_result(&name, ok, &result);
                if let Some(snapshot) = snapshot
                    && let Some(diff) = snapshot.diff()
                {
                    ui.edit_diff(&self.redactor.redact(&diff));
                }
                if ok
                    && name == "update_plan"
                    && let Some(plan) = self.plan.as_ref()
                {
                    ui.plan_updated(&plan::snapshot(plan));
                }
                if ok && name == "remember" {
                    self.reload_memory();
                }
                let tool_message = ChatMessage::tool(call_id, result);
                self.messages.push(tool_message.clone());
                self.persist_message(&tool_message)?;
            }

            if stopped_for_loop {
                return Ok(AgentOutcome {
                    text: last_text,
                    turns,
                    usage: run_usage,
                    stop_reason: StopReason::RepeatedToolCall,
                });
            }

            if turn == self.settings.max_turns {
                let message = format!(
                    "Reached the maximum of {} turns; stopping. The task may be incomplete.",
                    self.settings.max_turns
                );
                ui.notice(&message);
                return Ok(AgentOutcome {
                    text: last_text,
                    turns,
                    usage: run_usage,
                    stop_reason: StopReason::MaxTurns,
                });
            }
        }

        Ok(AgentOutcome {
            text: last_text,
            turns,
            usage: run_usage,
            stop_reason: StopReason::MaxTurns,
        })
    }

    pub fn repair_interrupted_run(&mut self) -> Result<()> {
        let start = self
            .messages
            .iter()
            .rposition(|message| message.role == "user")
            .map(|index| index + 1)
            .unwrap_or(0);
        let Some(relative) = self.messages[start..]
            .iter()
            .rposition(|message| message.role == "assistant" && message.tool_calls.is_some())
        else {
            return Ok(());
        };
        let assistant_index = start + relative;
        let calls = self.messages[assistant_index]
            .tool_calls
            .clone()
            .unwrap_or_default();
        let answered: Vec<String> = self.messages[assistant_index + 1..]
            .iter()
            .filter(|message| message.role == "tool")
            .filter_map(|message| message.tool_call_id.clone())
            .collect();
        for call in calls {
            if answered.contains(&call.id) {
                continue;
            }
            let message = ChatMessage::tool(call.id, "Error: run interrupted by user.");
            self.persist_message(&message)?;
            self.messages.push(message);
        }
        Ok(())
    }

    fn reload_memory(&mut self) {
        if let Ok(memory) = ProjectMemory::load(self.context.project_root()) {
            self.memory = memory;
            self.refresh_system_prompt();
        }
    }

    fn persist_message(&self, message: &ChatMessage) -> Result<()> {
        let Some(session) = &self.session else {
            return Ok(());
        };
        let mut safe = message.clone();
        safe.content = safe.content.map(|text| self.redactor.redact(&text));
        if let Some(calls) = &mut safe.tool_calls {
            for call in calls {
                call.function.arguments = self.redactor.redact(&call.function.arguments);
                call.function.name = self.redactor.redact(&call.function.name);
            }
        }
        session.append(&safe)
    }

    fn refresh_system_prompt(&mut self) {
        let names = self.tools.names();
        let memory_prompt = self.memory.prompt_text(&self.redactor);
        let system = prompts::system_prompt(
            self.context.project_root(),
            &names,
            memory_prompt.as_deref(),
        );
        if let Some(first) = self.messages.first_mut() {
            *first = ChatMessage::system(system);
        }
    }

    fn audit_base(&self, event: &str) -> AuditRecord {
        let mut record = AuditRecord::new(&self.session_id, event);
        record.provider = Some(self.provider.name().to_string());
        record.model = Some(self.provider.model().to_string());
        record.plan_step = self.plan.as_ref().and_then(plan::active_step_number);
        record
    }

    fn record_tool_call(
        &self,
        name: &str,
        arguments: Value,
        decision: &str,
        result: &str,
    ) -> Result<()> {
        let mut record = self
            .audit_base("tool_call")
            .with_tool(name, arguments)
            .with_decision(decision)
            .with_result(result);
        record.provider = Some(self.provider.name().to_string());
        record.model = Some(self.provider.model().to_string());
        self.audit.record(record)
    }
}

fn parse_tool_arguments(raw: &str) -> std::result::Result<Value, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_str(trimmed)
        .map_err(|error| format!("arguments are not valid JSON: {error}"))?;
    if !value.is_object() {
        return Err("arguments must be a JSON object".to_string());
    }
    Ok(value)
}

fn tool_signature(name: &str, arguments: &Value) -> String {
    let canonical = serde_json::to_string(arguments).unwrap_or_else(|_| arguments.to_string());
    format!("{name}\n{canonical}")
}

fn clip_tool_output(text: &str, max_chars: usize) -> String {
    if text.is_empty() {
        return "(no output)".to_string();
    }
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    let note = format!("\n...[output clipped: showing head and tail of {total} chars]...\n");
    let available = max_chars.saturating_sub(note.chars().count()).max(2);
    let head_count = available / 2;
    let tail_count = available - head_count;
    let head: String = text.chars().take(head_count).collect();
    let tail: String = {
        let mut chars: Vec<char> = text.chars().rev().take(tail_count).collect();
        chars.reverse();
        chars.into_iter().collect()
    };
    format!("{head}{note}{tail}")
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
    use crate::provider::{
        ChatMessage, ChatResponse, FakeProvider, FunctionCall, ToolCall, ToolDefinition,
    };
    use crate::tools::{Tool, ToolContext, ToolFuture};
    use serde_json::json;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_base(label: &str) -> (PathBuf, PathBuf, PathBuf) {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let base =
            std::env::temp_dir().join(format!("harness-agent-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let project = base.join("project");
        let audit_dir = base.join("audit");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&audit_dir).unwrap();
        (base, project, audit_dir)
    }

    fn read_audit(audit_dir: &Path) -> Vec<Value> {
        let mut lines = Vec::new();
        for entry in fs::read_dir(audit_dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            let raw = fs::read_to_string(&path).unwrap();
            for line in raw.lines() {
                lines.push(serde_json::from_str(line).unwrap());
            }
        }
        lines
    }

    fn build_agent(
        provider: Provider,
        tools: ToolRegistry,
        project: &Path,
        audit_dir: &Path,
        settings: AgentSettings,
        redactor: Redactor,
    ) -> Agent {
        let context = ToolContext::new(project).unwrap();
        let memory = ProjectMemory::load(project).unwrap();
        let audit =
            AuditLog::new(audit_dir.to_path_buf(), "session-test", redactor.clone()).unwrap();
        Agent::new(
            provider,
            tools,
            audit,
            redactor,
            context,
            memory,
            settings,
            "session-test",
        )
    }

    struct CaptureUi {
        texts: Mutex<Vec<String>>,
        deltas: Mutex<Vec<String>>,
        ends: AtomicUsize,
        plans: Mutex<Vec<Plan>>,
        notices: Mutex<Vec<String>>,
        results: Mutex<Vec<(String, bool, String)>>,
    }

    impl CaptureUi {
        fn new() -> Self {
            Self {
                texts: Mutex::new(Vec::new()),
                deltas: Mutex::new(Vec::new()),
                ends: AtomicUsize::new(0),
                plans: Mutex::new(Vec::new()),
                notices: Mutex::new(Vec::new()),
                results: Mutex::new(Vec::new()),
            }
        }
    }

    impl AgentUi for CaptureUi {
        fn assistant_text(&self, text: &str) {
            self.texts.lock().unwrap().push(text.to_string());
        }

        fn assistant_delta(&self, delta: &str) {
            self.deltas.lock().unwrap().push(delta.to_string());
        }

        fn assistant_end(&self) {
            self.ends.fetch_add(1, Ordering::SeqCst);
        }

        fn plan_updated(&self, plan: &Plan) {
            self.plans.lock().unwrap().push(plan.clone());
        }

        fn tool_result(&self, name: &str, ok: bool, text: &str) {
            self.results
                .lock()
                .unwrap()
                .push((name.to_string(), ok, text.to_string()));
        }

        fn notice(&self, message: &str) {
            self.notices.lock().unwrap().push(message.to_string());
        }
    }

    struct FixedApprover {
        allow: bool,
        seen: Mutex<Vec<ApprovalRequest>>,
    }

    impl FixedApprover {
        fn new(allow: bool) -> Self {
            Self {
                allow,
                seen: Mutex::new(Vec::new()),
            }
        }
    }

    impl Approver for FixedApprover {
        fn approve(&self, request: &ApprovalRequest) -> bool {
            self.seen.lock().unwrap().push(request.clone());
            self.allow
        }
    }

    struct CounterTool {
        calls: Arc<AtomicUsize>,
    }

    impl Tool for CounterTool {
        fn name(&self) -> &str {
            "counter"
        }

        fn definition(&self) -> ToolDefinition {
            ToolDefinition::function(
                "counter",
                "increments a counter",
                json!({"type": "object", "properties": {}}),
            )
        }

        fn requires_approval(&self, _args: &Value) -> bool {
            true
        }

        fn approval_preview(&self, args: &Value) -> String {
            format!("counter {}", args)
        }

        fn execute<'a>(&'a self, _args: &'a Value, _ctx: &'a ToolContext) -> ToolFuture<'a> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok("executed".to_string())
            })
        }
    }

    #[test]
    fn repairs_dangling_tool_calls_after_cancellation() {
        let (base, project, audit_dir) = temp_base("repair-interrupted");
        let fake = FakeProvider::new([ChatResponse::text("unused")]);
        let mut agent = build_agent(
            Provider::Fake(fake),
            ToolRegistry::with_read_file().unwrap(),
            &project,
            &audit_dir,
            AgentSettings::default(),
            Redactor::default(),
        );
        agent.messages.push(ChatMessage::user("cancel me"));
        agent.messages.push(ChatMessage::assistant_with_tools(
            None,
            vec![
                ToolCall {
                    id: "call_1".to_string(),
                    r#type: "function".to_string(),
                    function: FunctionCall {
                        name: "read_file".to_string(),
                        arguments: "{\"path\":\"a.txt\"}".to_string(),
                    },
                },
                ToolCall {
                    id: "call_2".to_string(),
                    r#type: "function".to_string(),
                    function: FunctionCall {
                        name: "read_file".to_string(),
                        arguments: "{\"path\":\"b.txt\"}".to_string(),
                    },
                },
            ],
        ));
        agent.messages.push(ChatMessage::tool(
            "call_1",
            "Error: run interrupted by user.",
        ));

        agent.repair_interrupted_run().unwrap();
        let tool_messages: Vec<&ChatMessage> = agent
            .messages
            .iter()
            .filter(|message| message.role == "tool")
            .collect();
        assert_eq!(tool_messages.len(), 2);
        assert_eq!(tool_messages[1].tool_call_id.as_deref(), Some("call_2"));
        assert!(
            tool_messages[1]
                .content
                .as_deref()
                .unwrap()
                .contains("interrupted")
        );

        agent.repair_interrupted_run().unwrap();
        assert_eq!(
            agent
                .messages
                .iter()
                .filter(|message| message.role == "tool")
                .count(),
            2
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn reads_a_file_through_the_tool_loop() {
        let (base, project, audit_dir) = temp_base("read-loop");
        fs::write(project.join("hello.txt"), "hello from file\n").unwrap();
        let fake = FakeProvider::new([
            ChatResponse::tool_call("call_1", "read_file", json!({"path": "hello.txt"}))
                .with_usage(Usage {
                    prompt_tokens: 10,
                    completion_tokens: 5,
                    total_tokens: 15,
                }),
            ChatResponse::text("The file says hello from file.").with_usage(Usage {
                prompt_tokens: 20,
                completion_tokens: 8,
                total_tokens: 28,
            }),
        ]);
        let mut agent = build_agent(
            Provider::Fake(fake.clone()),
            ToolRegistry::with_read_file().unwrap(),
            &project,
            &audit_dir,
            AgentSettings::default(),
            Redactor::default(),
        );
        let ui = CaptureUi::new();
        let outcome = agent.run("read hello.txt", &ui, &DenyAll).await.unwrap();

        assert_eq!(outcome.stop_reason, StopReason::Completed);
        assert_eq!(outcome.turns, 2);
        assert_eq!(
            outcome.text.as_deref(),
            Some("The file says hello from file.")
        );
        assert_eq!(outcome.usage.prompt_tokens, 30);
        assert_eq!(outcome.usage.completion_tokens, 13);
        assert_eq!(outcome.usage.total_tokens, 43);
        assert_eq!(ui.texts.lock().unwrap().len(), 1);
        assert_eq!(ui.results.lock().unwrap().len(), 1);
        assert!(ui.results.lock().unwrap()[0].1);

        let requests = fake.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].tools[0].function.name, "read_file");
        assert_eq!(requests[1].messages.len(), 4);
        assert_eq!(requests[1].messages[2].role, "assistant");
        assert_eq!(
            requests[1].messages[2].tool_calls.as_ref().unwrap()[0].id,
            "call_1"
        );
        assert_eq!(requests[1].messages[3].role, "tool");
        assert_eq!(
            requests[1].messages[3].tool_call_id.as_deref(),
            Some("call_1")
        );
        let tool_result = requests[1].messages[3].content.as_deref().unwrap();
        assert!(tool_result.contains("hello from file"), "{tool_result}");

        let records = read_audit(&audit_dir);
        assert_eq!(records.len(), 3);
        assert_eq!(
            records
                .iter()
                .filter(|r| r["event"] == "model_call")
                .count(),
            2
        );
        let tool_record = records.iter().find(|r| r["event"] == "tool_call").unwrap();
        assert_eq!(tool_record["tool"], "read_file");
        assert_eq!(tool_record["decision"], "allowed");
        assert_eq!(tool_record["arguments"]["path"], "hello.txt");
        assert!(tool_record["tokens"].is_null());

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn stops_at_max_turns_after_running_last_tools() {
        let (base, project, audit_dir) = temp_base("max-turns");
        fs::write(project.join("a.txt"), "a").unwrap();
        fs::write(project.join("b.txt"), "b").unwrap();
        let fake = FakeProvider::new([
            ChatResponse::tool_call("c1", "read_file", json!({"path": "a.txt"})),
            ChatResponse::tool_call("c2", "read_file", json!({"path": "b.txt"})),
            ChatResponse::text("should not be requested"),
        ]);
        let mut agent = build_agent(
            Provider::Fake(fake.clone()),
            ToolRegistry::with_read_file().unwrap(),
            &project,
            &audit_dir,
            AgentSettings {
                max_turns: 2,
                max_tool_result_chars: 6_000,
                ..AgentSettings::default()
            },
            Redactor::default(),
        );
        let ui = CaptureUi::new();
        let outcome = agent.run("read both", &ui, &DenyAll).await.unwrap();

        assert_eq!(outcome.stop_reason, StopReason::MaxTurns);
        assert_eq!(outcome.turns, 2);
        assert_eq!(fake.requests().len(), 2);
        assert!(ui.notices.lock().unwrap()[0].contains("maximum of 2 turns"));
        let records = read_audit(&audit_dir);
        assert_eq!(
            records.iter().filter(|r| r["event"] == "tool_call").count(),
            2
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn stops_after_three_identical_calls_without_executing_the_third() {
        let (base, project, audit_dir) = temp_base("repeat-loop");
        fs::write(project.join("a.txt"), "a").unwrap();
        let fake = FakeProvider::new([
            ChatResponse::tool_call("c1", "read_file", json!({"path": "a.txt"})),
            ChatResponse::tool_call("c2", "read_file", json!({"path": "a.txt"})),
            ChatResponse::tool_call("c3", "read_file", json!({"path": "a.txt"})),
        ]);
        let mut agent = build_agent(
            Provider::Fake(fake.clone()),
            ToolRegistry::with_read_file().unwrap(),
            &project,
            &audit_dir,
            AgentSettings::default(),
            Redactor::default(),
        );
        let ui = CaptureUi::new();
        let outcome = agent.run("keep reading", &ui, &DenyAll).await.unwrap();

        assert_eq!(outcome.stop_reason, StopReason::RepeatedToolCall);
        assert_eq!(outcome.turns, 3);
        assert_eq!(fake.requests().len(), 3);
        assert_eq!(ui.results.lock().unwrap().len(), 2);
        assert!(ui.notices.lock().unwrap()[0].contains("three times"));

        let records = read_audit(&audit_dir);
        let decisions: Vec<&str> = records
            .iter()
            .filter(|r| r["event"] == "tool_call")
            .map(|r| r["decision"].as_str().unwrap())
            .collect();
        assert_eq!(decisions, vec!["allowed", "allowed", "blocked_loop"]);

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn denied_approval_is_returned_to_the_model() {
        let (base, project, audit_dir) = temp_base("deny");
        let calls = Arc::new(AtomicUsize::new(0));
        let fake = FakeProvider::new([
            ChatResponse::tool_call("c1", "counter", json!({})),
            ChatResponse::text("Understood, I will not run it."),
        ]);
        let registry = ToolRegistry::new(vec![Box::new(CounterTool {
            calls: calls.clone(),
        })])
        .unwrap();
        let mut agent = build_agent(
            Provider::Fake(fake.clone()),
            registry,
            &project,
            &audit_dir,
            AgentSettings::default(),
            Redactor::default(),
        );
        let approver = FixedApprover::new(false);
        let ui = CaptureUi::new();
        let outcome = agent.run("run counter", &ui, &approver).await.unwrap();

        assert_eq!(outcome.stop_reason, StopReason::Completed);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(approver.seen.lock().unwrap().len(), 1);
        let requests = fake.requests();
        let tool_result = requests[1].messages[3].content.as_deref().unwrap();
        assert!(tool_result.contains("denied"), "{tool_result}");
        let records = read_audit(&audit_dir);
        let tool_record = records.iter().find(|r| r["event"] == "tool_call").unwrap();
        assert_eq!(tool_record["decision"], "denied");

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn allowed_approval_executes_the_tool() {
        let (base, project, audit_dir) = temp_base("allow");
        let calls = Arc::new(AtomicUsize::new(0));
        let fake = FakeProvider::new([
            ChatResponse::tool_call("c1", "counter", json!({})),
            ChatResponse::text("done"),
        ]);
        let registry = ToolRegistry::new(vec![Box::new(CounterTool {
            calls: calls.clone(),
        })])
        .unwrap();
        let mut agent = build_agent(
            Provider::Fake(fake.clone()),
            registry,
            &project,
            &audit_dir,
            AgentSettings::default(),
            Redactor::default(),
        );
        let approver = FixedApprover::new(true);
        let outcome = agent
            .run("run counter", &SilentUi, &approver)
            .await
            .unwrap();
        assert_eq!(outcome.stop_reason, StopReason::Completed);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let requests = fake.requests();
        let tool_result = requests[1].messages[3].content.as_deref().unwrap();
        assert_eq!(tool_result, "executed");
        let records = read_audit(&audit_dir);
        let tool_record = records.iter().find(|r| r["event"] == "tool_call").unwrap();
        assert_eq!(tool_record["decision"], "allowed");
        assert_eq!(tool_record["result"], "executed");
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn unknown_tools_and_bad_arguments_go_back_as_text() {
        let (base, project, audit_dir) = temp_base("errors");
        fs::write(project.join("a.txt"), "a").unwrap();
        let mut bad_arguments =
            ChatResponse::tool_call("c2", "read_file", json!({"path": "a.txt"}));
        bad_arguments.tool_calls[0].function.arguments = "{not json".to_string();
        let fake = FakeProvider::new([
            ChatResponse::tool_call("c1", "missing_tool", json!({})),
            bad_arguments,
            ChatResponse::text("ok"),
        ]);
        let mut agent = build_agent(
            Provider::Fake(fake.clone()),
            ToolRegistry::with_read_file().unwrap(),
            &project,
            &audit_dir,
            AgentSettings::default(),
            Redactor::default(),
        );
        let outcome = agent.run("do things", &SilentUi, &DenyAll).await.unwrap();
        assert_eq!(outcome.stop_reason, StopReason::Completed);
        assert_eq!(outcome.turns, 3);

        let requests = fake.requests();
        let unknown_result = requests[1].messages[3].content.as_deref().unwrap();
        assert!(unknown_result.contains("unknown tool"), "{unknown_result}");
        let invalid_result = requests[2]
            .messages
            .last()
            .unwrap()
            .content
            .as_deref()
            .unwrap();
        assert!(
            invalid_result.contains("invalid arguments"),
            "{invalid_result}"
        );

        let records = read_audit(&audit_dir);
        let decisions: Vec<&str> = records
            .iter()
            .filter(|r| r["event"] == "tool_call")
            .map(|r| r["decision"].as_str().unwrap())
            .collect();
        assert_eq!(decisions, vec!["error", "error"]);
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn provider_errors_are_redacted_and_audited() {
        let (base, project, audit_dir) = temp_base("provider-error");
        let secret = "sk-or-v1-supersecret-123456";
        let fake = FakeProvider::from_results(vec![Err(format!("upstream failed with {secret}"))]);
        let mut agent = build_agent(
            Provider::Fake(fake),
            ToolRegistry::with_read_file().unwrap(),
            &project,
            &audit_dir,
            AgentSettings::default(),
            Redactor::new([secret]),
        );
        let error = agent
            .run("hello", &SilentUi, &DenyAll)
            .await
            .unwrap_err()
            .to_string();
        assert!(!error.contains(secret), "{error}");
        assert!(error.contains("[REDACTED]"), "{error}");
        let raw_audit: String = fs::read_dir(&audit_dir)
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        assert!(!raw_audit.contains(secret), "{raw_audit}");
        assert!(raw_audit.contains("model_error"));
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn large_tool_results_are_clipped_before_the_next_request() {
        let (base, project, audit_dir) = temp_base("clip");
        let content = "x".repeat(20_000);
        fs::write(project.join("big.txt"), &content).unwrap();
        let fake = FakeProvider::new([
            ChatResponse::tool_call("c1", "read_file", json!({"path": "big.txt"})),
            ChatResponse::text("done"),
        ]);
        let settings = AgentSettings {
            max_tool_result_chars: 400,
            ..AgentSettings::default()
        };
        let mut agent = build_agent(
            Provider::Fake(fake.clone()),
            ToolRegistry::with_read_file().unwrap(),
            &project,
            &audit_dir,
            settings,
            Redactor::default(),
        );
        agent.run("read big", &SilentUi, &DenyAll).await.unwrap();
        let requests = fake.requests();
        let tool_result = requests[1].messages[3].content.as_deref().unwrap();
        assert!(tool_result.contains("output clipped"), "{tool_result}");
        assert!(
            tool_result.chars().count() <= 420,
            "{}",
            tool_result.chars().count()
        );
        let _ = base;
    }

    #[tokio::test]
    async fn streaming_provider_uses_delta_and_end_hooks() {
        let (base, project, audit_dir) = temp_base("streaming");
        let fake = FakeProvider::new([ChatResponse::text("Hello **world**")]).with_streaming();
        let mut agent = build_agent(
            Provider::Fake(fake),
            ToolRegistry::with_builtin_tools(Redactor::default()).unwrap(),
            &project,
            &audit_dir,
            AgentSettings::default(),
            Redactor::default(),
        );
        let ui = CaptureUi::new();
        let outcome = agent.run("say hello", &ui, &DenyAll).await.unwrap();

        assert_eq!(outcome.text.as_deref(), Some("Hello **world**"));
        assert!(ui.texts.lock().unwrap().is_empty());
        assert_eq!(ui.deltas.lock().unwrap().concat(), "Hello **world**");
        assert_eq!(ui.ends.load(Ordering::SeqCst), 1);
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn update_plan_tool_updates_ui_and_audit_plan_step() {
        let (base, project, audit_dir) = temp_base("plan-flow");
        let fake = FakeProvider::new([
            ChatResponse::tool_call(
                "c1",
                "update_plan",
                json!({
                    "plan": [
                        {"step": "Inspect", "status": "in_progress"},
                        {"step": "Answer", "status": "pending"}
                    ]
                }),
            ),
            ChatResponse::tool_call(
                "c2",
                "update_plan",
                json!({
                    "plan": [
                        {"step": "Inspect", "status": "completed"},
                        {"step": "Answer", "status": "completed"}
                    ]
                }),
            ),
            ChatResponse::text("done"),
        ]);
        let mut agent = build_agent(
            Provider::Fake(fake),
            ToolRegistry::with_builtin_tools(Redactor::default()).unwrap(),
            &project,
            &audit_dir,
            AgentSettings::default(),
            Redactor::default(),
        );
        let ui = CaptureUi::new();
        let outcome = agent.run("plan then finish", &ui, &DenyAll).await.unwrap();

        assert_eq!(outcome.stop_reason, StopReason::Completed);
        let plan = agent.plan().unwrap();
        let snapshot = plan::snapshot(&plan);
        assert_eq!(snapshot.completed_steps(), 2);
        assert_eq!(ui.plans.lock().unwrap().len(), 2);
        assert_eq!(ui.plans.lock().unwrap()[0].active_step_number(), Some(1));

        let records = read_audit(&audit_dir);
        let model_calls: Vec<&Value> = records
            .iter()
            .filter(|record| record["event"] == "model_call")
            .collect();
        assert_eq!(model_calls.len(), 3);
        assert!(model_calls[0]["plan_step"].is_null());
        assert_eq!(model_calls[1]["plan_step"], 1);
        assert!(model_calls[2]["plan_step"].is_null());
        let tool_calls: Vec<&Value> = records
            .iter()
            .filter(|record| record["event"] == "tool_call")
            .collect();
        assert_eq!(tool_calls.len(), 2);
        assert_eq!(tool_calls[0]["tool"], "update_plan");
        assert_eq!(tool_calls[0]["plan_step"], 1);
        assert!(tool_calls[1]["plan_step"].is_null());
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn loads_project_memory_into_system_prompt() {
        let (base, project, audit_dir) = temp_base("memory-load");
        fs::create_dir_all(project.join(".harness")).unwrap();
        fs::write(project.join(".harness/memory.md"), "Use tabs for Rust.\n").unwrap();
        let fake = FakeProvider::new([ChatResponse::text("ok")]);
        let mut agent = build_agent(
            Provider::Fake(fake.clone()),
            ToolRegistry::with_builtin_tools(Redactor::default()).unwrap(),
            &project,
            &audit_dir,
            AgentSettings::default(),
            Redactor::default(),
        );
        agent.run("hello", &SilentUi, &DenyAll).await.unwrap();
        let requests = fake.requests();
        let system = requests[0].messages[0].content.as_deref().unwrap();
        assert!(system.contains("## Loaded project memory"), "{system}");
        assert!(system.contains("Use tabs for Rust."), "{system}");
        assert!(agent.memory_display().contains("Use tabs for Rust."));
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn remember_tool_persists_and_refreshes_memory_prompt() {
        let (base, project, audit_dir) = temp_base("memory-remember");
        let secret = "sk-or-v1-memory-secret-123456";
        let fake = FakeProvider::new([
            ChatResponse::tool_call(
                "c1",
                "remember",
                json!({"content": format!("Use tabs for Rust; token {secret}")}),
            ),
            ChatResponse::text("Remembered."),
        ]);
        let redactor = Redactor::new([secret]);
        let mut agent = build_agent(
            Provider::Fake(fake.clone()),
            ToolRegistry::with_builtin_tools(redactor.clone()).unwrap(),
            &project,
            &audit_dir,
            AgentSettings::default(),
            redactor,
        );
        let ui = CaptureUi::new();
        let approver = FixedApprover::new(true);
        let outcome = agent.run("remember this", &ui, &approver).await.unwrap();
        assert_eq!(outcome.stop_reason, StopReason::Completed);

        let saved = fs::read_to_string(project.join(".harness/memory.md")).unwrap();
        assert!(saved.contains("Use tabs for Rust"), "{saved}");
        assert!(!saved.contains(secret), "{saved}");
        assert!(saved.contains("[REDACTED]"), "{saved}");
        assert!(agent.memory_display().contains("Use tabs for Rust"));
        assert!(!agent.memory_display().contains(secret));
        assert!(
            ui.results.lock().unwrap()[0]
                .2
                .contains("Saved to project memory")
        );

        let requests = fake.requests();
        assert!(
            !requests[0].messages[0]
                .content
                .as_deref()
                .unwrap()
                .contains("Use tabs for Rust")
        );
        let refreshed = requests[1].messages[0].content.as_deref().unwrap();
        assert!(refreshed.contains("Use tabs for Rust"), "{refreshed}");
        assert!(!refreshed.contains(secret), "{refreshed}");

        let records = read_audit(&audit_dir);
        let tool_record = records.iter().find(|r| r["event"] == "tool_call").unwrap();
        assert_eq!(tool_record["tool"], "remember");
        assert_eq!(tool_record["decision"], "allowed");
        assert!(!tool_record.to_string().contains(secret));
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn persists_redacted_session_and_resumes_history() {
        let (base, project, audit_dir) = temp_base("session-resume");
        let secret = "sk-or-v1-session-secret-123456";
        let redactor = Redactor::new([secret]);
        let first = FakeProvider::new([ChatResponse::text(format!("hello {secret}"))]);
        let mut agent = build_agent(
            Provider::Fake(first),
            ToolRegistry::with_builtin_tools(redactor.clone()).unwrap(),
            &project,
            &audit_dir,
            AgentSettings::default(),
            redactor.clone(),
        );
        agent
            .run(&format!("remember {secret}"), &SilentUi, &DenyAll)
            .await
            .unwrap();

        let session_path = base.join("sessions/session-test.jsonl");
        assert!(session_path.exists());
        let saved = fs::read_to_string(&session_path).unwrap();
        assert!(!saved.contains(secret), "{saved}");
        assert!(saved.contains("[REDACTED]"), "{saved}");

        let second = FakeProvider::new([ChatResponse::text("resumed")]);
        let mut resumed = build_agent(
            Provider::Fake(second.clone()),
            ToolRegistry::with_builtin_tools(redactor.clone()).unwrap(),
            &project,
            &audit_dir,
            AgentSettings::default(),
            redactor,
        );
        resumed.run("continue", &SilentUi, &DenyAll).await.unwrap();
        let requests = second.requests();
        let messages = &requests[0].messages;
        assert_eq!(messages[0].role, "system");
        assert!(messages.iter().any(|message| message.role == "assistant"
            && message.content.as_deref() == Some("hello [REDACTED]")));
        let _ = fs::remove_dir_all(&base);
    }
}
