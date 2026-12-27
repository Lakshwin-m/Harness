use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::theme::Theme;

const RULE_WIDTH: usize = 32;

pub(crate) fn render_markdown(text: &str, theme: &Theme) -> Vec<Line<'static>> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let source = normalized.strip_suffix('\n').unwrap_or(&normalized);
    if source.is_empty() {
        return Vec::new();
    }

    let mut lines = Vec::new();
    let mut in_fence = false;

    for raw_line in source.split('\n') {
        let trimmed = raw_line.trim_start_matches(' ');
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            lines.push(Line::from(Span::styled(raw_line.to_string(), theme.code())));
            continue;
        }
        if raw_line.trim().is_empty() {
            lines.push(Line::from(""));
            continue;
        }
        if is_rule_line(trimmed) {
            lines.push(Line::from(Span::styled(
                "─".repeat(RULE_WIDTH),
                theme.dim(),
            )));
            continue;
        }
        if let Some((_hashes, title)) = heading(trimmed) {
            lines.push(Line::from(parse_inline(title, theme.heading(), theme)));
            continue;
        }
        if let Some((rest, indent)) = quote(trimmed) {
            let mut spans = vec![Span::raw(" ".repeat(indent))];
            spans.push(Span::styled("│ ", theme.dim()));
            spans.extend(parse_inline(rest, theme.dim(), theme));
            lines.push(Line::from(spans));
            continue;
        }
        if let Some((rest, indent)) = bullet(trimmed) {
            let mut spans = vec![Span::raw(" ".repeat(indent))];
            spans.push(Span::styled("• ", theme.bullet()));
            spans.extend(parse_inline(rest, Style::default(), theme));
            lines.push(Line::from(spans));
            continue;
        }
        if let Some((marker, rest, indent)) = ordered(trimmed) {
            let mut spans = vec![Span::raw(" ".repeat(indent))];
            spans.push(Span::styled(format!("{marker} "), theme.accent()));
            spans.extend(parse_inline(rest, Style::default(), theme));
            lines.push(Line::from(spans));
            continue;
        }
        lines.push(Line::from(parse_inline(raw_line, Style::default(), theme)));
    }

    if lines.is_empty() && in_fence {
        lines.push(Line::from(""));
    }
    lines
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.chars().take_while(|ch| *ch == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &line[hashes..];
    if rest.is_empty() {
        return Some((hashes, ""));
    }
    let title = rest.strip_prefix(' ')?;
    Some((hashes, title))
}

fn quote(line: &str) -> Option<(&str, usize)> {
    let mut indent = 0usize;
    for ch in line.chars() {
        if ch == ' ' {
            indent += 1;
        } else {
            break;
        }
    }
    if indent > 8 {
        return None;
    }
    let stripped = &line[indent..];
    let rest = stripped.strip_prefix('>')?;
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    Some((rest, indent))
}

fn bullet(line: &str) -> Option<(&str, usize)> {
    let indent = line.chars().take_while(|ch| *ch == ' ').count();
    if indent > 8 {
        return None;
    }
    let rest = &line[indent..];
    let mut chars = rest.chars();
    let marker = chars.next()?;
    if !matches!(marker, '-' | '+' | '*') {
        return None;
    }
    match chars.next() {
        None => Some(("", indent)),
        Some(' ') => Some((&rest[2..], indent)),
        Some(_) => None,
    }
}

fn ordered(line: &str) -> Option<(&str, &str, usize)> {
    let indent = line.chars().take_while(|ch| *ch == ' ').count();
    if indent > 8 {
        return None;
    }
    let rest = &line[indent..];
    let mut digits = 0usize;
    for ch in rest.chars() {
        if ch.is_ascii_digit() {
            digits += 1;
            if digits > 9 {
                return None;
            }
        } else {
            break;
        }
    }
    if digits == 0 {
        return None;
    }
    let delimiter = rest[digits..].chars().next()?;
    if !matches!(delimiter, '.' | ')') {
        return None;
    }
    let marker_end = digits + 1;
    if rest[marker_end..].chars().next()? != ' ' {
        return None;
    }
    Some((&rest[..marker_end], &rest[marker_end + 1..], indent))
}

fn rule_character(text: &str) -> Option<char> {
    let mut chars = text.chars().filter(|ch| !ch.is_whitespace());
    let first = chars.next()?;
    if !matches!(first, '-' | '*' | '_') {
        return None;
    }
    chars.all(|ch| ch == first).then_some(first)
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

fn parse_inline(input: &str, base: Style, theme: &Theme) -> Vec<Span<'static>> {
    let chars: Vec<char> = input.chars().collect();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut buffer = String::new();
    let mut bold = false;
    let mut code = false;
    let mut index = 0usize;

    while index < chars.len() {
        let ch = chars[index];
        if code {
            if ch == '`' {
                flush_span(&mut buffer, &mut spans, base, bold, code, theme);
                code = false;
            } else {
                buffer.push(ch);
            }
            index += 1;
            continue;
        }
        if ch == '\\' && index + 1 < chars.len() && is_markdown_punctuation(chars[index + 1]) {
            buffer.push(chars[index + 1]);
            index += 2;
            continue;
        }
        if ch == '`' {
            flush_span(&mut buffer, &mut spans, base, bold, code, theme);
            code = true;
            index += 1;
            continue;
        }
        if ch == '*' && chars.get(index + 1) == Some(&'*') {
            flush_span(&mut buffer, &mut spans, base, bold, code, theme);
            bold = !bold;
            index += 2;
            continue;
        }
        buffer.push(ch);
        index += 1;
    }

    flush_span(&mut buffer, &mut spans, base, bold, code, theme);
    spans
}

fn flush_span(
    buffer: &mut String,
    spans: &mut Vec<Span<'static>>,
    base: Style,
    bold: bool,
    code: bool,
    theme: &Theme,
) {
    if buffer.is_empty() {
        return;
    }
    let mut style = base;
    if bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    if code {
        style = style.patch(theme.code());
    }
    spans.push(Span::styled(std::mem::take(buffer), style));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    fn texts(lines: &[Line<'_>]) -> Vec<String> {
        lines.iter().map(line_text).collect()
    }

    #[test]
    fn renders_headings_lists_and_code_without_markers() {
        let theme = Theme::new(false);
        let lines = render_markdown(
            "# Title\n\n- one\n- **two**\n\n110. item\n\n```rust\nlet x = **raw**;\n```\n> note\n---\nDone",
            &theme,
        );
        let text = texts(&lines);
        assert_eq!(text[0], "Title");
        assert_eq!(text[1], "");
        assert_eq!(text[2], "• one");
        assert_eq!(text[3], "• two");
        assert_eq!(text[4], "");
        assert_eq!(text[5], "110. item");
        assert!(text.iter().any(|line| line == "let x = **raw**;"));
        assert!(text.iter().any(|line| line.contains("│ note")));
        assert!(text.iter().any(|line| line.starts_with('─')));
        assert_eq!(text.last().unwrap(), "Done");
        assert!(!text.iter().any(|line| line.contains("**two")));
        assert!(!text.iter().any(|line| line.contains("```")));
    }

    #[test]
    fn renders_bold_and_inline_code_across_lines() {
        let theme = Theme::new(false);
        let lines = render_markdown("Hello **bo\nld** and `code`", &theme);
        assert!(texts(&lines).iter().any(|line| line.contains("bo")));
        let joined: String = texts(&lines).join("\n");
        assert!(joined.contains("ld"));
        assert!(joined.contains("and code"));
        assert!(!joined.contains("**"));
        assert!(!joined.contains('`'));
    }

    #[test]
    fn handles_literal_stars_escapes_and_unclosed_markers() {
        let theme = Theme::new(false);
        let lines = render_markdown("2 * 3 and \\*literal\\* and **op", &theme);
        assert_eq!(line_text(&lines[0]), "2 * 3 and *literal* and op");
    }

    #[test]
    fn unclosed_fence_renders_code_lines() {
        let theme = Theme::new(false);
        let lines = render_markdown("```\nleft\n```\nafter", &theme);
        assert_eq!(texts(&lines), vec!["left", "after"]);
    }

    #[test]
    fn heading_and_bold_use_bold_style() {
        let theme = Theme::new(true);
        let lines = render_markdown("# Title", &theme);
        let span = &lines[0].spans[0];
        assert!(span.style.add_modifier.contains(Modifier::BOLD));
        let lines = render_markdown("**bold**", &theme);
        assert!(
            lines[0].spans[0]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
    }

    #[test]
    fn empty_and_trailing_newline_produce_clean_lines() {
        let theme = Theme::new(false);
        assert!(render_markdown("", &theme).is_empty());
        assert!(render_markdown("\n", &theme).is_empty());
        assert_eq!(texts(&render_markdown("hello\n", &theme)), vec!["hello"]);
        assert_eq!(
            texts(&render_markdown("a\n\nb", &theme)),
            vec!["a", "", "b"]
        );
    }
}
