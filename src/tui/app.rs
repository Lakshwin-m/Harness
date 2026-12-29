use std::path::PathBuf;
use std::time::{Duration, Instant};

use ansi_to_tui::IntoText;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

use super::input::Composer;
use super::markdown::render_markdown;
use super::theme::Theme;
use crate::plan::{Plan, StepStatus};

const LAMB_OPEN: &str = include_str!("lamb-mono-open.ans");
const LAMB_BLINK: &str = include_str!("lamb-mono-blink.ans");

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const HELP_ITEMS: &[(&str, &str)] = &[
    ("/help", "show commands and keys"),
    ("/clear", "clear the transcript"),
    ("/plan", "show the active plan"),
    ("/audit", "show today's audit path and recent entries"),
    ("/provider [name]", "show providers or switch provider"),
    ("/memory", "show loaded project memory"),
    (
        "/browser show",
        "show browser control status and recent activity",
    ),
    ("/quit", "exit"),
];
const KEY_ITEMS: &[(&str, &str)] = &[
    ("Enter", "send message"),
    ("Shift+Enter", "insert a new line"),
    ("↑ / ↓", "browse input history"),
    ("PgUp / PgDn", "scroll the transcript"),
    ("Shift+Up/Down", "scroll one step"),
    ("Ctrl+C", "clear input; press twice to quit"),
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SessionStats {
    pub requests: u64,
    pub total_tokens: u64,
}

pub(crate) enum TuiEvent {
    Ready {
        provider: String,
        model: String,
        tools: String,
        session_id: String,
    },
    AssistantText(String),
    AssistantDelta(String),
    AssistantEnd,
    ToolCall {
        name: String,
        arguments: String,
    },
    ToolResult {
        name: String,
        ok: bool,
        text: String,
    },
    Notice(String),
    PlanUpdated(Plan),
    Info(String),
    Error(String),
    ProviderChanged {
        provider: String,
        model: String,
    },
    Stats(SessionStats),
    Idle,
    Approval {
        tool: String,
        preview: String,
        respond: std::sync::mpsc::Sender<bool>,
    },
    Fatal(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UiAction {
    None,
    Quit,
    Prompt(String),
    Command(String),
}

pub(crate) struct InitialInfo {
    pub version: &'static str,
    pub project_root: PathBuf,
    pub provider: String,
    pub model: String,
    pub tools: String,
    pub session_id: String,
    pub color: bool,
}

struct ToolResult {
    ok: bool,
    text: String,
}

enum Entry {
    User {
        text: String,
    },
    Assistant {
        raw: String,
        rendered: Vec<Line<'static>>,
        streaming: bool,
    },
    Tool {
        name: String,
        arguments: String,
        result: Option<ToolResult>,
    },
    Notice(String),
    Error(String),
    Info(String),
    Help,
}

struct PendingApproval {
    tool: String,
    preview: String,
    respond: std::sync::mpsc::Sender<bool>,
}

pub(crate) struct App {
    version: &'static str,
    #[allow(dead_code)]
    project_root: PathBuf,
    project_label: String,
    provider: String,
    model: String,
    tools: String,
    session_id: String,
    theme: Theme,
    entries: Vec<Entry>,
    plan: Option<Plan>,
    composer: Composer,
    busy: bool,
    busy_label: String,
    busy_since: Instant,
    tick: usize,
    scroll_offset: usize,
    last_max_scroll: usize,
    last_transcript_height: u16,
    streaming_index: Option<usize>,
    pending_approval: Option<PendingApproval>,
    stats: SessionStats,
    should_quit: bool,
    fatal: Option<String>,
    ctrl_c_armed: Option<Instant>,
    hint: Option<(String, Instant)>,
    lamb_frames: [Text<'static>; 2],
}

impl App {
    pub fn new(info: InitialInfo) -> Self {
        let project_label = info
            .project_root
            .file_name()
            .and_then(|name| name.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| info.project_root.display().to_string());
        Self {
            version: info.version,
            project_root: info.project_root,
            project_label,
            provider: info.provider,
            model: info.model,
            tools: info.tools,
            session_id: info.session_id,
            theme: Theme::new(info.color),
            entries: Vec::new(),
            plan: None,
            composer: Composer::new(),
            busy: true,
            busy_label: "Connecting".to_string(),
            busy_since: Instant::now(),
            tick: 0,
            scroll_offset: 0,
            last_max_scroll: 0,
            last_transcript_height: 0,
            streaming_index: None,
            pending_approval: None,
            stats: SessionStats::default(),
            should_quit: false,
            fatal: None,
            ctrl_c_armed: None,
            hint: None,
            lamb_frames: [
                LAMB_OPEN
                    .into_text()
                    .expect("embedded open lamb mascot must be valid ANSI"),
                LAMB_BLINK
                    .into_text()
                    .expect("embedded blinking lamb mascot must be valid ANSI"),
            ],
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn should_quit(&self) -> bool {
        self.should_quit
    }

    pub fn fatal_error(&self) -> Option<&str> {
        self.fatal.as_deref()
    }

    pub fn tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        if let Some((_, since)) = &self.hint
            && since.elapsed() > Duration::from_secs(3)
        {
            self.hint = None;
        }
        if let Some(since) = self.ctrl_c_armed
            && since.elapsed() > Duration::from_secs(2)
        {
            self.ctrl_c_armed = None;
        }
    }

    fn start_busy(&mut self, label: impl Into<String>) {
        self.busy = true;
        self.busy_label = label.into();
        self.busy_since = Instant::now();
        self.hint = None;
    }

    fn set_hint(&mut self, message: impl Into<String>) {
        self.hint = Some((message.into(), Instant::now()));
    }

    fn push_local(&mut self, entry: Entry) {
        self.entries.push(entry);
        self.scroll_offset = 0;
    }

    fn push_error(&mut self, message: impl Into<String>) {
        self.push_local(Entry::Error(message.into()));
    }

    fn push_info(&mut self, message: impl Into<String>) {
        self.push_local(Entry::Info(message.into()));
    }

    pub fn handle_paste(&mut self, text: &str) {
        if self.pending_approval.is_some() || text.is_empty() {
            return;
        }
        self.ctrl_c_armed = None;
        self.composer.insert_str(text);
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> UiAction {
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return UiAction::None;
        }
        if self.pending_approval.is_some() {
            return self.handle_approval_key(key);
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);

        if key.code == KeyCode::Char('c') && ctrl {
            return self.handle_ctrl_c();
        }
        self.ctrl_c_armed = None;

        let page = ((self.last_transcript_height as usize) / 2).max(1);
        match key.code {
            KeyCode::PageUp => {
                self.scroll_up(page);
                return UiAction::None;
            }
            KeyCode::PageDown => {
                self.scroll_down(page);
                return UiAction::None;
            }
            KeyCode::Up if shift => {
                self.scroll_up(3);
                return UiAction::None;
            }
            KeyCode::Down if shift => {
                self.scroll_down(3);
                return UiAction::None;
            }
            _ => {}
        }

        match key.code {
            KeyCode::Enter => {
                if ctrl || alt || shift {
                    self.composer.newline();
                } else {
                    return self.submit();
                }
            }
            KeyCode::Char('j') if ctrl => self.composer.newline(),
            KeyCode::Char('\n') => self.composer.newline(),
            KeyCode::Char('h') if ctrl => self.composer.backspace(),
            KeyCode::Char('a') if ctrl => self.composer.home(),
            KeyCode::Char('e') if ctrl => self.composer.end(),
            KeyCode::Char('u') if ctrl => self.composer.delete_to_line_start(),
            KeyCode::Char('k') if ctrl => self.composer.delete_to_line_end(),
            KeyCode::Char('w') if ctrl => self.composer.delete_word_backward(),
            KeyCode::Char(_) if ctrl || alt => {}
            KeyCode::Char(ch) => self.composer.insert_char(ch),
            KeyCode::Backspace => {
                if alt {
                    self.composer.delete_word_backward();
                } else {
                    self.composer.backspace();
                }
            }
            KeyCode::Delete => self.composer.delete(),
            KeyCode::Left => self.composer.left(),
            KeyCode::Right => self.composer.right(),
            KeyCode::Home => self.composer.home(),
            KeyCode::End => self.composer.end(),
            KeyCode::Up => self.composer.history_previous(),
            KeyCode::Down => self.composer.history_next(),
            KeyCode::Esc => {
                if !self.composer.is_empty() {
                    self.composer.clear();
                }
            }
            KeyCode::Tab => {}
            _ => {}
        }
        UiAction::None
    }

    fn handle_ctrl_c(&mut self) -> UiAction {
        if !self.composer.is_empty() {
            self.composer.clear();
            self.ctrl_c_armed = None;
            self.hint = None;
            return UiAction::None;
        }
        if self
            .ctrl_c_armed
            .is_some_and(|since| since.elapsed() <= Duration::from_secs(2))
        {
            self.should_quit = true;
            return UiAction::Quit;
        }
        self.ctrl_c_armed = Some(Instant::now());
        self.set_hint("Press Ctrl+C again to quit");
        UiAction::None
    }

    fn handle_approval_key(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                if let Some(pending) = self.pending_approval.take() {
                    let _ = pending.respond.send(true);
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                if let Some(pending) = self.pending_approval.take() {
                    let _ = pending.respond.send(false);
                }
            }
            _ => self.set_hint("Approval pending: press y to allow or n to deny"),
        }
        UiAction::None
    }

    fn submit(&mut self) -> UiAction {
        let trimmed = self.composer.text().trim().to_string();
        if trimmed.is_empty() {
            return UiAction::None;
        }
        if self.busy {
            if trimmed == "/quit" || trimmed == "/exit" {
                self.should_quit = true;
                return UiAction::Quit;
            }
            if trimmed == "/clear" {
                self.composer.clear();
                self.entries.clear();
                self.scroll_offset = 0;
                return UiAction::None;
            }
            self.set_hint("Still working — wait for the current request or press Ctrl+C twice");
            return UiAction::None;
        }

        let _ = self.composer.take();
        if !trimmed.starts_with('/') {
            self.entries.push(Entry::User {
                text: trimmed.clone(),
            });
            self.scroll_offset = 0;
            self.start_busy("Thinking");
            return UiAction::Prompt(trimmed);
        }
        self.handle_slash(&trimmed)
    }

    fn handle_slash(&mut self, command_line: &str) -> UiAction {
        let mut parts = command_line.split_whitespace();
        let command = parts.next().unwrap_or_default();
        let args: Vec<&str> = parts.collect();
        match command {
            "/quit" | "/exit" => {
                if !args.is_empty() {
                    self.push_error("usage: /quit");
                    return UiAction::None;
                }
                self.should_quit = true;
                UiAction::Quit
            }
            "/help" => {
                self.push_local(Entry::Help);
                UiAction::None
            }
            "/clear" => {
                if !args.is_empty() {
                    self.push_error("usage: /clear");
                    return UiAction::None;
                }
                self.entries.clear();
                self.scroll_offset = 0;
                UiAction::None
            }
            "/plan" => {
                match &self.plan {
                    Some(plan) if !plan.is_empty() => {
                        let text = format!(
                            "Active plan ({}/{} done):\n{}",
                            plan.completed_steps(),
                            plan.steps.len(),
                            plan.render_plain()
                        );
                        self.push_info(text);
                    }
                    _ => self.push_info("No active plan."),
                }
                UiAction::None
            }
            "/memory" => {
                self.start_busy("Working");
                UiAction::Command("/memory".to_string())
            }
            "/browser" => {
                if args == ["show"] {
                    self.start_busy("Working");
                    UiAction::Command("/browser show".to_string())
                } else if args.is_empty() {
                    self.push_info("Usage: /browser show");
                    UiAction::None
                } else {
                    self.push_error("usage: /browser show");
                    UiAction::None
                }
            }
            "/provider" | "/audit" => {
                self.start_busy("Working");
                UiAction::Command(command_line.to_string())
            }
            other => {
                self.push_info(format!(
                    "Unknown command '{other}'. Type /help for commands."
                ));
                UiAction::None
            }
        }
    }

    fn scroll_up(&mut self, amount: usize) {
        self.scroll_offset = (self.scroll_offset + amount).min(self.last_max_scroll);
    }

    fn scroll_down(&mut self, amount: usize) {
        self.scroll_offset = self.scroll_offset.saturating_sub(amount);
    }

    pub fn on_event(&mut self, event: TuiEvent) {
        match event {
            TuiEvent::Ready {
                provider,
                model,
                tools,
                session_id,
            } => {
                self.provider = provider;
                self.model = model;
                self.tools = tools;
                self.session_id = session_id;
                self.busy = false;
                self.hint = None;
            }
            TuiEvent::AssistantText(text) => {
                self.finish_streaming();
                if !text.is_empty() {
                    let rendered = render_markdown(&text, &self.theme);
                    self.entries.push(Entry::Assistant {
                        raw: text,
                        rendered,
                        streaming: false,
                    });
                }
            }
            TuiEvent::AssistantDelta(delta) => {
                if delta.is_empty() {
                    return;
                }
                self.append_delta(&delta);
            }
            TuiEvent::AssistantEnd => self.finish_streaming(),
            TuiEvent::ToolCall { name, arguments } => {
                self.entries.push(Entry::Tool {
                    name,
                    arguments,
                    result: None,
                });
            }
            TuiEvent::ToolResult { name, ok, text } => {
                let target = self.entries.iter_mut().rev().find(|entry| {
                    matches!(entry, Entry::Tool { name: tool, result: None, .. } if *tool == name)
                });
                if let Some(Entry::Tool { result, .. }) = target {
                    *result = Some(ToolResult { ok, text });
                } else {
                    self.entries.push(Entry::Tool {
                        name,
                        arguments: String::new(),
                        result: Some(ToolResult { ok, text }),
                    });
                }
            }
            TuiEvent::Notice(message) => self.entries.push(Entry::Notice(message)),
            TuiEvent::PlanUpdated(plan) => {
                if plan.is_empty() {
                    if self.plan.take().is_some() {
                        self.entries
                            .push(Entry::Notice("Plan cleared.".to_string()));
                    }
                } else {
                    self.plan = Some(plan);
                }
            }
            TuiEvent::Info(text) => self.entries.push(Entry::Info(text)),
            TuiEvent::Error(message) => {
                self.finish_streaming();
                self.entries.push(Entry::Error(message));
            }
            TuiEvent::ProviderChanged { provider, model } => {
                self.provider = provider;
                self.model = model;
            }
            TuiEvent::Stats(stats) => self.stats = stats,
            TuiEvent::Idle => {
                self.finish_streaming();
                self.busy = false;
                self.hint = None;
            }
            TuiEvent::Approval {
                tool,
                preview,
                respond,
            } => {
                self.pending_approval = Some(PendingApproval {
                    tool,
                    preview,
                    respond,
                });
                self.hint = None;
            }
            TuiEvent::Fatal(message) => {
                self.fatal = Some(message);
                self.should_quit = true;
            }
        }
    }

    fn append_delta(&mut self, delta: &str) {
        let theme = self.theme;
        let index = match self.streaming_index {
            Some(index)
                if matches!(
                    self.entries.get(index),
                    Some(Entry::Assistant {
                        streaming: true,
                        ..
                    })
                ) =>
            {
                index
            }
            _ => {
                self.entries.push(Entry::Assistant {
                    raw: String::new(),
                    rendered: Vec::new(),
                    streaming: true,
                });
                let index = self.entries.len() - 1;
                self.streaming_index = Some(index);
                index
            }
        };
        if let Some(Entry::Assistant {
            raw,
            rendered,
            streaming,
        }) = self.entries.get_mut(index)
        {
            raw.push_str(delta);
            *rendered = render_markdown(raw, &theme);
            *streaming = true;
        }
    }

    fn finish_streaming(&mut self) {
        let theme = self.theme;
        if let Some(index) = self.streaming_index.take()
            && let Some(Entry::Assistant {
                raw,
                rendered,
                streaming,
            }) = self.entries.get_mut(index)
            && *streaming
        {
            *streaming = false;
            *rendered = render_markdown(raw, &theme);
        }
    }

    #[allow(dead_code)]
    fn welcome_lines(&self) -> Vec<Line<'static>> {
        let theme = self.theme;
        vec![
            Line::from(vec![
                Span::styled(">_ ", theme.brand()),
                Span::styled("Harness", theme.heading()),
                Span::styled(format!("  v{}", self.version), theme.dim()),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                "A terminal coding agent with approvals and an audit log.",
                theme.dim(),
            )),
            Line::from(""),
            Line::from(vec![
                Span::styled("model      ", theme.dim()),
                Span::styled(self.model.clone(), theme.bold()),
                Span::styled(format!("  ({})", self.provider), theme.dim()),
            ]),
            Line::from(vec![
                Span::styled("directory  ", theme.dim()),
                Span::styled(self.project_root.display().to_string(), Style::default()),
            ]),
            Line::from(vec![
                Span::styled("tools      ", theme.dim()),
                Span::styled(self.tools.clone(), Style::default()),
            ]),
            Line::from(vec![
                Span::styled("session    ", theme.dim()),
                Span::styled(self.session_id.clone(), theme.dim()),
            ]),
            Line::from(""),
            Line::from(Span::styled("─".repeat(48), theme.dim())),
            Line::from(""),
            Line::from(vec![
                Span::styled("› ", theme.accent_bold()),
                Span::styled(
                    "Ask Harness to inspect files, explain code, or make a plan.",
                    theme.bold(),
                ),
            ]),
            Line::from(vec![
                Span::styled("› ", theme.accent_bold()),
                Span::styled(
                    "Type /help for commands, or /provider to switch models.",
                    theme.dim(),
                ),
            ]),
        ]
    }

    fn transcript_lines(&self) -> Vec<Line<'static>> {
        let theme = self.theme;
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            if index > 0 {
                lines.push(Line::from(""));
            }
            match entry {
                Entry::User { text } => {
                    for (line_index, part) in text.split('\n').enumerate() {
                        let prefix = if line_index == 0 {
                            Span::styled("› ", theme.accent_bold())
                        } else {
                            Span::raw("  ")
                        };
                        lines.push(Line::from(vec![
                            prefix,
                            Span::styled(part.to_string(), theme.user()),
                        ]));
                    }
                }
                Entry::Assistant {
                    rendered,
                    streaming,
                    ..
                } => {
                    let mut block = rendered.clone();
                    if *streaming {
                        if let Some(last) = block.last_mut() {
                            last.spans.push(Span::styled("▌", theme.cursor()));
                        } else {
                            block.push(Line::from(Span::styled("▌", theme.cursor())));
                        }
                    }
                    for (line_index, line) in block.into_iter().enumerate() {
                        let mut spans = Vec::with_capacity(line.spans.len() + 1);
                        if line_index == 0 {
                            spans.push(Span::styled("● ", theme.bullet()));
                        } else {
                            spans.push(Span::raw("  "));
                        }
                        spans.extend(line.spans);
                        lines.push(Line::from(spans));
                    }
                }
                Entry::Tool {
                    name,
                    arguments,
                    result,
                } => {
                    let mut call = vec![
                        Span::styled("● ", theme.bullet()),
                        Span::styled(name.clone(), theme.bold()),
                    ];
                    if !arguments.is_empty() {
                        call.push(Span::raw(" "));
                        call.push(Span::styled(arguments.clone(), theme.dim()));
                    }
                    lines.push(Line::from(call));
                    match result {
                        None => lines.push(Line::from(vec![
                            Span::styled("  └ ", theme.dim()),
                            Span::styled("running…", theme.pending()),
                        ])),
                        Some(result) if result.ok => lines.push(Line::from(vec![
                            Span::styled("  └ ", theme.dim()),
                            Span::styled("✓ ", theme.success()),
                            Span::styled(
                                format!("done · {} chars", result.text.chars().count()),
                                theme.dim(),
                            ),
                        ])),
                        Some(result) => {
                            let message = truncate_chars(&result.text.replace('\n', " "), 240);
                            lines.push(Line::from(vec![
                                Span::styled("  └ ", theme.dim()),
                                Span::styled("✗ ", theme.error()),
                                Span::styled(message, theme.error()),
                            ]));
                        }
                    }
                }
                Entry::Notice(text) => {
                    for (line_index, part) in text.split('\n').enumerate() {
                        let prefix = if line_index == 0 {
                            Span::styled("! ", theme.warning())
                        } else {
                            Span::raw("  ")
                        };
                        lines.push(Line::from(vec![
                            prefix,
                            Span::styled(part.to_string(), theme.warning()),
                        ]));
                    }
                }
                Entry::Error(text) => {
                    for (line_index, part) in text.split('\n').enumerate() {
                        let prefix = if line_index == 0 {
                            Span::styled("✗ ", theme.error())
                        } else {
                            Span::raw("  ")
                        };
                        lines.push(Line::from(vec![
                            prefix,
                            Span::styled(part.to_string(), theme.error()),
                        ]));
                    }
                }
                Entry::Info(text) => {
                    for part in text.split('\n') {
                        lines.push(Line::from(Span::styled(part.to_string(), Style::default())));
                    }
                }
                Entry::Help => {
                    lines.extend(help_lines(&theme));
                }
            }
        }
        lines
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let theme = self.theme;
        if area.width < 24 || area.height < 8 {
            let message = Paragraph::new("Terminal too small\nResize to at least 24 x 8")
                .style(theme.warning())
                .alignment(Alignment::Center)
                .wrap(Wrap { trim: true });
            frame.render_widget(message, area);
            return;
        }

        let show_footer = area.height >= 12;
        let footer_h = if show_footer { 1 } else { 0 };
        let max_input_rows = if area.height >= 26 {
            6
        } else if area.height >= 18 {
            4
        } else {
            2
        };
        let composer_text_width = area.width.saturating_sub(4).max(1) as usize;
        let composer_total = self.composer.wrapped_count(composer_text_width);
        let composer_rows = composer_total.min(max_input_rows).max(1);
        let composer_h = composer_rows as u16 + 2;

        let base_fixed = 2 + composer_h + 1 + footer_h;
        let available_for_plan = area.height.saturating_sub(base_fixed + 3);
        let plan_max_h = if self.plan.as_ref().is_some_and(|plan| !plan.is_empty())
            && area.width >= 34
            && area.height >= 16
            && available_for_plan >= 4
        {
            available_for_plan.min(7)
        } else {
            0
        };
        let plan_height = match (&self.plan, plan_max_h) {
            (Some(plan), max_h) if max_h >= 4 && !plan.is_empty() => {
                let max_content = (max_h - 2) as usize;
                plan_panel_height(plan, max_content) as u16
            }
            _ => 0,
        };

        let mut constraints = vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ];
        if plan_height > 0 {
            constraints.push(Constraint::Length(plan_height));
        }
        constraints.push(Constraint::Length(composer_h));
        constraints.push(Constraint::Length(1));
        if show_footer {
            constraints.push(Constraint::Length(1));
        }
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);
        let mut index = 0usize;
        let header_area = chunks[index];
        index += 1;
        let sep_area = chunks[index];
        index += 1;
        let transcript_area = chunks[index];
        index += 1;
        let plan_area = if plan_height > 0 {
            let area = chunks[index];
            index += 1;
            Some(area)
        } else {
            None
        };
        let composer_area = chunks[index];
        index += 1;
        let status_area = chunks[index];
        index += 1;
        let footer_area = if show_footer {
            Some(chunks[index])
        } else {
            None
        };

        self.draw_header(frame, header_area);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(sep_area.width as usize),
                theme.dim(),
            ))),
            sep_area,
        );

        let transcript_inner = if transcript_area.height >= 4 && transcript_area.width >= 8 {
            transcript_area.inner(Margin {
                horizontal: 2,
                vertical: 1,
            })
        } else {
            transcript_area.inner(Margin {
                horizontal: 1,
                vertical: 0,
            })
        };
        if transcript_inner.width > 0 && transcript_inner.height > 0 {
            self.last_transcript_height = transcript_inner.height;
            if self.entries.is_empty() {
                self.draw_welcome_panel(frame, transcript_inner);
                self.last_max_scroll = 0;
            } else {
                let paragraph =
                    Paragraph::new(Text::from(self.transcript_lines())).wrap(Wrap { trim: false });
                let max_scroll = paragraph
                    .line_count(transcript_inner.width)
                    .saturating_sub(transcript_inner.height as usize);
                self.last_max_scroll = max_scroll;
                if self.scroll_offset > max_scroll {
                    self.scroll_offset = max_scroll;
                }
                let scroll = max_scroll.saturating_sub(self.scroll_offset);
                frame.render_widget(
                    paragraph.scroll((scroll.min(u16::MAX as usize) as u16, 0)),
                    transcript_inner,
                );
            }
        }

        if let (Some(plan_area), Some(plan)) = (plan_area, self.plan.as_ref()) {
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme.dim())
                .title(Line::from(vec![
                    Span::styled(" Plan ", theme.accent_bold()),
                    Span::styled(
                        format!("Â· {}/{} done ", plan.completed_steps(), plan.steps.len()),
                        theme.dim(),
                    ),
                ]));
            let content_h = plan_area.height.saturating_sub(2) as usize;
            let lines = plan_lines(plan, content_h, plan_area.width, &theme);
            frame.render_widget(Paragraph::new(Text::from(lines)).block(block), plan_area);
        }

        if let (Some(plan_area), Some(plan)) = (plan_area, self.plan.as_ref()) {
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme.dim())
                .title(Line::from(vec![
                    Span::styled(" Plan ", theme.accent_bold()),
                    Span::styled(
                        format!("· {}/{} done ", plan.completed_steps(), plan.steps.len()),
                        theme.dim(),
                    ),
                ]));
            let content_h = plan_area.height.saturating_sub(2) as usize;
            let lines = plan_lines(plan, content_h, plan_area.width, &theme);
            frame.render_widget(Paragraph::new(Text::from(lines)).block(block), plan_area);
        }

        let composer_block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(theme.border(true))
            .title(Line::from(Span::styled(" Message ", theme.dim())));
        let composer_inner = composer_block.inner(composer_area);
        frame.render_widget(composer_block, composer_area);
        if composer_inner.width > 0 && composer_inner.height > 0 {
            let prefix_width = 2usize;
            let text_width = (composer_inner.width as usize)
                .saturating_sub(prefix_width)
                .max(1);
            let layout = self.composer.layout(text_width, composer_rows);
            let mut row_lines: Vec<Line<'static>> = Vec::with_capacity(layout.rows.len());
            for (row_index, row) in layout.rows.iter().enumerate() {
                let absolute = layout.visible_start + row_index;
                let prefix = if absolute == 0 {
                    Span::styled("› ", theme.accent_bold())
                } else {
                    Span::raw("  ")
                };
                let content = if self.composer.is_empty() {
                    Span::styled(
                        truncate_chars("Ask Harness to do anything…", text_width),
                        theme.dim(),
                    )
                } else {
                    Span::raw(row.clone())
                };
                row_lines.push(Line::from(vec![prefix, content]));
            }
            frame.render_widget(Paragraph::new(Text::from(row_lines)), composer_inner);
            if self.pending_approval.is_none() {
                let max_x = composer_inner.x + composer_inner.width.saturating_sub(1);
                let max_y = composer_inner.y + composer_inner.height.saturating_sub(1);
                let cursor_x =
                    (composer_inner.x + prefix_width as u16 + layout.cursor_col as u16).min(max_x);
                let cursor_y = (composer_inner.y + layout.cursor_row as u16).min(max_y);
                frame.set_cursor_position((cursor_x, cursor_y));
            }
        }

        self.draw_status(frame, status_area, footer_area);
        if self.pending_approval.is_some() {
            self.draw_approval(frame);
        }
    }

    fn draw_welcome_panel(&self, frame: &mut Frame, area: Rect) {
        let theme = self.theme;
        let width = area.width.clamp(1, 112);
        let height = area.height.clamp(1, 28);
        let panel = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        );
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(theme.dim())
            .title(Line::from(vec![
                Span::styled(" Harness ", theme.accent_bold()),
                Span::styled(format!("v{} ", self.version), theme.dim()),
            ]));
        let inner = block.inner(panel);
        frame.render_widget(block, panel);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let columns = Layout::horizontal([Constraint::Length(58), Constraint::Min(1)]).split(inner);
        let frame_index = if matches!(self.tick % 16, 5 | 6 | 11) {
            1
        } else {
            0
        };
        let bob = if self.tick % 12 == 6 { 1 } else { 0 };
        let mascot_area = Rect::new(
            columns[0].x,
            columns[0].y + bob,
            columns[0].width,
            columns[0].height.saturating_sub(bob),
        )
        .intersection(columns[0]);
        frame.render_widget(
            Paragraph::new(self.lamb_frames[frame_index].clone()).alignment(Alignment::Center),
            mascot_area,
        );

        let right = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(columns[1]);
        let recent = vec![
            Line::from(Span::styled("Recent activity", theme.heading())),
            Line::from(Span::styled("Ready for a new session", theme.dim())),
            Line::from(Span::styled("Project loaded", theme.dim())),
            Line::from(Span::styled(self.project_label.clone(), theme.dim())),
            Line::from(Span::styled(
                format!("{} / {}", self.provider, self.model),
                theme.dim(),
            )),
            Line::from(Span::styled("/resume for more", theme.dim())),
        ];
        let whats_new = vec![
            Line::from(Span::styled("What's new", theme.heading())),
            Line::from(Span::styled("Built in Rust", theme.dim())),
            Line::from(Span::styled("Approvals and audit log", theme.dim())),
            Line::from(Span::styled("Type /help for commands", theme.dim())),
        ];
        frame.render_widget(Paragraph::new(Text::from(recent)), right[0]);
        frame.render_widget(Paragraph::new(Text::from(whats_new)), right[1]);
    }

    fn draw_header(&self, frame: &mut Frame, area: Rect) {
        let theme = self.theme;
        let left = Line::from(vec![
            Span::styled(" >_ ", theme.brand()),
            Span::styled("Harness", theme.bold()),
            Span::styled(format!("  v{}", self.version), theme.dim()),
        ]);
        let right = if area.width >= 80 {
            format!(
                "{}  ·  {}  ·  {}",
                self.provider, self.model, self.project_label
            )
        } else {
            format!("{}  ·  {}", self.provider, self.model)
        };
        if area.width >= 48 {
            let columns =
                Layout::horizontal([Constraint::Length(26), Constraint::Min(0)]).split(area);
            frame.render_widget(Paragraph::new(left), columns[0]);
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(right, theme.dim())))
                    .alignment(Alignment::Right),
                columns[1],
            );
        } else {
            frame.render_widget(Paragraph::new(left), area);
        }
    }

    fn draw_status(&self, frame: &mut Frame, area: Rect, footer_area: Option<Rect>) {
        let theme = self.theme;
        let left = if let Some((hint, _)) = &self.hint {
            Line::from(vec![
                Span::styled(" ! ", theme.warning()),
                Span::styled(hint.clone(), theme.warning()),
            ])
        } else if self.busy {
            let spinner = SPINNER[self.tick % SPINNER.len()];
            let elapsed = self.busy_since.elapsed().as_secs();
            let mut spans = vec![
                Span::styled(format!(" {spinner} "), theme.warning()),
                Span::styled(self.busy_label.clone(), theme.bold()),
            ];
            if elapsed > 0 {
                spans.push(Span::styled(format!("  {elapsed}s"), theme.dim()));
            }
            Line::from(spans)
        } else {
            Line::from(vec![
                Span::styled(" ● ", theme.success()),
                Span::styled("Ready", theme.dim()),
            ])
        };

        let mut right_parts = Vec::new();
        if let Some(plan) = &self.plan
            && !plan.is_empty()
        {
            right_parts.push(format!(
                "plan {}/{}",
                plan.completed_steps(),
                plan.steps.len()
            ));
        }
        if self.stats.requests > 0 || self.stats.total_tokens > 0 {
            right_parts.push(format!(
                "{} req · {} tok",
                self.stats.requests,
                format_tokens(self.stats.total_tokens)
            ));
        }
        let right = right_parts.join("  ·  ");
        if right.is_empty() || area.width < 44 {
            frame.render_widget(Paragraph::new(left), area);
        } else {
            let right_width = right
                .chars()
                .count()
                .min(area.width.saturating_sub(20) as usize) as u16;
            let columns = Layout::horizontal([Constraint::Min(0), Constraint::Length(right_width)])
                .split(area);
            frame.render_widget(Paragraph::new(left), columns[0]);
            let clipped: String = right.chars().take(right_width as usize).collect();
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(format!("{clipped} "), theme.dim())))
                    .alignment(Alignment::Right),
                columns[1],
            );
        }

        if let Some(footer) = footer_area {
            let hint = if footer.width >= 86 {
                " Enter send  ·  Shift+Enter newline  ·  ↑↓ history  ·  PgUp/PgDn scroll  ·  /help commands  ·  Ctrl+C quit"
            } else if footer.width >= 52 {
                " Enter send  ·  Shift+Enter newline  ·  /help  ·  Ctrl+C quit"
            } else {
                " Enter send  ·  /help  ·  Ctrl+C quit"
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(hint, theme.dim()))),
                footer,
            );
        }
    }

    fn draw_approval(&self, frame: &mut Frame) {
        let Some(pending) = &self.pending_approval else {
            return;
        };
        let theme = self.theme;
        let area = frame.area();
        let width = area
            .width
            .saturating_sub(8)
            .clamp(36, 76)
            .min(area.width.saturating_sub(2));
        let preview_lines = pending.preview.lines().count() as u16;
        let max_height = area.height.saturating_sub(4).max(8).min(area.height);
        let height = (preview_lines.min(6) + 7)
            .clamp(8, max_height)
            .min(area.height);
        let x = area.x + area.width.saturating_sub(width) / 2;
        let y = area.y + area.height.saturating_sub(height) / 2;
        let modal = Rect::new(x, y, width, height);
        frame.render_widget(Clear, modal);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(theme.warning())
            .title(Line::from(Span::styled(
                " Approve tool call? ",
                theme.warning(),
            )));
        let inner = block.inner(modal);
        frame.render_widget(block, modal);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let mut lines = vec![
            Line::from(vec![
                Span::styled("Tool: ", theme.dim()),
                Span::styled(pending.tool.clone(), theme.bold()),
            ]),
            Line::from(""),
        ];
        for part in pending.preview.lines() {
            lines.push(Line::from(Span::styled(part.to_string(), Style::default())));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled("[y] Allow", theme.success().add_modifier(Modifier::BOLD)),
            Span::raw("    "),
            Span::styled("[n / Esc] Deny", theme.error()),
        ]));
        frame.render_widget(
            Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false }),
            inner,
        );
    }

    #[cfg(test)]
    fn has_pending_approval(&self) -> bool {
        self.pending_approval.is_some()
    }
}

fn help_lines(theme: &Theme) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(Span::styled("Commands", theme.heading())),
        Line::from(""),
    ];
    for (command, description) in HELP_ITEMS {
        lines.push(Line::from(vec![
            Span::styled(format!("  {command:<18}"), theme.accent()),
            Span::styled((*description).to_string(), theme.dim()),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Keys", theme.heading())));
    lines.push(Line::from(""));
    for (key, description) in KEY_ITEMS {
        lines.push(Line::from(vec![
            Span::styled(format!("  {key:<18}"), theme.accent()),
            Span::styled((*description).to_string(), theme.dim()),
        ]));
    }
    lines
}

fn plan_panel_height(plan: &Plan, max_content: usize) -> usize {
    let count = plan.steps.len().min(max_content).max(1);
    count + 2
}

fn plan_lines(plan: &Plan, max_content: usize, width: u16, theme: &Theme) -> Vec<Line<'static>> {
    let max_content = max_content.max(1);
    let total = plan.steps.len();
    let budget = (width as usize).saturating_sub(10).max(8);
    let mut lines = Vec::new();

    if total <= max_content {
        for (index, step) in plan.steps.iter().enumerate() {
            lines.push(plan_step_line(index + 1, step, budget, theme));
        }
        return lines;
    }

    if max_content == 1 {
        lines.push(Line::from(Span::styled(
            format!("  … {} steps", total),
            theme.dim(),
        )));
        return lines;
    }

    let visible_steps = max_content - 1;
    let active = plan
        .active_step_number()
        .map(|number| number - 1)
        .unwrap_or(0);
    let mut start = active.saturating_sub(visible_steps / 2);
    if start + visible_steps > total {
        start = total - visible_steps;
    }
    let end = (start + visible_steps).min(total);
    for (offset, step) in plan.steps[start..end].iter().enumerate() {
        lines.push(plan_step_line(start + offset + 1, step, budget, theme));
    }
    lines.push(Line::from(Span::styled(
        format!("  … showing {}-{} of {} steps", start + 1, end, total),
        theme.dim(),
    )));
    lines
}

fn plan_step_line(
    number: usize,
    step: &crate::plan::PlanStep,
    budget: usize,
    theme: &Theme,
) -> Line<'static> {
    let (marker, marker_style, text_style) = match step.status {
        StepStatus::Completed => ("✓", theme.success(), theme.dim()),
        StepStatus::InProgress => ("▸", theme.warning(), theme.bold()),
        StepStatus::Pending => ("○", theme.dim(), theme.dim()),
    };
    Line::from(vec![
        Span::styled(format!("  {marker} "), marker_style),
        Span::styled(format!("{number}. "), theme.dim()),
        Span::styled(truncate_chars(&step.step, budget), text_style),
    ])
}

fn format_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::PlanStep;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn test_info() -> InitialInfo {
        InitialInfo {
            version: "0.1.0",
            project_root: PathBuf::from("/tmp/demo-project"),
            provider: "openrouter".to_string(),
            model: "openrouter/free".to_string(),
            tools: "read_file, update_plan".to_string(),
            session_id: "session-1".to_string(),
            color: false,
        }
    }

    fn ready_event() -> TuiEvent {
        TuiEvent::Ready {
            provider: "openrouter".to_string(),
            model: "openrouter/free".to_string(),
            tools: "read_file, update_plan".to_string(),
            session_id: "session-1".to_string(),
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::CONTROL)
    }

    fn render_screen(app: &mut App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let mut screen = String::new();
        for y in 0..height {
            for x in 0..width {
                screen.push_str(buffer[(x, y)].symbol());
            }
            screen.push('\n');
        }
        screen
    }

    fn entry_text(app: &App) -> String {
        let mut output = String::new();
        for entry in &app.entries {
            match entry {
                Entry::User { text } => output.push_str(text),
                Entry::Assistant { raw, .. } => output.push_str(raw),
                Entry::Tool { name, .. } => output.push_str(name),
                Entry::Notice(text) | Entry::Error(text) | Entry::Info(text) => {
                    output.push_str(text)
                }
                Entry::Help => output.push_str("help"),
            }
            output.push('\n');
        }
        output
    }

    #[test]
    fn submit_prompt_streams_and_finishes_run() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        assert!(!app.is_busy());
        app.composer.insert_str("hello");
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            UiAction::Prompt("hello".to_string())
        );
        assert!(app.is_busy());
        assert!(matches!(app.entries.first(), Some(Entry::User { text }) if text == "hello"));
        assert!(app.composer.is_empty());

        app.on_event(TuiEvent::AssistantDelta("**Hel".to_string()));
        app.on_event(TuiEvent::AssistantDelta("lo**".to_string()));
        let rendered: String = app
            .entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Assistant { rendered, .. } => Some(
                    rendered
                        .iter()
                        .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
                        .collect::<String>(),
                ),
                _ => None,
            })
            .collect();
        assert_eq!(rendered, "Hello");
        assert!(!rendered.contains("**"));
        app.on_event(TuiEvent::AssistantEnd);
        assert!(matches!(
            app.entries.last(),
            Some(Entry::Assistant {
                streaming: false,
                ..
            })
        ));
        app.on_event(TuiEvent::ToolCall {
            name: "read_file".to_string(),
            arguments: "{\"path\":\"a.txt\"}".to_string(),
        });
        app.on_event(TuiEvent::ToolResult {
            name: "read_file".to_string(),
            ok: true,
            text: "contents".to_string(),
        });
        app.on_event(TuiEvent::Idle);
        assert!(!app.is_busy());
        assert!(matches!(
            app.entries.iter().rev().find(|entry| matches!(entry, Entry::Tool { .. })),
            Some(Entry::Tool { result: Some(result), .. }) if result.ok
        ));
    }

    #[test]
    fn slash_commands_work_locally_and_forward_provider() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        app.composer.insert_str("/help");
        assert_eq!(app.handle_key(key(KeyCode::Enter)), UiAction::None);
        assert!(matches!(app.entries.last(), Some(Entry::Help)));

        app.on_event(TuiEvent::PlanUpdated(Plan::new(vec![PlanStep {
            step: "Inspect".to_string(),
            status: StepStatus::InProgress,
        }])));
        app.composer.insert_str("/plan");
        app.handle_key(key(KeyCode::Enter));
        assert!(entry_text(&app).contains("Active plan (0/1 done)"));

        app.composer.insert_str("/provider openrouter");
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            UiAction::Command("/provider openrouter".to_string())
        );
        assert!(app.is_busy());
        app.on_event(TuiEvent::Idle);
        assert!(!app.is_busy());

        app.composer.insert_str("/memory extra ignored");
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            UiAction::Command("/memory".to_string())
        );
        assert!(app.is_busy());
        app.on_event(TuiEvent::Idle);
        assert!(!app.is_busy());

        app.composer.insert_str("/browser show");
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            UiAction::Command("/browser show".to_string())
        );
        assert!(app.is_busy());
        app.on_event(TuiEvent::Idle);
        assert!(!app.is_busy());

        app.composer.insert_str("/clear");
        app.handle_key(key(KeyCode::Enter));
        assert!(app.entries.is_empty());
        assert!(app.plan.is_some());
    }

    #[test]
    fn empty_request_while_busy_keeps_input_and_shows_hint() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        app.start_busy("Thinking");
        app.composer.insert_str("next");
        assert_eq!(app.handle_key(key(KeyCode::Enter)), UiAction::None);
        assert_eq!(app.composer.text(), "next");
        assert!(app.hint.is_some());
    }

    #[test]
    fn ctrl_c_clears_input_then_requires_two_presses_to_quit() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        app.composer.insert_str("draft");
        assert_eq!(app.handle_key(ctrl(KeyCode::Char('c'))), UiAction::None);
        assert!(app.composer.is_empty());
        assert_eq!(app.handle_key(ctrl(KeyCode::Char('c'))), UiAction::None);
        assert!(app.hint.is_some());
        assert_eq!(app.handle_key(ctrl(KeyCode::Char('c'))), UiAction::Quit);
        assert!(app.should_quit());
    }

    #[test]
    fn approval_modal_routes_y_and_n() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        let (tx, rx) = std::sync::mpsc::channel();
        app.on_event(TuiEvent::Approval {
            tool: "shell".to_string(),
            preview: "echo hi".to_string(),
            respond: tx,
        });
        assert!(app.has_pending_approval());
        app.handle_key(key(KeyCode::Char('y')));
        assert_eq!(rx.try_recv(), Ok(true));
        assert!(!app.has_pending_approval());

        let (tx, rx) = std::sync::mpsc::channel();
        app.on_event(TuiEvent::Approval {
            tool: "shell".to_string(),
            preview: "rm -rf".to_string(),
            respond: tx,
        });
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(rx.try_recv(), Ok(false));
        assert!(!app.has_pending_approval());
    }

    #[test]
    fn registers_control_sequences_and_newlines() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        app.composer.insert_str("first");
        let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
        app.handle_key(shift_enter);
        app.composer.insert_str("second");
        assert_eq!(app.composer.text(), "first\nsecond");
        app.handle_key(key(KeyCode::PageUp));
        app.handle_key(key(KeyCode::PageDown));
        app.handle_key(ctrl(KeyCode::Char('a')));
        app.composer.insert_str("> ");
        assert_eq!(app.composer.text(), "first\n> second");
        app.on_event(TuiEvent::AssistantText("done".to_string()));
        assert!(matches!(
            app.entries.last(),
            Some(Entry::Assistant {
                streaming: false,
                ..
            })
        ));
    }

    #[test]
    fn renders_welcome_transcript_plan_and_composer() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        let welcome = render_screen(&mut app, 90, 28);
        assert!(welcome.contains("Harness"));
        assert!(welcome.contains("openrouter/free"));
        assert!(welcome.contains("Ask Harness"));
        assert!(welcome.contains("Message"));

        app.composer.insert_str("inspect this project");
        app.handle_key(key(KeyCode::Enter));
        app.on_event(TuiEvent::AssistantDelta("I will **look** now.".to_string()));
        app.on_event(TuiEvent::AssistantEnd);
        app.on_event(TuiEvent::ToolCall {
            name: "read_file".to_string(),
            arguments: "{\"path\":\"main.rs\"}".to_string(),
        });
        app.on_event(TuiEvent::ToolResult {
            name: "read_file".to_string(),
            ok: true,
            text: "fn main() {}".to_string(),
        });
        app.on_event(TuiEvent::PlanUpdated(Plan::new(vec![
            PlanStep {
                step: "Inspect files".to_string(),
                status: StepStatus::Completed,
            },
            PlanStep {
                step: "Explain findings".to_string(),
                status: StepStatus::InProgress,
            },
        ])));
        app.on_event(TuiEvent::Stats(SessionStats {
            requests: 2,
            total_tokens: 15,
        }));
        let screen = render_screen(&mut app, 100, 32);
        assert!(screen.contains("inspect this project"));
        assert!(screen.contains("I will look now."));
        assert!(!screen.contains("**"));
        assert!(screen.contains("read_file"));
        assert!(screen.contains("done"));
        assert!(screen.contains("Plan"));
        assert!(screen.contains("2/2") || screen.contains("1/2"));
        assert!(
            screen.contains("Thinking") || screen.contains("Working") || screen.contains("Ready")
        );
        assert!(screen.contains("Enter send"));
    }

    #[test]
    fn renders_small_terminals_without_panicking() {
        let mut app = App::new(test_info());
        let _ = render_screen(&mut app, 20, 6);
        let mut app = App::new(test_info());
        let _ = render_screen(&mut app, 30, 10);
    }
}
