use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Debug, Clone)]
pub(crate) struct ComposerLayout {
    pub rows: Vec<String>,
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub visible_start: usize,
}

#[derive(Debug, Clone, Copy)]
struct RowSpan {
    start: usize,
    end: usize,
}

pub(crate) struct Composer {
    lines: Vec<String>,
    cursor_row: usize,
    cursor_col: usize,
    history: Vec<String>,
    history_index: Option<usize>,
    stash: Option<Vec<String>>,
    scroll_top: usize,
}

impl Composer {
    pub fn new() -> Self {
        Self {
            lines: vec![String::new()],
            cursor_row: 0,
            cursor_col: 0,
            history: Vec::new(),
            history_index: None,
            stash: None,
            scroll_top: 0,
        }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|line| line.is_empty())
    }

    pub fn clear(&mut self) {
        self.lines = vec![String::new()];
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.history_index = None;
        self.stash = None;
        self.scroll_top = 0;
    }

    pub fn take(&mut self) -> String {
        let text = self.text();
        let cleaned = text.trim().to_string();
        if !cleaned.is_empty() && self.history.last() != Some(&cleaned) {
            self.history.push(cleaned);
        }
        self.clear();
        text
    }

    fn reset_history_browsing(&mut self) {
        self.history_index = None;
        self.stash = None;
    }

    fn current_line(&self) -> &str {
        &self.lines[self.cursor_row]
    }

    fn current_line_mut(&mut self) -> &mut String {
        &mut self.lines[self.cursor_row]
    }

    pub fn insert_char(&mut self, ch: char) {
        if ch == '\n' {
            self.newline();
            return;
        }
        if ch == '\t' {
            self.insert_str("    ");
            return;
        }
        if ch == '\r' || ch.is_control() {
            return;
        }
        self.reset_history_browsing();
        let col = self.cursor_col;
        self.current_line_mut().insert(col, ch);
        self.cursor_col += ch.len_utf8();
    }

    pub fn insert_str(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        for ch in normalized.chars() {
            self.insert_char(ch);
        }
    }

    pub fn newline(&mut self) {
        self.reset_history_browsing();
        let col = self.cursor_col;
        let tail = self.current_line_mut().split_off(col);
        self.lines.insert(self.cursor_row + 1, tail);
        self.cursor_row += 1;
        self.cursor_col = 0;
    }

    pub fn backspace(&mut self) {
        self.reset_history_browsing();
        if self.cursor_col > 0 {
            let col = self.cursor_col;
            let prev = prev_char_boundary(self.current_line(), col);
            self.current_line_mut().replace_range(prev..col, "");
            self.cursor_col = prev;
            return;
        }
        if self.cursor_row > 0 {
            let current = self.lines.remove(self.cursor_row);
            let prev_len = self.lines[self.cursor_row - 1].len();
            self.lines[self.cursor_row - 1].push_str(&current);
            self.cursor_row -= 1;
            self.cursor_col = prev_len;
        }
    }

    pub fn delete(&mut self) {
        self.reset_history_browsing();
        let line_len = self.current_line().len();
        if self.cursor_col < line_len {
            let col = self.cursor_col;
            let next = next_char_boundary(self.current_line(), col);
            self.current_line_mut().replace_range(col..next, "");
            return;
        }
        if self.cursor_row + 1 < self.lines.len() {
            let next = self.lines.remove(self.cursor_row + 1);
            self.current_line_mut().push_str(&next);
        }
    }

    pub fn delete_word_backward(&mut self) {
        self.reset_history_browsing();
        if self.cursor_col == 0 {
            if self.cursor_row > 0 {
                self.backspace();
            }
            return;
        }
        let col = self.cursor_col;
        let before = &self.current_line()[..col];
        let trimmed = before.trim_end();
        let cut = trimmed
            .char_indices()
            .rev()
            .find(|(_, ch)| ch.is_whitespace())
            .map(|(index, ch)| index + ch.len_utf8())
            .unwrap_or(0);
        self.current_line_mut().replace_range(cut..col, "");
        self.cursor_col = cut;
    }

    pub fn delete_to_line_start(&mut self) {
        self.reset_history_browsing();
        let col = self.cursor_col;
        if col > 0 {
            self.current_line_mut().replace_range(0..col, "");
            self.cursor_col = 0;
        }
    }

    pub fn delete_to_line_end(&mut self) {
        self.reset_history_browsing();
        let col = self.cursor_col;
        self.current_line_mut().truncate(col);
    }

    pub fn left(&mut self) {
        if self.cursor_col > 0 {
            self.cursor_col = prev_char_boundary(self.current_line(), self.cursor_col);
        } else if self.cursor_row > 0 {
            self.cursor_row -= 1;
            self.cursor_col = self.current_line().len();
        }
    }

    pub fn right(&mut self) {
        let len = self.current_line().len();
        if self.cursor_col < len {
            self.cursor_col = next_char_boundary(self.current_line(), self.cursor_col);
        } else if self.cursor_row + 1 < self.lines.len() {
            self.cursor_row += 1;
            self.cursor_col = 0;
        }
    }

    pub fn home(&mut self) {
        self.cursor_col = 0;
    }

    pub fn end(&mut self) {
        self.cursor_col = self.current_line().len();
    }

    pub fn history_previous(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_index = match self.history_index {
            None => {
                self.stash = Some(self.lines.clone());
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(index) => index - 1,
        };
        self.history_index = Some(next_index);
        let text = self.history[next_index].clone();
        self.load_history_text(&text);
    }

    pub fn history_next(&mut self) {
        let Some(index) = self.history_index else {
            return;
        };
        if index + 1 < self.history.len() {
            self.history_index = Some(index + 1);
            let text = self.history[index + 1].clone();
            self.load_history_text(&text);
            return;
        }
        self.history_index = None;
        let mut stash = self.stash.take().unwrap_or_else(|| vec![String::new()]);
        if stash.is_empty() {
            stash.push(String::new());
        }
        self.lines = stash;
        self.cursor_row = self.lines.len() - 1;
        self.cursor_col = self.current_line().len();
    }

    fn load_history_text(&mut self, text: &str) {
        self.lines = text.split('\n').map(ToOwned::to_owned).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.cursor_row = self.lines.len() - 1;
        self.cursor_col = self.current_line().len();
    }

    pub fn wrapped_count(&self, width: usize) -> usize {
        let width = width.max(1);
        self.lines
            .iter()
            .map(|line| wrap_line(line, width).len())
            .sum::<usize>()
            .max(1)
    }

    pub fn layout(&mut self, width: usize, max_rows: usize) -> ComposerLayout {
        let width = width.max(1);
        let max_rows = max_rows.max(1);
        let mut rows: Vec<String> = Vec::new();
        let mut cursor_visual = 0usize;
        let mut cursor_col = 0usize;

        for (line_index, line) in self.lines.iter().enumerate() {
            let spans = wrap_line(line, width);
            if line_index == self.cursor_row {
                let cursor = self.cursor_col.min(line.len());
                let mut chosen = 0usize;
                for (span_index, span) in spans.iter().enumerate() {
                    if span.start <= cursor {
                        chosen = span_index;
                    } else {
                        break;
                    }
                }
                let span = spans[chosen];
                let up_to = cursor.clamp(span.start, span.end);
                cursor_visual = rows.len() + chosen;
                cursor_col = UnicodeWidthStr::width(&line[span.start..up_to]);
            }
            for span in &spans {
                rows.push(line[span.start..span.end].to_string());
            }
        }

        let total_rows = rows.len().max(1);
        if cursor_visual < self.scroll_top {
            self.scroll_top = cursor_visual;
        }
        if cursor_visual >= self.scroll_top + max_rows {
            self.scroll_top = cursor_visual + 1 - max_rows;
        }
        let max_top = total_rows.saturating_sub(max_rows);
        if self.scroll_top > max_top {
            self.scroll_top = max_top;
        }

        let visible: Vec<String> = rows
            .into_iter()
            .skip(self.scroll_top)
            .take(max_rows)
            .collect();
        ComposerLayout {
            rows: visible,
            cursor_row: cursor_visual - self.scroll_top,
            cursor_col,
            visible_start: self.scroll_top,
        }
    }
}

fn prev_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    if index == 0 {
        return 0;
    }
    index -= 1;
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn next_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    if index >= text.len() {
        return text.len();
    }
    index += 1;
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn wrap_line(line: &str, width: usize) -> Vec<RowSpan> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut start = 0usize;
    let mut current_width = 0usize;

    for (index, ch) in line.char_indices() {
        let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if char_width > 0 && current_width + char_width > width && index > start {
            rows.push(RowSpan { start, end: index });
            start = index;
            current_width = 0;
        }
        current_width += char_width;
    }
    rows.push(RowSpan {
        start,
        end: line.len(),
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_across_lines_and_merges_on_backspace() {
        let mut composer = Composer::new();
        composer.insert_str("hello\nworld");
        assert_eq!(composer.text(), "hello\nworld");
        composer.home();
        composer.backspace();
        assert_eq!(composer.text(), "helloworld");
        composer.end();
        composer.insert_char('!');
        assert_eq!(composer.text(), "helloworld!");
        composer.delete();
        assert_eq!(composer.text(), "helloworld!");
    }

    #[test]
    fn wraps_text_and_tracks_cursor_inside_wrapped_row() {
        let mut composer = Composer::new();
        composer.insert_str("abcdefghij");
        let layout = composer.layout(4, 10);
        assert_eq!(layout.rows, vec!["abcd", "efgh", "ij"]);
        assert_eq!(layout.cursor_row, 2);
        assert_eq!(layout.cursor_col, 2);
        composer.left();
        composer.left();
        composer.left();
        let layout = composer.layout(4, 10);
        assert_eq!(layout.cursor_row, 1);
        assert_eq!(layout.cursor_col, 3);
        assert_eq!(layout.rows[1], "efgh");
    }

    #[test]
    fn scrolls_visible_rows_to_keep_cursor_in_view() {
        let mut composer = Composer::new();
        composer.insert_str("abcdefghijkl");
        let layout = composer.layout(4, 2);
        assert_eq!(layout.visible_start, 1);
        assert_eq!(layout.rows, vec!["efgh", "ijkl"]);
        assert_eq!(layout.cursor_row, 1);
        assert_eq!(layout.cursor_col, 4);
        composer.home();
        let layout = composer.layout(4, 2);
        assert_eq!(layout.visible_start, 0);
        assert_eq!(layout.cursor_row, 0);
    }

    #[test]
    fn history_recalls_and_restores_draft() {
        let mut composer = Composer::new();
        composer.insert_str("first");
        assert_eq!(composer.take(), "first");
        composer.insert_str("second");
        assert_eq!(composer.take(), "second");
        composer.insert_str("draft");
        composer.history_previous();
        assert_eq!(composer.text(), "second");
        composer.history_previous();
        assert_eq!(composer.text(), "first");
        composer.history_next();
        assert_eq!(composer.text(), "second");
        composer.history_next();
        assert_eq!(composer.text(), "draft");
    }

    #[test]
    fn word_delete_and_line_clear_work() {
        let mut composer = Composer::new();
        composer.insert_str("one two three");
        composer.delete_word_backward();
        assert_eq!(composer.text(), "one two ");
        composer.insert_str("three");
        composer.home();
        composer.delete_to_line_end();
        assert_eq!(composer.text(), "");
    }

    #[test]
    fn paste_normalizes_newlines_and_tabs() {
        let mut composer = Composer::new();
        composer.insert_str("a\r\nb\tc");
        assert_eq!(composer.text(), "a\nb    c");
    }

    #[test]
    fn empty_composer_has_one_visual_row() {
        let mut composer = Composer::new();
        let layout = composer.layout(10, 3);
        assert_eq!(layout.rows, vec![""]);
        assert_eq!(layout.cursor_row, 0);
        assert_eq!(layout.cursor_col, 0);
    }
}
