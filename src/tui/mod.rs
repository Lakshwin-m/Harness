mod app;
mod input;
mod markdown;
mod theme;

use std::io;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste, Event};
use crossterm::execute;
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::agent::{Agent, AgentSettings, AgentUi, ApprovalRequest, Approver};
use crate::audit::AuditLog;
use crate::config::{Config, Keys};
use crate::memory::ProjectMemory;
use crate::plan::Plan;
use crate::provider::{Provider, RetryPolicy};
use crate::redact::Redactor;
use crate::tools::{ToolContext, ToolRegistry};

use app::{App, ApprovalResponse, InitialInfo, SessionStats, TuiEvent, UiAction};

pub struct TuiLaunch {
    pub config: Config,
    pub keys: Keys,
    pub redactor: Redactor,
    pub audit: AuditLog,
    pub context: ToolContext,
    pub memory: ProjectMemory,
    pub tools: ToolRegistry,
    pub provider: String,
    pub settings: AgentSettings,
    pub session_id: String,
    pub color: bool,
    pub version: &'static str,
    pub tool_names: String,
}

enum WorkerCommand {
    Submit(String),
    Command(String),
    Cancel,
    Quit,
}

pub fn run(launch: TuiLaunch) -> Result<()> {
    let initial = InitialInfo {
        version: launch.version,
        project_root: launch.context.project_root().to_path_buf(),
        model: launch
            .config
            .provider(&launch.provider)
            .map(|provider| provider.model.clone())
            .unwrap_or_default(),
        provider: launch.provider.clone(),
        tools: launch.tool_names.clone(),
        session_id: launch.session_id.clone(),
        color: launch.color,
    };

    let (ui_tx, mut ui_rx) = unbounded_channel::<TuiEvent>();
    let (cmd_tx, cmd_rx) = unbounded_channel::<WorkerCommand>();

    let mut terminal = ratatui::try_init().context("failed to initialize the terminal UI")?;
    if let Err(error) = execute!(io::stdout(), EnableBracketedPaste) {
        let _ = ratatui::try_restore();
        return Err(error).context("failed to enable bracketed paste");
    }

    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableBracketedPaste);
        let _ = ratatui::try_restore();
        previous_hook(info);
    }));

    if let Err(error) = std::thread::Builder::new()
        .name("harness-worker".to_string())
        .spawn(move || worker_main(launch, cmd_rx, ui_tx))
    {
        let _ = execute!(io::stdout(), DisableBracketedPaste);
        let _ = ratatui::try_restore();
        return Err(error).context("failed to start the agent worker");
    }

    let mut app = App::new(initial);
    let mut loop_error: Option<anyhow::Error> = None;

    loop {
        while let Ok(event) = ui_rx.try_recv() {
            app.on_event(event);
        }
        if app.should_quit() {
            break;
        }
        if let Err(error) = terminal.draw(|frame| app.draw(frame)) {
            loop_error = Some(error.into());
            break;
        }

        let timeout = if app.is_busy() {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(200)
        };
        match event::poll(timeout) {
            Ok(true) => match event::read() {
                Ok(Event::Key(key)) => match app.handle_key(key) {
                    UiAction::None => {}
                    UiAction::Quit => break,
                    UiAction::Prompt(text) => {
                        if cmd_tx.send(WorkerCommand::Submit(text)).is_err() {
                            app.on_event(TuiEvent::Fatal(
                                "the agent worker stopped unexpectedly".to_string(),
                            ));
                        }
                    }
                    UiAction::Command(line) => {
                        if cmd_tx.send(WorkerCommand::Command(line)).is_err() {
                            app.on_event(TuiEvent::Fatal(
                                "the agent worker stopped unexpectedly".to_string(),
                            ));
                        }
                    }
                    UiAction::Cancel => {
                        if cmd_tx.send(WorkerCommand::Cancel).is_err() {
                            app.on_event(TuiEvent::Fatal(
                                "the agent worker stopped unexpectedly".to_string(),
                            ));
                        }
                    }
                },
                Ok(Event::Paste(text)) => app.handle_paste(&text),
                Ok(Event::Resize(_, _)) => {}
                Ok(_) => {}
                Err(error) => {
                    loop_error = Some(error.into());
                    break;
                }
            },
            Ok(false) => app.tick(),
            Err(error) => {
                loop_error = Some(error.into());
                break;
            }
        }
    }

    let _ = execute!(io::stdout(), DisableBracketedPaste);
    let _ = ratatui::try_restore();
    let _ = cmd_tx.send(WorkerCommand::Quit);
    drop(cmd_tx);

    if let Some(error) = loop_error {
        return Err(error).context("terminal event loop failed");
    }
    if let Some(message) = app.fatal_error() {
        bail!("{message}");
    }
    Ok(())
}

fn worker_main(
    launch: TuiLaunch,
    mut commands: UnboundedReceiver<WorkerCommand>,
    tx: UnboundedSender<TuiEvent>,
) {
    let redactor = launch.redactor.clone();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = tx.send(TuiEvent::Fatal(
                redactor.redact(&format!("failed to start the worker runtime: {error}")),
            ));
            return;
        }
    };
    let result = runtime.block_on(worker_loop(launch, &mut commands, &tx));
    if let Err(error) = result {
        let _ = tx.send(TuiEvent::Fatal(redactor.redact(&format!("{error:#}"))));
    }
}

async fn worker_loop(
    launch: TuiLaunch,
    commands: &mut UnboundedReceiver<WorkerCommand>,
    tx: &UnboundedSender<TuiEvent>,
) -> Result<()> {
    let TuiLaunch {
        config,
        keys,
        redactor,
        audit,
        context,
        memory,
        tools,
        provider: selected,
        settings,
        session_id,
        ..
    } = launch;

    let provider = build_provider(&selected, &config, &keys)?;
    provider
        .validate()
        .await
        .with_context(|| format!("model validation failed for provider '{selected}'"))?;
    let provider_name = provider.name().to_string();
    let model = provider.model().to_string();
    let tool_names = tools.names().join(", ");
    let mut agent = Agent::new(
        provider,
        tools,
        audit.clone(),
        redactor.clone(),
        context,
        memory,
        settings,
        &session_id,
    );

    let _ = tx.send(TuiEvent::Ready {
        provider: provider_name,
        model,
        tools: tool_names,
        session_id,
    });

    let ui = TuiUi {
        tx: tx.clone(),
        redactor: redactor.clone(),
    };
    let approver = TuiApprover {
        tx: tx.clone(),
        redactor: redactor.clone(),
        allowed: std::sync::Mutex::new(Vec::new()),
    };

    loop {
        let Some(command) = commands.recv().await else {
            break;
        };
        match command {
            WorkerCommand::Quit => break,
            WorkerCommand::Cancel => continue,
            WorkerCommand::Submit(input) => {
                let mut quit_after = false;
                let outcome = {
                    let run = agent.run(&input, &ui, &approver);
                    tokio::pin!(run);
                    loop {
                        tokio::select! {
                            result = &mut run => break Some(result),
                            command = commands.recv() => match command {
                                Some(WorkerCommand::Cancel) => break None,
                                Some(WorkerCommand::Quit) | None => {
                                    quit_after = true;
                                    break None;
                                }
                                Some(WorkerCommand::Submit(_)) | Some(WorkerCommand::Command(_)) => continue,
                            }
                        }
                    }
                };
                if outcome.is_none() {
                    if let Err(error) = agent.repair_interrupted_run() {
                        let message = redactor.redact(&format!("{error:#}"));
                        let _ = tx.send(TuiEvent::Error(message));
                    }
                    let _ = tx.send(TuiEvent::Error(redactor.redact("Run interrupted by user.")));
                } else if let Some(Err(error)) = outcome {
                    let message = redactor.redact(&format!("{error:#}"));
                    let _ = tx.send(TuiEvent::Error(message));
                }
                send_stats(&agent, tx);
                let _ = tx.send(TuiEvent::Idle);
                if quit_after {
                    break;
                }
            }
            WorkerCommand::Command(line) => {
                if let Err(error) =
                    handle_worker_command(&line, &mut agent, &config, &keys, &audit, &redactor, tx)
                        .await
                {
                    let message = redactor.redact(&format!("{error:#}"));
                    let _ = tx.send(TuiEvent::Error(message));
                }
                send_stats(&agent, tx);
                let _ = tx.send(TuiEvent::Idle);
            }
        }
    }
    Ok(())
}

fn build_provider(name: &str, config: &Config, keys: &Keys) -> Result<Provider> {
    let provider_config = config.provider(name)?;
    let api_key = keys.key_for(provider_config)?;
    Provider::http(name, provider_config, api_key, RetryPolicy::default())
}

fn send_stats(agent: &Agent, tx: &UnboundedSender<TuiEvent>) {
    let stats = agent.provider().stats();
    let _ = tx.send(TuiEvent::Stats(SessionStats {
        requests: stats.requests,
        total_tokens: stats.total_tokens,
    }));
}

async fn handle_worker_command(
    line: &str,
    agent: &mut Agent,
    config: &Config,
    keys: &Keys,
    audit: &AuditLog,
    redactor: &Redactor,
    tx: &UnboundedSender<TuiEvent>,
) -> Result<()> {
    let mut parts = line.split_whitespace();
    let command = parts.next().unwrap_or_default();
    let args: Vec<&str> = parts.collect();
    match command {
        "/provider" => {
            if args.len() > 1 {
                bail!("usage: /provider [name]");
            }
            if let Some(name) = args.first() {
                let provider = build_provider(name, config, keys)?;
                provider
                    .validate()
                    .await
                    .with_context(|| format!("model validation failed for provider '{name}'"))?;
                let provider_name = provider.name().to_string();
                let model = provider.model().to_string();
                agent.set_provider(provider);
                let _ = tx.send(TuiEvent::ProviderChanged {
                    provider: provider_name.clone(),
                    model: model.clone(),
                });
                let _ = tx.send(TuiEvent::Info(format!(
                    "Switched to provider '{provider_name}' ({model})."
                )));
                return Ok(());
            }

            let current = agent.provider();
            let mut text = String::from("Providers (current marked *):\n");
            for (name, provider_config) in &config.providers {
                let marker = if name == current.name() { "*" } else { " " };
                let state = if provider_config.enabled {
                    "enabled"
                } else {
                    "disabled"
                };
                let model = if provider_config.model.is_empty() {
                    "(empty)"
                } else {
                    provider_config.model.as_str()
                };
                text.push_str(&format!(
                    " {marker} {name:<12} {state:<8} model={model} key_env={}\n",
                    provider_config.key_env
                ));
            }
            let stats = current.stats();
            text.push_str(&format!(
                "Current: {} ({}) | requests={} retries={} tokens prompt={} completion={} total={}",
                current.name(),
                current.model(),
                stats.requests,
                stats.retries,
                stats.prompt_tokens,
                stats.completion_tokens,
                stats.total_tokens
            ));
            let _ = tx.send(TuiEvent::Info(text));
        }
        "/audit" => {
            if !args.is_empty() {
                bail!("usage: /audit");
            }
            let mut text = format!("Audit log: {}", audit.today_path().display());
            let lines = audit.recent_lines(10)?;
            if lines.is_empty() {
                text.push_str("\n  (no entries today)");
            } else {
                for line in lines {
                    text.push_str("\n  ");
                    text.push_str(&clip_chars(&line, 1_200));
                }
            }
            let _ = tx.send(TuiEvent::Info(text));
        }
        "/memory" => {
            let _ = tx.send(TuiEvent::Info(agent.memory_display()));
        }
        "/diff" => {
            if !args.is_empty() {
                bail!("usage: /diff");
            }
            let mut changes = crate::changes::collect(agent.project_root());
            changes.summary = redactor.redact(&changes.summary);
            changes.diff = redactor.redact(&changes.diff);
            changes.notice = changes.notice.map(|note| redactor.redact(&note));
            let _ = tx.send(TuiEvent::Changes(changes));
        }
        "/browser" => {
            if args == ["show"] {
                let _ = tx.send(TuiEvent::Info(agent.browser_display()));
            } else {
                bail!("usage: /browser show");
            }
        }
        other => bail!("Unknown command '{other}'. Type /help for commands."),
    }
    Ok(())
}

struct TuiUi {
    tx: UnboundedSender<TuiEvent>,
    redactor: Redactor,
}

impl AgentUi for TuiUi {
    fn assistant_text(&self, text: &str) {
        let _ = self.tx.send(TuiEvent::AssistantText(text.to_string()));
    }

    fn assistant_delta(&self, delta: &str) {
        if !delta.is_empty() {
            let _ = self.tx.send(TuiEvent::AssistantDelta(delta.to_string()));
        }
    }

    fn assistant_end(&self) {
        let _ = self.tx.send(TuiEvent::AssistantEnd);
    }

    fn plan_updated(&self, plan: &Plan) {
        let _ = self.tx.send(TuiEvent::PlanUpdated(plan.clone()));
    }

    fn tool_call(&self, name: &str, arguments: &Value) {
        let compact = serde_json::to_string(arguments).unwrap_or_else(|_| arguments.to_string());
        let compact = clip_chars(&self.redactor.redact(&compact), 240);
        let _ = self.tx.send(TuiEvent::ToolCall {
            name: name.to_string(),
            arguments: compact,
        });
    }

    fn tool_result(&self, name: &str, ok: bool, text: &str) {
        let _ = self.tx.send(TuiEvent::ToolResult {
            name: name.to_string(),
            ok,
            text: text.to_string(),
        });
    }

    fn edit_diff(&self, diff: &str) {
        let _ = self.tx.send(TuiEvent::Edit(self.redactor.redact(diff)));
    }

    fn notice(&self, message: &str) {
        let _ = self
            .tx
            .send(TuiEvent::Notice(self.redactor.redact(message)));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ApprovalRule {
    CommandPrefix { tool: String, prefix: String },
    ExactArguments { tool: String, arguments: String },
}

struct TuiApprover {
    tx: UnboundedSender<TuiEvent>,
    redactor: Redactor,
    allowed: std::sync::Mutex<Vec<ApprovalRule>>,
}

impl TuiApprover {
    fn is_allowed(&self, request: &ApprovalRequest) -> bool {
        let Ok(rules) = self.allowed.lock() else {
            return false;
        };
        rules
            .iter()
            .any(|rule| rule_matches(rule, &request.tool, &request.arguments))
    }

    fn allow_rule(&self, request: &ApprovalRequest) {
        let rule = rule_for_request(request);
        if let Ok(mut rules) = self.allowed.lock()
            && !rules.contains(&rule)
        {
            rules.push(rule);
        }
    }
}

impl Approver for TuiApprover {
    fn approve(&self, request: &ApprovalRequest) -> bool {
        if self.is_allowed(request) {
            return true;
        }
        let (respond, answer) = std::sync::mpsc::channel();
        let tool = self.redactor.redact(&request.tool);
        let reason = self.redactor.redact(&request.reason);
        let preview = self.redactor.redact(&request.preview);
        let command = request
            .arguments
            .get("command")
            .and_then(Value::as_str)
            .map(|command| self.redactor.redact(command.trim()));
        let scope_label = approval_scope_label(&self.redactor, request);
        if self
            .tx
            .send(TuiEvent::Approval {
                tool,
                reason,
                command,
                preview,
                scope_label,
                respond,
            })
            .is_err()
        {
            return false;
        }
        match answer.recv().unwrap_or(ApprovalResponse::Deny) {
            ApprovalResponse::AllowOnce => true,
            ApprovalResponse::AllowAlways => {
                self.allow_rule(request);
                true
            }
            ApprovalResponse::Deny => false,
        }
    }
}

fn approval_command(arguments: &Value) -> Option<&str> {
    arguments
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|command| !command.is_empty())
}

fn canonical_arguments(arguments: &Value) -> String {
    serde_json::to_string(arguments).unwrap_or_else(|_| arguments.to_string())
}

fn rule_for_request(request: &ApprovalRequest) -> ApprovalRule {
    if let Some(command) = approval_command(&request.arguments) {
        ApprovalRule::CommandPrefix {
            tool: request.tool.clone(),
            prefix: command.to_string(),
        }
    } else {
        ApprovalRule::ExactArguments {
            tool: request.tool.clone(),
            arguments: canonical_arguments(&request.arguments),
        }
    }
}

fn rule_matches(rule: &ApprovalRule, tool: &str, arguments: &Value) -> bool {
    match rule {
        ApprovalRule::CommandPrefix {
            tool: rule_tool,
            prefix,
        } => {
            rule_tool == tool
                && approval_command(arguments)
                    .is_some_and(|command| command.starts_with(prefix.as_str()))
        }
        ApprovalRule::ExactArguments {
            tool: rule_tool,
            arguments: rule_arguments,
        } => rule_tool == tool && &canonical_arguments(arguments) == rule_arguments,
    }
}

fn approval_scope_label(redactor: &Redactor, request: &ApprovalRequest) -> String {
    if let Some(command) = approval_command(&request.arguments) {
        format!(
            "commands that start with `{}`",
            redactor.redact(&clip_chars(command, 120))
        )
    } else {
        format!(
            "`{}` calls with these arguments",
            redactor.redact(&request.tool)
        )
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
    use serde_json::json;

    fn request(tool: &str, arguments: Value) -> ApprovalRequest {
        ApprovalRequest {
            tool: tool.to_string(),
            arguments,
            preview: String::new(),
            reason: String::new(),
        }
    }

    #[test]
    fn approval_rules_match_command_prefixes_and_exact_arguments() {
        let rule = rule_for_request(&request("shell", json!({"command": "ls C:\\\\Users"})));
        assert!(rule_matches(
            &rule,
            "shell",
            &json!({"command": "ls C:\\\\Users\\\\Lakshwin"})
        ));
        assert!(!rule_matches(
            &rule,
            "shell",
            &json!({"command": "ls /tmp"})
        ));
        assert!(!rule_matches(
            &rule,
            "remember",
            &json!({"command": "ls C:\\\\Users"})
        ));

        let exact = rule_for_request(&request("remember", json!({"content": "x"})));
        assert!(rule_matches(&exact, "remember", &json!({"content": "x"})));
        assert!(!rule_matches(&exact, "remember", &json!({"content": "y"})));
    }
}
