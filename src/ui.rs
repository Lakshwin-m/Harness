use std::io::Write;
use std::sync::{Mutex, MutexGuard};

use serde_json::Value;

use crate::agent::AgentUi;
use crate::plan::{Plan, StepStatus};

const RESET: &str = "\x1b[0m";
const BULLET: &str = "• ";
const QUOTE_BAR: &str = "│ ";
const RULE_WIDTH: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrefixDecision {
    NeedMore,
    Normal,
    Fence,
    Heading,
    Bullet,
    Ordered,
    Quote,
}

pub struct MarkdownStream<W: Write> {
    writer: W,
    color: bool,
    at_line_start: bool,
    prefix_buf: String,
    pending_star: bool,
    pending_backslash: bool,
    bold: bool,
    inline_code: bool,
    heading: bool,
    quote: bool,
    in_fence: bool,
    fence_skip_line: bool,
    line_open: bool,
    out: String,
}

impl<W: Write> MarkdownStream<W> {
    pub fn new(writer: W, color: bool) -> Self {
        Self {
            writer,
            color,
            at_line_start: true,
            prefix_buf: String::new(),
            pending_star: false,
            pending_backslash: false,
            bold: false,
            inline_code: false,
            heading: false,
            quote: false,
            in_fence: false,
            fence_skip_line: false,
            line_open: false,
            out: String::new(),
        }
    }

    pub fn into_inner(self) -> W {
        self.writer
    }

    pub fn push(&mut self, text: &str) {
        self.out.clear();
        for ch in text.chars() {
            self.push_char(ch);
        }
        self.flush_out();
    }

    pub fn finish(&mut self) {
        self.out.clear();
        if self.in_fence {
            if !self.fence_skip_line && !self.prefix_buf.is_empty() {
                let line = std::mem::take(&mut self.prefix_buf);
                self.emit_code_line(&line);
            }
        } else if self.at_line_start && !self.prefix_buf.is_empty() {
            let buffer = std::mem::take(&mut self.prefix_buf);
            if is_rule_line(buffer.trim()) {
                self.emit_rule();
                self.out.push('\n');
                self.line_open = false;
            } else {
                self.at_line_start = false;
                self.feed_inline_str(&buffer);
                self.finish_line();
            }
        } else {
            self.flush_pending_inline();
            self.reset_line_style();
            if self.line_open {
                self.out.push('\n');
                self.line_open = false;
            }
        }
        self.reset_all();
        self.flush_out();
    }

    pub fn write_block(&mut self, text: &str) {
        self.out.clear();
        self.out.push_str(text);
        self.out.push('\n');
        self.flush_out();
        self.at_line_start = true;
        self.line_open = false;
        self.prefix_buf.clear();
    }

    fn flush_out(&mut self) {
        if self.out.is_empty() {
            return;
        }
        let _ = self.writer.write_all(self.out.as_bytes());
        let _ = self.writer.flush();
        self.out.clear();
    }

    fn reset_all(&mut self) {
        self.at_line_start = true;
        self.prefix_buf.clear();
        self.pending_star = false;
        self.pending_backslash = false;
        self.bold = false;
        self.inline_code = false;
        self.heading = false;
        self.quote = false;
        self.in_fence = false;
        self.fence_skip_line = false;
        self.line_open = false;
    }

    fn reset_line_style(&mut self) {
        if self.color && (self.heading || self.quote || self.bold || self.inline_code) {
            self.out.push_str(RESET);
        }
    }

    fn clear_line_flags(&mut self) {
        self.bold = false;
        self.inline_code = false;
        self.heading = false;
        self.quote = false;
    }

    fn apply_style(&mut self) {
        if !self.color {
            return;
        }
        self.out.push_str(RESET);
        let mut codes: Vec<&str> = Vec::new();
        if self.heading {
            codes.push("1;36");
        } else if self.quote {
            codes.push("2");
        }
        if self.bold {
            codes.push("1");
        }
        if self.inline_code {
            codes.push("36");
        }
        if !codes.is_empty() {
            self.out.push_str("\x1b[");
            self.out.push_str(&codes.join(";"));
            self.out.push('m');
        }
    }

    fn emit_char(&mut self, ch: char) {
        self.out.push(ch);
        self.line_open = true;
    }

    fn emit_visible_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.out.push_str(text);
        self.line_open = true;
    }

    fn emit_prefix(&mut self, code: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.color {
            self.out.push_str("\x1b[");
            self.out.push_str(code);
            self.out.push('m');
            self.out.push_str(text);
            self.out.push_str(RESET);
        } else {
            self.out.push_str(text);
        }
        self.line_open = true;
    }

    fn push_char(&mut self, ch: char) {
        if self.in_fence {
            self.push_fence_char(ch);
        } else if self.at_line_start {
            self.push_line_start_char(ch);
        } else if ch == '\n' {
            self.finish_line();
        } else {
            self.push_inline_char(ch);
        }
    }

    fn push_line_start_char(&mut self, ch: char) {
        if ch == '\n' {
            let buffer = std::mem::take(&mut self.prefix_buf);
            if is_rule_line(buffer.trim()) {
                self.emit_rule();
                self.out.push('\n');
                self.line_open = false;
                self.at_line_start = true;
                self.clear_line_flags();
            } else {
                self.at_line_start = false;
                self.feed_inline_str(&buffer);
                self.finish_line();
            }
            return;
        }
        self.prefix_buf.push(ch);
        match classify_prefix(&self.prefix_buf) {
            PrefixDecision::NeedMore => {}
            PrefixDecision::Normal => {
                let buffer = std::mem::take(&mut self.prefix_buf);
                self.at_line_start = false;
                self.feed_inline_str(&buffer);
            }
            PrefixDecision::Fence => {
                self.prefix_buf.clear();
                self.at_line_start = false;
                self.in_fence = true;
                self.fence_skip_line = true;
            }
            PrefixDecision::Heading => {
                self.prefix_buf.clear();
                self.at_line_start = false;
                self.heading = true;
                self.apply_style();
            }
            PrefixDecision::Bullet => {
                let indent = leading_spaces(&self.prefix_buf);
                self.prefix_buf.clear();
                self.at_line_start = false;
                self.emit_visible_str(&" ".repeat(indent));
                self.emit_prefix("36", BULLET);
            }
            PrefixDecision::Ordered => {
                let indent = leading_spaces(&self.prefix_buf);
                let trimmed = self.prefix_buf.trim_start_matches(' ');
                let marker_end = trimmed.find(' ').unwrap_or(trimmed.len().saturating_sub(1));
                let marker = trimmed[..marker_end.min(trimmed.len())].to_string();
                self.prefix_buf.clear();
                self.at_line_start = false;
                self.emit_visible_str(&" ".repeat(indent));
                self.emit_prefix("36", &marker);
                self.emit_visible_str(" ");
            }
            PrefixDecision::Quote => {
                let indent = leading_spaces(&self.prefix_buf);
                let content_start = indent + 1;
                let remainder_start =
                    if self.prefix_buf.as_bytes().get(content_start) == Some(&b' ') {
                        content_start + 1
                    } else {
                        content_start
                    };
                let remainder =
                    self.prefix_buf[remainder_start.min(self.prefix_buf.len())..].to_string();
                self.prefix_buf.clear();
                self.at_line_start = false;
                self.emit_visible_str(&" ".repeat(indent));
                self.quote = true;
                self.apply_style();
                self.emit_visible_str(QUOTE_BAR);
                self.feed_inline_str(&remainder);
            }
        }
    }

    fn finish_line(&mut self) {
        self.flush_pending_inline();
        self.reset_line_style();
        self.clear_line_flags();
        self.out.push('\n');
        self.line_open = false;
        self.at_line_start = true;
    }

    fn push_inline_char(&mut self, ch: char) {
        if self.inline_code {
            if ch == '`' {
                self.inline_code = false;
                self.apply_style();
            } else {
                self.emit_char(ch);
            }
            return;
        }
        if self.pending_backslash {
            self.pending_backslash = false;
            if is_markdown_punctuation(ch) {
                self.emit_char(ch);
                return;
            }
            self.emit_char('\\');
        }
        if self.pending_star {
            if ch == '*' {
                self.pending_star = false;
                self.bold = !self.bold;
                self.apply_style();
                return;
            }
            self.pending_star = false;
            self.emit_char('*');
        }
        match ch {
            '*' => self.pending_star = true,
            '\\' => self.pending_backslash = true,
            '`' => {
                self.inline_code = true;
                self.apply_style();
            }
            _ => self.emit_char(ch),
        }
    }

    fn feed_inline_str(&mut self, text: &str) {
        for ch in text.chars() {
            self.push_inline_char(ch);
        }
    }

    fn flush_pending_inline(&mut self) {
        let pending_star = self.pending_star;
        let pending_backslash = self.pending_backslash;
        self.pending_star = false;
        self.pending_backslash = false;
        if pending_star {
            self.emit_char('*');
        }
        if pending_backslash {
            self.emit_char('\\');
        }
    }

    fn push_fence_char(&mut self, ch: char) {
        if self.fence_skip_line {
            if ch == '\n' {
                self.fence_skip_line = false;
                self.prefix_buf.clear();
                self.at_line_start = true;
                self.line_open = false;
            }
            return;
        }
        if ch == '\n' {
            let line = std::mem::take(&mut self.prefix_buf);
            if line.trim_start().starts_with("```") {
                self.in_fence = false;
                self.at_line_start = true;
                self.line_open = false;
            } else {
                self.emit_code_line(&line);
            }
            return;
        }
        self.prefix_buf.push(ch);
    }

    fn emit_code_line(&mut self, line: &str) {
        if !line.is_empty() {
            self.emit_prefix("36", line);
        }
        self.out.push('\n');
        self.line_open = false;
        self.at_line_start = true;
        self.prefix_buf.clear();
    }

    fn emit_rule(&mut self) {
        let rule = "─".repeat(RULE_WIDTH);
        self.emit_prefix("2", &rule);
    }
}

fn classify_prefix(buffer: &str) -> PrefixDecision {
    let trimmed = buffer.trim_start_matches(' ');
    let indent = buffer.len().saturating_sub(trimmed.len());
    if indent > 8 {
        return PrefixDecision::Normal;
    }
    if trimmed.is_empty() {
        return PrefixDecision::NeedMore;
    }
    if trimmed.starts_with("```") {
        return PrefixDecision::Fence;
    }
    if trimmed == "`" || trimmed == "``" {
        return PrefixDecision::NeedMore;
    }
    if indent == 0 && trimmed.starts_with('#') {
        let hashes = trimmed.chars().take_while(|ch| *ch == '#').count();
        if hashes <= 6 {
            return match trimmed.chars().nth(hashes) {
                None => PrefixDecision::NeedMore,
                Some(' ') => PrefixDecision::Heading,
                Some(_) => PrefixDecision::Normal,
            };
        }
        return PrefixDecision::Normal;
    }
    let first = trimmed.chars().next().unwrap_or_default();
    if matches!(first, '-' | '+' | '*') {
        return match trimmed.chars().nth(1) {
            None => PrefixDecision::NeedMore,
            Some(' ') => PrefixDecision::Bullet,
            Some(_) => {
                if is_rule_candidate(trimmed) {
                    PrefixDecision::NeedMore
                } else {
                    PrefixDecision::Normal
                }
            }
        };
    }
    if is_rule_candidate(trimmed) {
        return PrefixDecision::NeedMore;
    }
    if first.is_ascii_digit() {
        return classify_ordered(trimmed);
    }
    if first == '>' {
        return if trimmed.len() == 1 {
            PrefixDecision::NeedMore
        } else {
            PrefixDecision::Quote
        };
    }
    PrefixDecision::Normal
}

fn classify_ordered(trimmed: &str) -> PrefixDecision {
    let mut chars = trimmed.chars().peekable();
    let mut digits = 0usize;
    while chars.peek().is_some_and(|ch| ch.is_ascii_digit()) {
        chars.next();
        digits += 1;
        if digits > 9 {
            return PrefixDecision::Normal;
        }
    }
    match chars.next() {
        None => PrefixDecision::NeedMore,
        Some('.' | ')') => match chars.next() {
            None => PrefixDecision::NeedMore,
            Some(' ') => PrefixDecision::Ordered,
            Some(_) => PrefixDecision::Normal,
        },
        Some(_) => PrefixDecision::Normal,
    }
}

fn leading_spaces(text: &str) -> usize {
    text.chars().take_while(|ch| *ch == ' ').count()
}

fn rule_character(text: &str) -> Option<char> {
    let mut chars = text.chars().filter(|ch| !ch.is_whitespace());
    let first = chars.next()?;
    if !matches!(first, '-' | '*' | '_') {
        return None;
    }
    chars.all(|ch| ch == first).then_some(first)
}

fn is_rule_candidate(text: &str) -> bool {
    rule_character(text).is_some()
}

fn is_rule_line(text: &str) -> bool {
    text.chars().filter(|ch| !ch.is_whitespace()).count() >= 3 && rule_character(text).is_some()
}

fn is_markdown_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '\\' | '`'
            | '*'
            | '_'
            | '{'
            | '}'
            | '['
            | ']'
            | '('
            | ')'
            | '#'
            | '+'
            | '-'
            | '.'
            | '!'
            | '>'
    )
}

struct TerminalState<W: Write> {
    markdown: MarkdownStream<W>,
    started: bool,
}

pub struct TerminalUi<W: Write + Send> {
    state: Mutex<TerminalState<W>>,
    color: bool,
}

impl<W: Write + Send> TerminalUi<W> {
    pub fn new(writer: W, color: bool) -> Self {
        Self {
            state: Mutex::new(TerminalState {
                markdown: MarkdownStream::new(writer, color),
                started: false,
            }),
            color,
        }
    }

    fn lock(&self) -> MutexGuard<'_, TerminalState<W>> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}{RESET}")
        } else {
            text.to_string()
        }
    }

    fn begin_stream(state: &mut TerminalState<W>) {
        if !state.started {
            let _ = state.markdown.writer.write_all(b"\n");
            let _ = state.markdown.writer.flush();
            state.started = true;
        }
    }
}

impl<W: Write + Send> AgentUi for TerminalUi<W> {
    fn assistant_text(&self, text: &str) {
        let mut state = self.lock();
        Self::begin_stream(&mut state);
        state.markdown.push(text);
        state.markdown.finish();
        state.started = false;
    }

    fn assistant_delta(&self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let mut state = self.lock();
        Self::begin_stream(&mut state);
        state.markdown.push(delta);
    }

    fn assistant_end(&self) {
        let mut state = self.lock();
        if state.started {
            state.markdown.finish();
            state.started = false;
        }
    }

    fn plan_updated(&self, plan: &Plan) {
        let mut text = String::from("\n");
        if plan.is_empty() {
            text.push_str(&self.paint("2", "[plan]"));
            text.push_str(" cleared");
        } else {
            text.push_str(&self.paint("36", "[plan]"));
            text.push_str(&format!(
                " {}/{} done",
                plan.completed_steps(),
                plan.steps.len()
            ));
            for (index, step) in plan.steps.iter().enumerate() {
                let (marker_code, text_code) = match step.status {
                    StepStatus::Completed => ("32", "2"),
                    StepStatus::InProgress => ("33", "1"),
                    StepStatus::Pending => ("2", ""),
                };
                let marker = format!("[{}]", step.status.marker());
                let step_text = if text_code.is_empty() {
                    step.step.clone()
                } else {
                    self.paint(text_code, &step.step)
                };
                text.push_str(&format!(
                    "\n  {} {}. {}",
                    self.paint(marker_code, &marker),
                    index + 1,
                    step_text
                ));
            }
        }
        let mut state = self.lock();
        state.markdown.write_block(&text);
    }

    fn tool_call(&self, name: &str, arguments: &Value) {
        let compact = serde_json::to_string(arguments).unwrap_or_else(|_| arguments.to_string());
        let line = format!(
            "{} {} {}",
            self.paint("36", "[tool]"),
            self.paint("1", name),
            truncate_chars(&compact, 240)
        );
        let mut state = self.lock();
        state.markdown.write_block(&line);
    }

    fn tool_result(&self, name: &str, ok: bool, text: &str) {
        let line = if ok {
            format!(
                "{} {} {}",
                self.paint("32", "[ok]"),
                name,
                self.paint("2", &format!("({} chars)", text.chars().count()))
            )
        } else {
            format!(
                "{} {}: {}",
                self.paint("31", "[error]"),
                name,
                truncate_chars(text, 600)
            )
        };
        let mut state = self.lock();
        state.markdown.write_block(&line);
    }

    fn notice(&self, message: &str) {
        let line = format!("\n{} {}", self.paint("33", "[harness]"), message);
        let mut state = self.lock();
        state.markdown.write_block(&line);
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
    use std::io;
    use std::sync::Arc;

    fn render(chunks: &[&str], color: bool) -> String {
        let mut stream = MarkdownStream::new(Vec::new(), color);
        for chunk in chunks {
            stream.push(chunk);
        }
        stream.finish();
        String::from_utf8(stream.into_inner()).unwrap()
    }

    #[test]
    fn renders_bold_across_chunk_boundaries_without_markers() {
        let output = render(&["Hello **bo", "ld** world"], false);
        assert_eq!(output, "Hello bold world\n");
        assert!(!output.contains("**"));
    }

    #[test]
    fn renders_ansi_emphasis_when_color_is_enabled() {
        let output = render(&["**bold** and `code`"], true);
        assert!(output.contains("\x1b[1mbold"), "{output:?}");
        assert!(output.contains("\x1b[36mcode"), "{output:?}");
        assert!(!output.contains("**"), "{output:?}");
        assert!(!output.contains('`'), "{output:?}");
        assert!(output.ends_with("\x1b[0m\n"), "{output:?}");
    }

    #[test]
    fn renders_headings_lists_and_code_fences() {
        let output = render(
            &[
                "# Ti",
                "tle\n\n- one\n- **two**\n\n```rust\nlet x = **not bold**;\n",
                "```\nDone",
            ],
            false,
        );
        assert_eq!(
            output,
            "Title\n\n• one\n• two\n\nlet x = **not bold**;\nDone\n"
        );
    }

    #[test]
    fn handles_inline_code_and_literal_stars() {
        let output = render(&["use `foo` and 2 * 3\n"], false);
        assert_eq!(output, "use foo and 2 * 3\n");
    }

    #[test]
    fn renders_ordered_lists_quotes_and_rules() {
        let output = render(&["1. first\n> note\n---\n"], false);
        assert_eq!(
            output,
            format!("1. first\n│ note\n{}\n", "─".repeat(RULE_WIDTH))
        );
    }

    struct SharedWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn streams_visible_text_before_finish() {
        let shared = Arc::new(Mutex::new(Vec::new()));
        let mut stream = MarkdownStream::new(SharedWriter(shared.clone()), false);
        stream.push("Hel");
        assert_eq!(
            String::from_utf8(shared.lock().unwrap().clone()).unwrap(),
            "Hel"
        );
        stream.push("lo");
        stream.finish();
        assert_eq!(
            String::from_utf8(shared.lock().unwrap().clone()).unwrap(),
            "Hello\n"
        );
    }

    #[test]
    fn terminal_ui_streams_and_ends_cleanly() {
        let shared = Arc::new(Mutex::new(Vec::new()));
        let ui = TerminalUi::new(SharedWriter(shared.clone()), false);
        ui.assistant_delta("**Hel");
        ui.assistant_delta("lo**");
        ui.assistant_end();
        let output = String::from_utf8(shared.lock().unwrap().clone()).unwrap();
        assert_eq!(output, "\nHello\n");
        assert!(!output.contains("**"));
    }
}
