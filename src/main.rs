use std::io::{self, IsTerminal, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use clap::Parser;
use serde_json::Value;

use harness::agent::{Agent, AgentSettings, AgentUi, ApprovalRequest, Approver};
use harness::audit::AuditLog;
use harness::config::{AppPaths, Config, Keys};
use harness::provider::{Provider, RetryPolicy};
use harness::redact::Redactor;
use harness::tools::{ToolContext, ToolRegistry};

#[derive(Debug, Parser)]
#[command(
    name = "harness",
    version,
    about = "A terminal coding agent with approvals and an audit log"
)]
struct Cli {
    /// Provider to use for this session (must be enabled in the user config)
    #[arg(long)]
    provider: Option<String>,
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let cli = Cli::parse();
    let paths = AppPaths::discover()?;
    let config = Config::load(&paths)?;
    let keys = Keys::load(&paths)?;
    let redactor = Redactor::new(keys.secret_values(&config));
    let session_id = new_session_id();

    paths.ensure_state_dirs()?;
    let audit = AuditLog::new(paths.audit_dir.clone(), &session_id, redactor.clone())?;
    let audit_view = audit.clone();

    let project_root = std::env::current_dir()
        .context("failed to determine the current directory")?
        .canonicalize()
        .context("failed to resolve the current directory")?;
    let context = ToolContext::new(project_root.clone())?;
    let tools = ToolRegistry::with_read_file()?;
    let tool_names = tools.names().join(", ");

    let selected = cli
        .provider
        .unwrap_or_else(|| config.default_provider.clone());
    let provider = build_provider(&selected, &config, &keys)?;
    provider
        .validate()
        .await
        .with_context(|| format!("model validation failed for provider '{selected}'"))?;

    let settings = AgentSettings {
        max_turns: config.max_turns,
        input_token_budget: config.input_token_budget,
        ..AgentSettings::default()
    };
    let mut agent = Agent::new(
        provider,
        tools,
        audit,
        redactor.clone(),
        context,
        settings,
        &session_id,
    );

    println!(
        "harness {}  |  project: {}",
        env!("CARGO_PKG_VERSION"),
        project_root.display()
    );
    println!(
        "provider: {} ({})  |  tools: {}",
        agent.provider().name(),
        agent.provider().model(),
        tool_names
    );
    println!(
        "limits: {} turns, {} input tokens  |  session: {}",
        agent.settings().max_turns,
        agent.settings().input_token_budget,
        session_id
    );
    println!("Type /help for commands, /quit to exit.\n");

    let approver = CliApprover;
    let ui = ConsoleUi;

    loop {
        print!("harness> ");
        io::stdout().flush().context("failed to flush prompt")?;
        let Some(line) = read_stdin_line()? else {
            println!();
            break;
        };
        let input = line.trim();
        if input.is_empty() {
            continue;
        }

        if input.starts_with('/') {
            match handle_command(input, &mut agent, &config, &keys, &audit_view).await {
                Ok(CommandAction::Continue) => {}
                Ok(CommandAction::Quit) => break,
                Err(error) => {
                    println!("Error: {}", redactor.redact(&format!("{error:#}")));
                }
            }
            continue;
        }

        match agent.run(input, &ui, &approver).await {
            Ok(_outcome) => {}
            Err(error) => {
                println!("Error: {}", redactor.redact(&format!("{error:#}")));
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

enum CommandAction {
    Continue,
    Quit,
}

async fn handle_command(
    line: &str,
    agent: &mut Agent,
    config: &Config,
    keys: &Keys,
    audit: &AuditLog,
) -> Result<CommandAction> {
    let mut parts = line.split_whitespace();
    let command = parts.next().unwrap_or_default();
    let args: Vec<&str> = parts.collect();

    match command {
        "/quit" | "/exit" => {
            if !args.is_empty() {
                bail!("usage: /quit");
            }
            Ok(CommandAction::Quit)
        }
        "/help" => {
            print_help();
            Ok(CommandAction::Continue)
        }
        "/provider" => {
            handle_provider_command(&args, agent, config, keys).await?;
            Ok(CommandAction::Continue)
        }
        "/audit" => {
            if !args.is_empty() {
                bail!("usage: /audit");
            }
            println!("Audit log: {}", audit.today_path().display());
            let lines = audit.recent_lines(10)?;
            if lines.is_empty() {
                println!("  (no entries today)");
            } else {
                for line in lines {
                    println!("  {}", truncate_chars(&line, 1_200));
                }
            }
            Ok(CommandAction::Continue)
        }
        "/plan" => {
            println!("No active plan. Plan support is added in M2.");
            Ok(CommandAction::Continue)
        }
        "/memory" => {
            println!("Memory is not loaded yet; project memory support is added in M4.");
            Ok(CommandAction::Continue)
        }
        "/browser" => {
            if args == ["show"] {
                println!("Browser dashboard support is added in M5.");
            } else if args.is_empty() {
                println!("Usage: /browser show (browser support is added in M5).");
            } else {
                bail!("usage: /browser show");
            }
            Ok(CommandAction::Continue)
        }
        other => {
            println!("Unknown command '{other}'. Type /help for commands.");
            Ok(CommandAction::Continue)
        }
    }
}

async fn handle_provider_command(
    args: &[&str],
    agent: &mut Agent,
    config: &Config,
    keys: &Keys,
) -> Result<()> {
    if args.len() > 1 {
        bail!("usage: /provider [name]");
    }
    if let Some(name) = args.first() {
        let provider = build_provider(name, config, keys)?;
        provider
            .validate()
            .await
            .with_context(|| format!("model validation failed for provider '{name}'"))?;
        println!(
            "Switched to provider '{}' ({}).",
            provider.name(),
            provider.model()
        );
        agent.set_provider(provider);
        return Ok(());
    }

    let current = agent.provider();
    println!("Providers (current marked *):");
    for (name, provider) in &config.providers {
        let marker = if name == current.name() { "*" } else { " " };
        let state = if provider.enabled {
            "enabled"
        } else {
            "disabled"
        };
        println!(
            " {marker} {name:<12} {state:<8} model={} key_env={}",
            if provider.model.is_empty() {
                "(empty)"
            } else {
                &provider.model
            },
            provider.key_env
        );
    }
    let stats = current.stats();
    println!(
        "Current: {} ({}) | requests={} retries={} tokens prompt={} completion={} total={}",
        current.name(),
        current.model(),
        stats.requests,
        stats.retries,
        stats.prompt_tokens,
        stats.completion_tokens,
        stats.total_tokens
    );
    Ok(())
}

fn print_help() {
    println!("/help               show this help");
    println!("/plan               show the active plan (M2)");
    println!("/audit              show today's audit log path and recent entries");
    println!("/memory             show loaded project memory (M4)");
    println!("/provider [name]    show providers or switch provider for this session");
    println!("/browser show       open the browser dashboard (M5)");
    println!("/quit               exit");
}

struct CliApprover;

impl Approver for CliApprover {
    fn approve(&self, request: &ApprovalRequest) -> bool {
        println!("\nApproval required: {}", request.tool);
        println!("{}", request.preview);
        if !io::stdin().is_terminal() {
            println!("Non-interactive input; approval denied by default.");
            return false;
        }
        print!("Allow? [y/N] ");
        let _ = io::stdout().flush();
        match read_stdin_line() {
            Ok(Some(answer)) => matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes"),
            _ => false,
        }
    }
}

struct ConsoleUi;

impl AgentUi for ConsoleUi {
    fn assistant_text(&self, text: &str) {
        println!("\n{text}");
    }

    fn tool_call(&self, name: &str, arguments: &Value) {
        let compact = serde_json::to_string(arguments).unwrap_or_else(|_| arguments.to_string());
        println!("[tool] {name} {}", truncate_chars(&compact, 240));
    }

    fn tool_result(&self, name: &str, ok: bool, text: &str) {
        if ok {
            println!("[tool] {name}: ok ({} chars)", text.chars().count());
        } else {
            println!("[tool] {name}: {}", truncate_chars(text, 600));
        }
    }

    fn notice(&self, message: &str) {
        println!("[harness] {message}");
    }
}

fn read_stdin_line() -> Result<Option<String>> {
    let mut line = String::new();
    let read = io::stdin()
        .read_line(&mut line)
        .context("failed to read from stdin")?;
    if read == 0 { Ok(None) } else { Ok(Some(line)) }
}

fn new_session_id() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{}-{:x}-{}",
        std::process::id(),
        now.as_nanos(),
        now.subsec_nanos()
    )
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let suffix = "...";
    let keep = max_chars.saturating_sub(suffix.len());
    let mut output: String = text.chars().take(keep).collect();
    output.push_str(suffix);
    output
}
