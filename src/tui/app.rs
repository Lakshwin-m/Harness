use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

use super::input::Composer;
use super::markdown::render_markdown;
use super::theme::Theme;
use crate::changes::{ChangeSet, DiffLine, DiffLineKind, parse_unified_diff};
use crate::plan::{Plan, StepStatus};

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const HELP_ITEMS: &[(&str, &str)] = &[
    ("/help", "show commands and keys"),
    ("/clear", "clear the transcript"),
    ("/plan", "show the active plan"),
    ("/diff", "preview Git changes without modifying files"),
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
    ("Ctrl+End", "jump the transcript to the latest output"),
    ("Ctrl+O", "open the latest tool output"),
    ("Ctrl+C", "clear input; cancel a run; press twice to quit"),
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
    Edit(String),
    Notice(String),
    PlanUpdated(Plan),
    Changes(ChangeSet),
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
        reason: String,
        command: Option<String>,
        preview: String,
        scope_label: String,
        respond: std::sync::mpsc::Sender<ApprovalResponse>,
    },
    Fatal(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApprovalResponse {
    AllowOnce,
    AllowAlways,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UiAction {
    None,
    Quit,
    Prompt(String),
    Command(String),
    Cancel,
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
    Edit {
        diff: String,
        parsed: Vec<DiffLine>,
    },
    Notice(String),
    Error(String),
    Info(String),
    Help,
}

struct PendingApproval {
    tool: String,
    reason: String,
    command: Option<String>,
    preview: String,
    scope_label: String,
    respond: std::sync::mpsc::Sender<ApprovalResponse>,
}

enum OverlayKind {
    Output {
        title: String,
        content: String,
    },
    Diff {
        summary: String,
        diff: String,
        parsed: Vec<DiffLine>,
        notice: Option<String>,
    },
}

struct Overlay {
    kind: OverlayKind,
    scroll: usize,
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
    approval_scroll: usize,
    approval_selected: usize,
    overlay: Option<Overlay>,
    unseen_lines: usize,
    cancelling: bool,
    stats: SessionStats,
    should_quit: bool,
    fatal: Option<String>,
    ctrl_c_armed: Option<Instant>,
    hint: Option<(String, Instant)>,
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
            approval_scroll: 0,
            approval_selected: 0,
            overlay: None,
            unseen_lines: 0,
            cancelling: false,
            stats: SessionStats::default(),
            should_quit: false,
            fatal: None,
            ctrl_c_armed: None,
            hint: None,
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
        self.cancelling = false;
        self.hint = None;
    }

    fn set_hint(&mut self, message: impl Into<String>) {
        self.hint = Some((message.into(), Instant::now()));
    }

    fn push_local(&mut self, entry: Entry) {
        self.entries.push(entry);
        self.scroll_offset = 0;
        self.unseen_lines = 0;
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
        if self.overlay.is_some() {
            return self.handle_overlay_key(key);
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
            KeyCode::End if ctrl => {
                self.scroll_to_latest();
                return UiAction::None;
            }
            KeyCode::Char('o') if ctrl => {
                self.open_latest_output();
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
        if self.busy {
            if self.cancelling {
                self.set_hint("Cancellation requested — waiting for the agent to stop");
                return UiAction::None;
            }
            self.cancelling = true;
            self.set_hint("Cancelling current run…");
            return UiAction::Cancel;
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

    fn handle_overlay_key(&mut self, key: KeyEvent) -> UiAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => self.overlay = None,
            KeyCode::Char('c') if ctrl => self.overlay = None,
            KeyCode::Up => self.scroll_overlay(-1),
            KeyCode::Down => self.scroll_overlay(1),
            KeyCode::PageUp => self.scroll_overlay(-10),
            KeyCode::PageDown => self.scroll_overlay(10),
            KeyCode::Home => {
                if let Some(overlay) = self.overlay.as_mut() {
                    overlay.scroll = 0;
                }
            }
            KeyCode::End => {
                if let Some(overlay) = self.overlay.as_mut() {
                    overlay.scroll = usize::MAX;
                }
            }
            _ => {}
        }
        UiAction::None
    }

    fn scroll_overlay(&mut self, delta: isize) {
        let Some(overlay) = self.overlay.as_mut() else {
            return;
        };
        if delta < 0 {
            overlay.scroll = overlay.scroll.saturating_sub(delta.unsigned_abs());
        } else {
            overlay.scroll = overlay.scroll.saturating_add(delta.unsigned_abs());
        }
    }

    fn open_latest_output(&mut self) {
        let Some((title, content)) = self.entries.iter().rev().find_map(|entry| match entry {
            Entry::Tool {
                name,
                result: Some(result),
                ..
            } => Some((name.clone(), result.text.clone())),
            _ => None,
        }) else {
            self.set_hint("No tool output to show yet");
            return;
        };
        self.overlay = Some(Overlay {
            kind: OverlayKind::Output { title, content },
            scroll: 0,
        });
    }

    fn scroll_to_latest(&mut self) {
        self.scroll_offset = 0;
        self.unseen_lines = 0;
    }

    fn answer_approval(&mut self, response: ApprovalResponse) {
        if let Some(pending) = self.pending_approval.take() {
            let _ = pending.respond.send(response);
        }
        self.approval_scroll = 0;
        self.approval_selected = 0;
        self.hint = None;
    }

    fn handle_approval_key(&mut self, key: KeyEvent) -> UiAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Up if !ctrl => {
                self.approval_selected = self.approval_selected.saturating_sub(1);
            }
            KeyCode::Down if !ctrl => {
                self.approval_selected = (self.approval_selected + 1).min(2);
            }
            KeyCode::Char('1') => self.answer_approval(ApprovalResponse::AllowOnce),
            KeyCode::Char('2') => self.answer_approval(ApprovalResponse::AllowAlways),
            KeyCode::Char('3') => self.answer_approval(ApprovalResponse::Deny),
            KeyCode::Enter => {
                let response = match self.approval_selected {
                    0 => ApprovalResponse::AllowOnce,
                    1 => ApprovalResponse::AllowAlways,
                    _ => ApprovalResponse::Deny,
                };
                self.answer_approval(response);
            }
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.answer_approval(ApprovalResponse::AllowOnce);
            }
            KeyCode::Char('p') | KeyCode::Char('P') => {
                self.answer_approval(ApprovalResponse::AllowAlways);
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.answer_approval(ApprovalResponse::Deny);
            }
            KeyCode::Char('c') if ctrl => self.answer_approval(ApprovalResponse::Deny),
            KeyCode::PageUp => self.approval_scroll = self.approval_scroll.saturating_sub(8),
            KeyCode::PageDown => self.approval_scroll = self.approval_scroll.saturating_add(8),
            KeyCode::Home => self.approval_scroll = 0,
            KeyCode::End => self.approval_scroll = usize::MAX,
            _ => self
                .set_hint("Use ↑/↓ and Enter, or y to allow once, p to always allow, Esc to deny"),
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
            self.scroll_to_latest();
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
            "/diff" => {
                if !args.is_empty() {
                    self.push_error("usage: /diff");
                    return UiAction::None;
                }
                self.start_busy("Loading diff");
                UiAction::Command("/diff".to_string())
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
        if self.scroll_offset == 0 {
            self.unseen_lines = 0;
        }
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
                self.cancelling = false;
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
            TuiEvent::Edit(diff) => {
                self.finish_streaming();
                let parsed = parse_unified_diff(&diff);
                self.entries.push(Entry::Edit { diff, parsed });
            }
            TuiEvent::Changes(changes) => {
                self.finish_streaming();
                self.cancelling = false;
                self.overlay = Some(Overlay {
                    kind: OverlayKind::Diff {
                        parsed: parse_unified_diff(&changes.diff),
                        summary: changes.summary,
                        diff: changes.diff,
                        notice: changes.notice,
                    },
                    scroll: 0,
                });
            }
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
                self.cancelling = false;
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
                self.cancelling = false;
                self.hint = None;
            }
            TuiEvent::Approval {
                tool,
                reason,
                command,
                preview,
                scope_label,
                respond,
            } => {
                self.pending_approval = Some(PendingApproval {
                    tool,
                    reason,
                    command,
                    preview,
                    scope_label,
                    respond,
                });
                self.approval_scroll = 0;
                self.approval_selected = 0;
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
                            Span::styled("  ", theme.dim())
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
                        Span::styled("▸ ", theme.tool()),
                        Span::styled(name.clone(), theme.bold()),
                    ];
                    let summary = format_tool_arguments(name, arguments);
                    if !summary.is_empty() {
                        call.push(Span::raw(" "));
                        call.push(Span::styled(summary, theme.dim()));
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
                Entry::Edit { diff, parsed } => {
                    lines.extend(render_edit_lines(diff, parsed, &theme));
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
        let page_margin = if area.width >= 64 { 2 } else { 1 };
        let header_area = header_area.inner(Margin {
            horizontal: 1,
            vertical: 0,
        });
        let sep_area = sep_area.inner(Margin {
            horizontal: page_margin,
            vertical: 0,
        });
        let plan_area = plan_area.map(|area| {
            area.inner(Margin {
                horizontal: page_margin,
                vertical: 0,
            })
        });
        let composer_area = composer_area.inner(Margin {
            horizontal: page_margin,
            vertical: 0,
        });
        let status_area = status_area.inner(Margin {
            horizontal: page_margin,
            vertical: 0,
        });
        let footer_area = footer_area.map(|area| {
            area.inner(Margin {
                horizontal: page_margin,
                vertical: 0,
            })
        });

        self.draw_header(frame, header_area);
        if sep_area.width > 0 {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "─".repeat(sep_area.width as usize),
                    theme.faint(),
                ))),
                sep_area,
            );
        }

        let transcript_inner = if transcript_area.height >= 4 && transcript_area.width >= 8 {
            transcript_area.inner(Margin {
                horizontal: page_margin,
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
                self.unseen_lines = 0;
            } else {
                let paragraph =
                    Paragraph::new(Text::from(self.transcript_lines())).wrap(Wrap { trim: false });
                let max_scroll = paragraph
                    .line_count(transcript_inner.width)
                    .saturating_sub(transcript_inner.height as usize);
                if max_scroll > self.last_max_scroll && self.scroll_offset > 0 {
                    let added = max_scroll - self.last_max_scroll;
                    self.scroll_offset = (self.scroll_offset + added).min(max_scroll);
                    self.unseen_lines = self.unseen_lines.saturating_add(added).min(9999);
                }
                self.last_max_scroll = max_scroll;
                if self.scroll_offset > max_scroll {
                    self.scroll_offset = max_scroll;
                }
                if max_scroll == 0 {
                    self.unseen_lines = 0;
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
                .border_style(theme.faint())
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
            .title(Line::from(Span::styled(" Message ", theme.accent())));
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
        if self.overlay.is_some() {
            self.draw_overlay(frame);
        }
        if self.pending_approval.is_some() {
            self.draw_approval(frame);
        }
    }

    fn draw_overlay(&mut self, frame: &mut Frame) {
        let theme = self.theme;
        let area = frame.area();
        let width = area
            .width
            .saturating_sub(4)
            .clamp(24, 110)
            .min(area.width.saturating_sub(2));
        let height = area.height.saturating_sub(2).max(8).min(area.height);
        let x = area.x + area.width.saturating_sub(width) / 2;
        let y = area.y + area.height.saturating_sub(height) / 2;
        let modal = Rect::new(x, y, width, height);
        frame.render_widget(Clear, modal);
        let Some(overlay) = self.overlay.as_mut() else {
            return;
        };
        let (prefix, title) = match &overlay.kind {
            OverlayKind::Output { title, .. } => (" Tool output: ", title.clone()),
            OverlayKind::Diff { .. } => (" Changes: ", "read-only Git preview".to_string()),
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(theme.accent())
            .title(Line::from(vec![
                Span::styled(prefix, theme.accent_bold()),
                Span::styled(title, theme.bold()),
                Span::styled(" ", theme.dim()),
            ]));
        let inner = block.inner(modal).inner(Margin {
            horizontal: 1,
            vertical: 0,
        });
        frame.render_widget(block, modal);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let lines: Vec<Line<'static>> = match &overlay.kind {
            OverlayKind::Output { content, .. } => {
                if content.is_empty() {
                    vec![Line::from(Span::styled("(no output)", theme.dim()))]
                } else {
                    content
                        .lines()
                        .map(|line| Line::from(line.to_string()))
                        .collect()
                }
            }
            OverlayKind::Diff {
                summary,
                diff,
                parsed,
                notice,
            } => render_diff_lines(
                summary,
                diff,
                parsed,
                notice.as_deref(),
                inner.width,
                &theme,
            ),
        };
        let paragraph = Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false });
        let max_scroll = paragraph
            .line_count(inner.width)
            .saturating_sub(inner.height as usize);
        overlay.scroll = overlay.scroll.min(max_scroll);
        frame.render_widget(
            paragraph.scroll((overlay.scroll.min(u16::MAX as usize) as u16, 0)),
            inner,
        );
    }

    fn draw_welcome_panel(&self, frame: &mut Frame, area: Rect) {
        let theme = self.theme;
        if area.width == 0 || area.height == 0 {
            return;
        }
        let width = area.width.min(94);
        let x = area.x + area.width.saturating_sub(width) / 2;
        let top = area.y + (area.height.saturating_sub(13) / 3).min(3);
        let header_lines = vec![
            Line::from(vec![
                Span::styled("◆ ", theme.accent_bold()),
                Span::styled("Harness", theme.heading()),
                Span::styled(format!("  v{}", self.version), theme.dim()),
            ]),
            Line::from(Span::styled(
                "A focused coding agent for your terminal.",
                theme.dim(),
            )),
            Line::from(""),
            Line::from(Span::styled("─".repeat(width as usize), theme.faint())),
            Line::from(""),
        ];
        let available_header = area.y + area.height - top;
        let header_height = (header_lines.len() as u16).min(available_header);
        if header_height > 0 {
            frame.render_widget(
                Paragraph::new(Text::from(header_lines)),
                Rect::new(x, top, width, header_height),
            );
        }
        let sections_y = top.saturating_add(5);
        let area_bottom = area.y + area.height;
        if sections_y >= area_bottom {
            return;
        }
        let sections = Rect::new(x, sections_y, width, area_bottom - sections_y);
        let value_budget = if width >= 72 {
            ((width as usize * 44) / 100).saturating_sub(13).max(10)
        } else {
            (width as usize).saturating_sub(13).max(8)
        };
        let kv = |label: &str, value: String, style: Style| -> Line<'static> {
            Line::from(vec![
                Span::styled(format!("  {label:<9}"), theme.dim()),
                Span::styled(truncate_chars(&value, value_budget), style),
            ])
        };
        let workspace = vec![
            Line::from(Span::styled("Workspace", theme.heading())),
            kv(
                "project",
                self.project_root.display().to_string(),
                Style::default(),
            ),
            kv("provider", self.provider.clone(), Style::default()),
            kv("model", self.model.clone(), theme.bold()),
            kv("session", self.session_id.clone(), theme.dim()),
            kv("tools", self.tools.clone(), theme.dim()),
        ];
        let cmd = |name: &str, description: &str| -> Line<'static> {
            Line::from(vec![
                Span::styled(format!("  {name:<11}"), theme.accent()),
                Span::styled(description.to_string(), theme.dim()),
            ])
        };
        let start = vec![
            Line::from(Span::styled("Quick start", theme.heading())),
            Line::from("  Ask Harness to inspect code, fix a bug, or plan a change."),
            Line::from(""),
            cmd("/help", "commands and keys"),
            cmd("/diff", "review working-tree changes"),
            cmd("/plan", "show the active plan"),
            Line::from(""),
            Line::from(Span::styled(
                "  Enter send  ·  Shift+Enter newline  ·  Ctrl+C cancel",
                theme.dim(),
            )),
        ];
        if width >= 72 {
            let columns =
                Layout::horizontal([Constraint::Percentage(44), Constraint::Percentage(56)])
                    .split(sections);
            frame.render_widget(
                Paragraph::new(Text::from(workspace)).wrap(Wrap { trim: false }),
                columns[0],
            );
            frame.render_widget(
                Paragraph::new(Text::from(start)).wrap(Wrap { trim: false }),
                columns[1],
            );
        } else {
            let mut stacked = workspace;
            stacked.push(Line::from(""));
            stacked.extend(start);
            frame.render_widget(
                Paragraph::new(Text::from(stacked)).wrap(Wrap { trim: false }),
                sections,
            );
        }
    }

    fn draw_header(&self, frame: &mut Frame, area: Rect) {
        let theme = self.theme;
        let left = Line::from(vec![
            Span::styled("◆ ", theme.accent_bold()),
            Span::styled("Harness", theme.bold()),
            Span::styled("  ", theme.faint()),
            Span::styled(self.project_label.clone(), theme.dim()),
        ]);
        let right_plain = format!("{} / {}", self.provider, self.model);
        let right_width = right_plain.chars().count() as u16;
        if area.width >= 48 && right_width.saturating_add(24) <= area.width {
            let columns = Layout::horizontal([Constraint::Min(0), Constraint::Length(right_width)])
                .split(area);
            frame.render_widget(Paragraph::new(left), columns[0]);
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(self.provider.clone(), theme.dim()),
                    Span::styled(" / ", theme.faint()),
                    Span::styled(self.model.clone(), theme.accent()),
                ]))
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
                Span::styled(
                    if self.cancelling {
                        "Cancelling".to_string()
                    } else {
                        self.busy_label.clone()
                    },
                    theme.bold(),
                ),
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
            let hint = if self.unseen_lines > 0 {
                format!(
                    " ↓ {} new line(s) below  ·  Ctrl+End jump to latest  ·  PgUp/PgDn scroll",
                    self.unseen_lines
                )
            } else if footer.width >= 88 {
                " Enter send  ·  Shift+Enter newline  ·  Ctrl+O output  ·  /diff changes  ·  /help  ·  Ctrl+C quit".to_string()
            } else if footer.width >= 52 {
                " Enter send  ·  Shift+Enter newline  ·  /help  ·  Ctrl+C quit".to_string()
            } else {
                " Enter send  ·  /help  ·  Ctrl+C quit".to_string()
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(hint, theme.dim()))),
                footer,
            );
        }
    }

    fn draw_approval(&mut self, frame: &mut Frame) {
        let Some(pending) = &self.pending_approval else {
            return;
        };
        let tool = pending.tool.clone();
        let reason = pending.reason.clone();
        let command = pending.command.clone();
        let preview = pending.preview.clone();
        let scope_label = pending.scope_label.clone();
        let theme = self.theme;
        let area = frame.area();
        let width = area
            .width
            .saturating_sub(4)
            .clamp(36, 104)
            .min(area.width.saturating_sub(2));
        let max_height = area.height.saturating_sub(2).max(8).min(area.height);

        let question = if command.is_some() {
            "Would you like to run the following command?"
        } else {
            "Would you like to run the following tool?"
        };
        let mut body: Vec<Line<'static>> = vec![
            Line::from(Span::styled(question, theme.bold())),
            Line::from(""),
            Line::from(vec![
                Span::styled("Environment: ", theme.bold()),
                Span::styled("local", Style::default()),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled("Reason: ", theme.bold()),
                Span::styled(reason, Style::default()),
            ]),
            Line::from(""),
        ];
        if let Some(command) = &command {
            let mut lines = command.lines();
            match lines.next() {
                Some(first) => {
                    let mut words = first.splitn(2, char::is_whitespace);
                    let program = words.next().unwrap_or_default();
                    let rest = words.next().unwrap_or_default();
                    let mut spans = vec![
                        Span::styled("$ ", theme.dim()),
                        Span::styled(program.to_string(), theme.accent()),
                    ];
                    if !rest.is_empty() {
                        spans.push(Span::raw(" "));
                        spans.push(Span::styled(rest.to_string(), Style::default()));
                    }
                    body.push(Line::from(spans));
                }
                None => body.push(Line::from(vec![
                    Span::styled("$ ", theme.dim()),
                    Span::from(""),
                ])),
            }
            for line in lines {
                body.push(Line::from(Span::styled(
                    format!("  {line}"),
                    Style::default(),
                )));
            }
        } else if preview.is_empty() {
            body.push(Line::from(Span::styled(
                format!("{tool} (no operation details provided)"),
                theme.dim(),
            )));
        } else {
            for part in preview.lines() {
                body.push(Line::from(Span::styled(part.to_string(), Style::default())));
            }
        }
        body.push(Line::from(""));
        let options = [
            "1. Yes, proceed (y)".to_string(),
            format!("2. Yes, and don't ask again for {scope_label} (p)"),
            "3. No, and tell Harness what to do differently (esc)".to_string(),
        ];
        for (index, option) in options.iter().enumerate() {
            let style = if index == self.approval_selected {
                theme.accent_bold()
            } else {
                Style::default()
            };
            body.push(Line::from(Span::styled(option.clone(), style)));
        }
        body.push(Line::from(""));
        body.push(Line::from(Span::styled(
            "Press enter to confirm or esc to cancel",
            theme.dim(),
        )));

        let inner_width = width.saturating_sub(2).max(1);
        let content_lines = Paragraph::new(Text::from(body.clone()))
            .wrap(Wrap { trim: false })
            .line_count(inner_width) as u16;
        let height = (content_lines + 2)
            .clamp(10, 24)
            .min(max_height)
            .min(area.height);
        let x = area.x + area.width.saturating_sub(width) / 2;
        let y = area.y + area.height.saturating_sub(height) / 2;
        let modal = Rect::new(x, y, width, height);
        frame.render_widget(Clear, modal);
        frame.render_widget(Block::default().style(theme.panel_bg()), modal);
        let inner = modal.inner(Margin {
            horizontal: 1,
            vertical: 1,
        });
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let paragraph = Paragraph::new(Text::from(body)).wrap(Wrap { trim: false });
        let max_scroll = paragraph
            .line_count(inner.width)
            .saturating_sub(inner.height as usize);
        self.approval_scroll = self.approval_scroll.min(max_scroll);
        frame.render_widget(
            paragraph.scroll((self.approval_scroll.min(u16::MAX as usize) as u16, 0)),
            inner,
        );
    }

    #[cfg(test)]
    fn has_pending_approval(&self) -> bool {
        self.pending_approval.is_some()
    }
}

fn render_edit_lines(diff: &str, parsed: &[DiffLine], theme: &Theme) -> Vec<Line<'static>> {
    if parsed.is_empty() {
        return diff
            .lines()
            .map(|line| Line::from(Span::styled(line.to_string(), theme.dim())))
            .collect();
    }

    let mut lines = Vec::new();
    let mut block_start = 0usize;
    let mut index = 0usize;
    while index <= parsed.len() {
        let is_boundary = index == parsed.len()
            || (index > block_start && is_diff_file_header(&parsed[index].text));
        if !is_boundary {
            index += 1;
            continue;
        }
        if index > block_start {
            if !lines.is_empty() {
                lines.push(Line::from(""));
            }
            lines.extend(render_edit_block(&parsed[block_start..index], theme));
        }
        block_start = index;
        index += 1;
    }
    lines
}

fn is_diff_file_header(text: &str) -> bool {
    text.starts_with("diff --git ")
        || text.starts_with("diff --cc ")
        || text.starts_with("diff --combined ")
}

fn render_edit_block(block: &[DiffLine], theme: &Theme) -> Vec<Line<'static>> {
    let mut path: Option<String> = None;
    let mut old_path: Option<String> = None;
    let mut added = 0usize;
    let mut removed = 0usize;
    for line in block {
        if let Some(rest) = line.text.strip_prefix("+++ ") {
            if rest.trim() != "/dev/null" {
                path = Some(clean_diff_path(rest.trim()));
            }
        } else if let Some(rest) = line.text.strip_prefix("--- ") {
            if rest.trim() != "/dev/null" {
                old_path = Some(clean_diff_path(rest.trim()));
            }
        }
        match line.kind {
            DiffLineKind::Added => added += 1,
            DiffLineKind::Removed => removed += 1,
            _ => {}
        }
    }
    let path = path
        .or(old_path)
        .or_else(|| {
            block
                .iter()
                .find(|line| is_diff_file_header(&line.text))
                .and_then(|line| line.text.split(" b/").nth(1).map(ToOwned::to_owned))
        })
        .unwrap_or_else(|| "file".to_string());

    let mut lines = vec![Line::from(vec![
        Span::styled("• ", theme.bullet()),
        Span::styled("Edited ", Style::default()),
        Span::styled(path, theme.bold()),
        Span::styled(format!(" (+{added}"), theme.success()),
        Span::styled(format!(" -{removed}"), theme.error()),
        Span::styled(")", theme.dim()),
    ])];

    for line in block {
        match line.kind {
            DiffLineKind::Added | DiffLineKind::Removed | DiffLineKind::Context => {
                let style = match line.kind {
                    DiffLineKind::Added => theme.diff_added(),
                    DiffLineKind::Removed => theme.diff_removed(),
                    _ => Style::default(),
                };
                let number = match line.kind {
                    DiffLineKind::Removed => line.old_line.or(line.new_line),
                    _ => line.new_line.or(line.old_line),
                };
                let number = number
                    .map(|value| format!("{value:>4} "))
                    .unwrap_or_else(|| "     ".to_string());
                lines.push(Line::from(vec![
                    Span::styled(number, theme.dim()),
                    Span::styled(line.text.clone(), style),
                ]));
            }
            DiffLineKind::Meta if line.text.starts_with("Binary files ") => {
                lines.push(Line::from(Span::styled(
                    format!("     {}", line.text),
                    theme.dim(),
                )));
            }
            _ => {}
        }
    }
    lines
}

fn clean_diff_path(path: &str) -> String {
    let path = path.split('\t').next().unwrap_or(path);
    path.strip_prefix("a/")
        .or_else(|| path.strip_prefix("b/"))
        .unwrap_or(path)
        .to_string()
}

fn render_diff_lines(
    summary: &str,
    diff: &str,
    parsed: &[DiffLine],
    notice: Option<&str>,
    width: u16,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if summary.is_empty() {
        lines.push(Line::from(Span::styled(
            "Git changes unavailable",
            theme.warning(),
        )));
    } else {
        for (index, line) in summary.lines().enumerate() {
            let style = if index == 0 {
                theme.heading()
            } else {
                Style::default()
            };
            lines.push(Line::from(Span::styled(line.to_string(), style)));
        }
    }
    if let Some(notice) = notice {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("Note: {notice}"),
            theme.warning(),
        )));
    }
    if diff.trim().is_empty() {
        return lines;
    }
    lines.push(Line::from(""));
    if parsed.is_empty() {
        for raw in diff.lines() {
            lines.push(Line::from(raw.to_string()));
        }
        return lines;
    }
    let show_numbers = width >= 64;
    for line in parsed {
        let style = match line.kind {
            DiffLineKind::File => theme.accent_bold(),
            DiffLineKind::Hunk => theme.warning(),
            DiffLineKind::Added => theme.diff_added(),
            DiffLineKind::Removed => theme.diff_removed(),
            DiffLineKind::Context => Style::default(),
            DiffLineKind::Meta => theme.dim(),
        };
        let mut spans = Vec::new();
        if show_numbers
            && matches!(
                line.kind,
                DiffLineKind::Added | DiffLineKind::Removed | DiffLineKind::Context
            )
        {
            let old = line
                .old_line
                .map(|number| number.to_string())
                .unwrap_or_default();
            let new = line
                .new_line
                .map(|number| number.to_string())
                .unwrap_or_default();
            spans.push(Span::styled(format!("{old:>5} {new:>5} "), theme.dim()));
        }
        spans.push(Span::styled(line.text.clone(), style));
        lines.push(Line::from(spans));
    }
    lines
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

fn format_tool_arguments(name: &str, arguments: &str) -> String {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(arguments) else {
        return truncate_chars(&arguments.replace('\n', " ↵ "), 120);
    };
    let text = |key: &str| value.get(key).and_then(|value| value.as_str());
    let summary = match name {
        "shell" => text("command").map(|command| format!("$ {}", command.replace('\n', " ↵ "))),
        "read_file" => text("path").map(|path| path.to_string()),
        "remember" => text("content").map(|content| content.replace('\n', " ↵ ")),
        "browser" => text("action").map(|action| {
            let mut summary = action.to_string();
            if let Some(url) = text("url") {
                summary.push(' ');
                summary.push_str(url);
            } else if let Some(selector) = text("selector") {
                summary.push(' ');
                summary.push_str(selector);
            } else if let Some(path) = text("path") {
                summary.push(' ');
                summary.push_str(path);
            }
            summary
        }),
        "update_plan" => value
            .get("steps")
            .and_then(|steps| steps.as_array())
            .map(|steps| format!("{} step(s)", steps.len())),
        _ => None,
    };
    match summary {
        Some(summary) => truncate_chars(&summary, 120),
        None => truncate_chars(&arguments.replace('\n', " ↵ "), 120),
    }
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
                Entry::Edit { diff, .. } => output.push_str(diff),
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
    fn approval_modal_routes_choices_and_keys() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        let (tx, rx) = std::sync::mpsc::channel();
        app.on_event(TuiEvent::Approval {
            tool: "shell".to_string(),
            reason: "Do you want to allow `echo` to run?".to_string(),
            command: Some("echo hi".to_string()),
            preview: String::new(),
            scope_label: "commands that start with `echo hi`".to_string(),
            respond: tx,
        });
        assert!(app.has_pending_approval());
        app.handle_key(key(KeyCode::Char('y')));
        assert_eq!(rx.try_recv(), Ok(ApprovalResponse::AllowOnce));
        assert!(!app.has_pending_approval());

        let (tx, rx) = std::sync::mpsc::channel();
        app.on_event(TuiEvent::Approval {
            tool: "shell".to_string(),
            reason: "Do you want to allow `rm` to run?".to_string(),
            command: Some("rm -rf".to_string()),
            preview: String::new(),
            scope_label: "commands that start with `rm -rf`".to_string(),
            respond: tx,
        });
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(rx.try_recv(), Ok(ApprovalResponse::Deny));
        assert!(!app.has_pending_approval());

        let (tx, rx) = std::sync::mpsc::channel();
        app.on_event(TuiEvent::Approval {
            tool: "shell".to_string(),
            reason: "Do you want to allow `ls` to run?".to_string(),
            command: Some("ls".to_string()),
            preview: String::new(),
            scope_label: "commands that start with `ls`".to_string(),
            respond: tx,
        });
        app.handle_key(key(KeyCode::Char('p')));
        assert_eq!(rx.try_recv(), Ok(ApprovalResponse::AllowAlways));
        assert!(!app.has_pending_approval());

        let (tx, rx) = std::sync::mpsc::channel();
        app.on_event(TuiEvent::Approval {
            tool: "shell".to_string(),
            reason: "Do you want to allow `ls` to run?".to_string(),
            command: Some("ls".to_string()),
            preview: String::new(),
            scope_label: "commands that start with `ls`".to_string(),
            respond: tx,
        });
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(rx.try_recv(), Ok(ApprovalResponse::AllowAlways));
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

    #[test]
    fn ctrl_c_during_busy_requests_cancellation_once() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        app.start_busy("Thinking");
        assert_eq!(app.handle_key(ctrl(KeyCode::Char('c'))), UiAction::Cancel);
        assert!(app.is_busy());
        assert!(app.hint.is_some());
        assert_eq!(app.handle_key(ctrl(KeyCode::Char('c'))), UiAction::None);
        assert!(!app.should_quit());
        app.on_event(TuiEvent::Idle);
        assert!(!app.is_busy());
        assert!(!app.cancelling);
    }

    #[test]
    fn ctrl_o_opens_scrollable_tool_output_overlay() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        app.on_event(TuiEvent::ToolCall {
            name: "shell".to_string(),
            arguments: "{\"command\":\"seq 1 30\"}".to_string(),
        });
        let output = (1..=30)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.on_event(TuiEvent::ToolResult {
            name: "shell".to_string(),
            ok: true,
            text: output,
        });
        assert_eq!(app.handle_key(ctrl(KeyCode::Char('o'))), UiAction::None);
        assert!(app.overlay.is_some());
        let screen = render_screen(&mut app, 80, 20);
        assert!(screen.contains("Tool output:"));
        assert!(screen.contains("shell"));
        assert!(screen.contains("line 1"));

        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Down));
        let _ = render_screen(&mut app, 80, 20);
        assert_eq!(app.overlay.as_ref().unwrap().scroll, 2);

        app.handle_key(key(KeyCode::Esc));
        assert!(app.overlay.is_none());
        let screen = render_screen(&mut app, 80, 20);
        assert!(screen.contains("shell"));
        assert!(screen.contains("done"));
    }

    #[test]
    fn edit_diff_renders_inline_with_counts() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        app.on_event(TuiEvent::ToolCall {
            name: "shell".to_string(),
            arguments: "{\"command\":\"sed -i ...\"}".to_string(),
        });
        app.on_event(TuiEvent::ToolResult {
            name: "shell".to_string(),
            ok: true,
            text: "exit code: 0".to_string(),
        });
        app.on_event(TuiEvent::Edit(
            "\
diff --git a/README.md b/README.md
index 1111111..2222222 100644
--- a/README.md
+++ b/README.md
@@ -1,2 +1,2 @@
-# Harness
+# Welcome to Harness
 A light weight agentic Harness
"
            .to_string(),
        ));
        app.on_event(TuiEvent::Idle);
        let screen = render_screen(&mut app, 100, 24);
        assert!(screen.contains("Edited README.md"));
        assert!(screen.contains("(+1 -1)"));
        assert!(screen.contains("-# Harness"));
        assert!(screen.contains("+# Welcome to Harness"));
        assert!(!screen.contains("diff --git"));
    }

    #[test]
    fn slash_diff_opens_read_only_changes_overlay() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        app.composer.insert_str("/diff");
        assert_eq!(
            app.handle_key(key(KeyCode::Enter)),
            UiAction::Command("/diff".to_string())
        );
        assert!(app.is_busy());

        let filler = (1..=30)
            .map(|n| format!(" filler context {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.on_event(TuiEvent::Changes(ChangeSet {
            summary: "Changed files (read-only preview; staged and unstaged):\n M src/lib.rs"
                .to_string(),
            diff: format!(
                "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,2 +1,2 @@
-old line
+new line
 context line
{filler}
"
            ),
            notice: Some("Untracked files are not shown in the diff.".to_string()),
            in_repository: true,
        }));
        app.on_event(TuiEvent::Idle);
        let screen = render_screen(&mut app, 100, 24);
        assert!(screen.contains("Changes:"));
        assert!(screen.contains("read-only Git preview"));
        assert!(screen.contains("src/lib.rs"));
        assert!(screen.contains("+new line"));
        assert!(screen.contains("Untracked files"));
        assert!(screen.contains("Note:"));

        app.handle_key(key(KeyCode::Down));
        let _ = render_screen(&mut app, 100, 24);
        assert_eq!(app.overlay.as_ref().unwrap().scroll, 1);
        app.handle_key(key(KeyCode::Esc));
        assert!(app.overlay.is_none());
    }

    #[test]
    fn approval_overlay_matches_permission_prompt_and_selection() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        let (tx, rx) = std::sync::mpsc::channel();
        app.on_event(TuiEvent::Approval {
            tool: "shell".to_string(),
            reason: "Do you want to allow `ls` to run inside the project sandbox?".to_string(),
            command: Some("ls C:\\Users\\Lakshwin".to_string()),
            preview: String::new(),
            scope_label: "commands that start with `ls C:\\Users\\Lakshwin`".to_string(),
            respond: tx,
        });
        let screen = render_screen(&mut app, 100, 24);
        assert!(screen.contains("Would you like to run the following command?"));
        assert!(screen.contains("Environment: local"));
        assert!(screen.contains("Reason: Do you want to allow `ls`"));
        assert!(screen.contains("$ ls"));
        assert!(screen.contains("1. Yes, proceed (y)"));
        assert!(screen.contains("2. Yes, and don't ask again for commands that start with"));
        assert!(screen.contains("3. No, and tell Harness what to do differently (esc)"));
        assert!(screen.contains("Press enter to confirm or esc to cancel"));
        assert!(rx.try_recv().is_err());

        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.approval_selected, 1);
        let _ = render_screen(&mut app, 100, 24);
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(rx.try_recv(), Ok(ApprovalResponse::AllowAlways));
        assert!(!app.has_pending_approval());
    }

    #[test]
    fn approval_overlay_scrolls_long_details() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        let preview = (1..=30)
            .map(|n| format!("detail line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (tx, rx) = std::sync::mpsc::channel();
        app.on_event(TuiEvent::Approval {
            tool: "remember".to_string(),
            reason: "Do you want to allow Harness to update the project memory?".to_string(),
            command: None,
            preview,
            scope_label: "`remember` calls with these arguments".to_string(),
            respond: tx,
        });
        let screen = render_screen(&mut app, 80, 14);
        assert!(screen.contains("Would you like to run the following tool?"));
        assert!(screen.contains("detail line 1"));
        assert!(!screen.contains("detail line 30"));
        assert!(rx.try_recv().is_err());

        app.handle_key(key(KeyCode::End));
        let screen = render_screen(&mut app, 80, 14);
        assert!(screen.contains("detail line 30"));
        app.handle_key(key(KeyCode::Char('y')));
        assert_eq!(rx.try_recv(), Ok(ApprovalResponse::AllowOnce));
        assert!(!app.has_pending_approval());
    }

    #[test]
    fn scrolling_up_keeps_view_anchored_and_counts_unseen_lines() {
        let mut app = App::new(test_info());
        app.on_event(ready_event());
        let initial = (1..=40)
            .map(|n| format!("initial line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.on_event(TuiEvent::AssistantText(initial));
        let _ = render_screen(&mut app, 80, 20);
        assert!(app.last_max_scroll > 0);
        app.handle_key(key(KeyCode::PageUp));
        let offset = app.scroll_offset;
        assert!(offset > 0);

        let added = (1..=20)
            .map(|n| format!("new line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.on_event(TuiEvent::AssistantText(added));
        let screen = render_screen(&mut app, 80, 20);
        assert!(app.scroll_offset > offset);
        assert!(app.unseen_lines > 0);
        assert!(screen.contains("new line(s) below"));

        app.handle_key(ctrl(KeyCode::End));
        assert_eq!(app.scroll_offset, 0);
        assert_eq!(app.unseen_lines, 0);
        let screen = render_screen(&mut app, 80, 20);
        assert!(screen.contains("new line 20"));
    }
}
