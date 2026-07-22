use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Clone, Debug, PartialEq, Eq)]
struct EditorSnapshot {
    lines: Vec<String>,
    row: usize,
    column: usize,
    preferred_column: usize,
}

#[derive(Debug)]
pub struct Editor {
    lines: Vec<String>,
    row: usize,
    column: usize,
    preferred_column: usize,
    scroll: usize,
    undo_stack: Vec<EditorSnapshot>,
    redo_stack: Vec<EditorSnapshot>,
}

impl Editor {
    pub fn new(body: &str) -> Self {
        let mut lines: Vec<String> = body.split('\n').map(str::to_owned).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }

        Self {
            lines,
            row: 0,
            column: 0,
            preferred_column: 0,
            scroll: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn body(&self) -> String {
        self.lines.join("\n")
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.column)
    }

    pub fn set_cursor(&mut self, row: usize, column: usize) {
        self.row = row.min(self.lines.len() - 1);
        self.column = column.min(char_count(&self.lines[self.row]));
        self.preferred_column = self.column;
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    pub fn keep_cursor_visible(&mut self, visual_row: usize, height: usize) {
        if height == 0 {
            return;
        }
        if visual_row < self.scroll {
            self.scroll = visual_row;
        } else if visual_row >= self.scroll + height {
            self.scroll = visual_row + 1 - height;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char(character)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.insert_char(character);
            }
            KeyCode::Enter => self.insert_newline(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Left => self.left(),
            KeyCode::Right => self.right(),
            KeyCode::Up => self.up(),
            KeyCode::Down => self.down(),
            KeyCode::Home => {
                self.column = 0;
                self.preferred_column = 0;
            }
            KeyCode::End => {
                self.column = char_count(&self.lines[self.row]);
                self.preferred_column = self.column;
            }
            KeyCode::Tab => {
                for _ in 0..4 {
                    self.insert_char(' ');
                }
            }
            _ => return false,
        }
        true
    }

    pub fn move_cursor(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Left | KeyCode::Char('h') => self.left(),
            KeyCode::Down | KeyCode::Char('j') => self.down(),
            KeyCode::Up | KeyCode::Char('k') => self.up(),
            KeyCode::Right | KeyCode::Char('l') => self.right(),
            KeyCode::Home | KeyCode::Char('0') => {
                self.column = 0;
                self.preferred_column = 0;
            }
            KeyCode::End | KeyCode::Char('$') => {
                self.column = char_count(&self.lines[self.row]);
                self.preferred_column = self.column;
            }
            _ => return false,
        }
        true
    }

    pub fn checkpoint(&mut self) {
        let snapshot = self.snapshot();
        if self.undo_stack.last() != Some(&snapshot) {
            self.undo_stack.push(snapshot);
            if self.undo_stack.len() > 500 {
                self.undo_stack.remove(0);
            }
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        let current = self.snapshot();
        while let Some(previous) = self.undo_stack.pop() {
            if previous != current {
                self.redo_stack.push(current);
                self.restore(previous);
                return true;
            }
        }
        false
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let current = self.snapshot();
        self.undo_stack.push(current);
        self.restore(next);
        true
    }

    pub fn delete_selection(&mut self, anchor: (usize, usize), cursor: (usize, usize)) {
        let (start, end) = ordered_positions(anchor, cursor);

        if start.0 == end.0 {
            let line_length = char_count(&self.lines[start.0]);
            let start_column = start.1.min(line_length);
            let end_column = (end.1 + 1).min(line_length);
            let start_byte = byte_index(&self.lines[start.0], start_column);
            let end_byte = byte_index(&self.lines[start.0], end_column);
            self.lines[start.0].replace_range(start_byte..end_byte, "");
        } else {
            let start_column = start.1.min(char_count(&self.lines[start.0]));
            let end_column = (end.1 + 1).min(char_count(&self.lines[end.0]));
            let start_byte = byte_index(&self.lines[start.0], start_column);
            let end_byte = byte_index(&self.lines[end.0], end_column);
            let prefix = self.lines[start.0][..start_byte].to_owned();
            let suffix = self.lines[end.0][end_byte..].to_owned();

            self.lines[start.0] = format!("{prefix}{suffix}");
            self.lines.drain(start.0 + 1..=end.0);
        }

        self.row = start.0.min(self.lines.len() - 1);
        self.column = start.1.min(char_count(&self.lines[self.row]));
        self.preferred_column = self.column;
    }

    pub fn delete_lines(&mut self, anchor_row: usize, cursor_row: usize) {
        let start = anchor_row.min(cursor_row);
        let end = anchor_row.max(cursor_row);
        self.lines.drain(start..=end);

        if self.lines.is_empty() {
            self.lines.push(String::new());
        }

        self.row = start.min(self.lines.len() - 1);
        self.column = 0;
        self.preferred_column = 0;
    }

    pub fn selected_text(&self, anchor: (usize, usize), cursor: (usize, usize)) -> String {
        let (start, end) = ordered_positions(anchor, cursor);

        if start.0 == end.0 {
            let line = &self.lines[start.0];
            let start_byte = byte_index(line, start.1.min(char_count(line)));
            let end_byte = byte_index(line, (end.1 + 1).min(char_count(line)));
            return line[start_byte..end_byte].to_owned();
        }

        let mut selected = Vec::with_capacity(end.0 - start.0 + 1);
        let first = &self.lines[start.0];
        let first_byte = byte_index(first, start.1.min(char_count(first)));
        selected.push(first[first_byte..].to_owned());

        for row in start.0 + 1..end.0 {
            selected.push(self.lines[row].clone());
        }

        let last = &self.lines[end.0];
        let last_byte = byte_index(last, (end.1 + 1).min(char_count(last)));
        selected.push(last[..last_byte].to_owned());
        selected.join("\n")
    }

    pub fn selected_lines(&self, anchor_row: usize, cursor_row: usize) -> String {
        let start = anchor_row.min(cursor_row);
        let end = anchor_row.max(cursor_row);
        format!("{}\n", self.lines[start..=end].join("\n"))
    }

    pub fn paste_after(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }

        let line_length = char_count(&self.lines[self.row]);
        let insertion_column = if line_length == 0 {
            0
        } else {
            (self.column + 1).min(line_length)
        };
        let insertion_byte = byte_index(&self.lines[self.row], insertion_column);
        let suffix = self.lines[self.row][insertion_byte..].to_owned();
        self.lines[self.row].truncate(insertion_byte);

        let parts: Vec<&str> = text.split('\n').collect();
        if parts.len() == 1 {
            self.lines[self.row].push_str(parts[0]);
            self.lines[self.row].push_str(&suffix);
            self.column = insertion_column + char_count(parts[0]).saturating_sub(1);
        } else {
            self.lines[self.row].push_str(parts[0]);
            let start_row = self.row;
            for part in &parts[1..parts.len() - 1] {
                self.row += 1;
                self.lines.insert(self.row, (*part).to_owned());
            }
            self.row += 1;
            let last = parts.last().copied().unwrap_or_default();
            self.lines.insert(self.row, format!("{last}{suffix}"));
            self.column = char_count(last).saturating_sub(1);
            debug_assert_eq!(self.row, start_row + parts.len() - 1);
        }
        self.preferred_column = self.column;
    }

    pub fn paste_lines_below(&mut self, text: &str) {
        let text = text.strip_suffix('\n').unwrap_or(text);
        if text.is_empty() {
            return;
        }

        let insertion_row = self.row + 1;
        let lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        let line_count = lines.len();
        self.lines.splice(insertion_row..insertion_row, lines);
        self.row = insertion_row + line_count - 1;
        self.column = 0;
        self.preferred_column = 0;
    }

    pub fn open_line_below(&mut self) {
        self.row += 1;
        self.lines.insert(self.row, String::new());
        self.column = 0;
        self.preferred_column = 0;
    }

    pub fn delete_current_line(&mut self) {
        self.delete_lines(self.row, self.row);
    }

    fn insert_char(&mut self, character: char) {
        let index = byte_index(&self.lines[self.row], self.column);
        self.lines[self.row].insert(index, character);
        self.column += 1;
        self.preferred_column = self.column;
    }

    fn insert_newline(&mut self) {
        let index = byte_index(&self.lines[self.row], self.column);
        let tail = self.lines[self.row].split_off(index);
        self.row += 1;
        self.lines.insert(self.row, tail);
        self.column = 0;
        self.preferred_column = 0;
    }

    fn backspace(&mut self) {
        if self.column > 0 {
            let end = byte_index(&self.lines[self.row], self.column);
            let start = byte_index(&self.lines[self.row], self.column - 1);
            self.lines[self.row].replace_range(start..end, "");
            self.column -= 1;
        } else if self.row > 0 {
            let current = self.lines.remove(self.row);
            self.row -= 1;
            self.column = char_count(&self.lines[self.row]);
            self.lines[self.row].push_str(&current);
        }
        self.preferred_column = self.column;
    }

    fn delete(&mut self) {
        let line_length = char_count(&self.lines[self.row]);
        if self.column < line_length {
            let start = byte_index(&self.lines[self.row], self.column);
            let end = byte_index(&self.lines[self.row], self.column + 1);
            self.lines[self.row].replace_range(start..end, "");
        } else if self.row + 1 < self.lines.len() {
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&next);
        }
    }

    fn left(&mut self) {
        if self.column > 0 {
            self.column -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.column = char_count(&self.lines[self.row]);
        }
        self.preferred_column = self.column;
    }

    fn right(&mut self) {
        if self.column < char_count(&self.lines[self.row]) {
            self.column += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.column = 0;
        }
        self.preferred_column = self.column;
    }

    fn up(&mut self) {
        if self.row > 0 {
            self.row -= 1;
            self.column = self.preferred_column.min(char_count(&self.lines[self.row]));
        }
    }

    fn down(&mut self) {
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.column = self.preferred_column.min(char_count(&self.lines[self.row]));
        }
    }

    fn snapshot(&self) -> EditorSnapshot {
        EditorSnapshot {
            lines: self.lines.clone(),
            row: self.row,
            column: self.column,
            preferred_column: self.preferred_column,
        }
    }

    fn restore(&mut self, snapshot: EditorSnapshot) {
        self.lines = snapshot.lines;
        self.row = snapshot.row.min(self.lines.len() - 1);
        self.column = snapshot.column.min(char_count(&self.lines[self.row]));
        self.preferred_column = snapshot.preferred_column;
        self.scroll = 0;
    }
}

pub fn byte_index(text: &str, character_index: usize) -> usize {
    text.char_indices()
        .nth(character_index)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

fn ordered_positions(
    first: (usize, usize),
    second: (usize, usize),
) -> ((usize, usize), (usize, usize)) {
    if first <= second {
        (first, second)
    } else {
        (second, first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn edits_multiple_lines() {
        let mut editor = Editor::new("");
        editor.handle_key(key(KeyCode::Char('h')));
        editor.handle_key(key(KeyCode::Char('i')));
        editor.handle_key(key(KeyCode::Enter));
        editor.handle_key(key(KeyCode::Char('!')));
        assert_eq!(editor.body(), "hi\n!");

        editor.handle_key(key(KeyCode::Backspace));
        editor.handle_key(key(KeyCode::Backspace));
        assert_eq!(editor.body(), "hi");
    }

    #[test]
    fn copies_character_and_line_selections() {
        let editor = Editor::new("alpha bravo\ncharlie\ndelta");

        assert_eq!(editor.selected_text((0, 6), (1, 3)), "bravo\nchar");
        assert_eq!(editor.selected_text((0, 4), (0, 1)), "lpha");
        assert_eq!(editor.selected_lines(1, 2), "charlie\ndelta\n");
    }

    #[test]
    fn pastes_characters_after_the_cursor_and_lines_below() {
        let mut editor = Editor::new("ac\nlast");
        editor.paste_after("b");
        assert_eq!(editor.body(), "abc\nlast");
        assert_eq!(editor.cursor(), (0, 1));

        editor.paste_lines_below("one\ntwo\n");
        assert_eq!(editor.body(), "abc\none\ntwo\nlast");
        assert_eq!(editor.cursor(), (2, 0));
    }

    #[test]
    fn opens_a_blank_line_below_the_cursor() {
        let mut editor = Editor::new("first\nsecond");

        editor.open_line_below();

        assert_eq!(editor.body(), "first\n\nsecond");
        assert_eq!(editor.cursor(), (1, 0));
    }

    #[test]
    fn deletes_the_current_line() {
        let mut editor = Editor::new("first\nsecond\nthird");
        editor.move_cursor(KeyCode::Down);

        editor.delete_current_line();

        assert_eq!(editor.body(), "first\nthird");
        assert_eq!(editor.cursor(), (1, 0));
    }

    #[test]
    fn handles_unicode_without_splitting_characters() {
        let mut editor = Editor::new("hé");
        editor.handle_key(key(KeyCode::End));
        editor.handle_key(key(KeyCode::Backspace));
        assert_eq!(editor.body(), "h");
    }

    #[test]
    fn deletes_a_character_selection_across_lines() {
        let mut editor = Editor::new("alpha\nbeta\ngamma");

        editor.delete_selection((0, 2), (1, 1));

        assert_eq!(editor.body(), "alta\ngamma");
        assert_eq!(editor.cursor(), (0, 2));
    }

    #[test]
    fn deletes_selected_lines() {
        let mut editor = Editor::new("one\ntwo\nthree\nfour");

        editor.delete_lines(2, 1);

        assert_eq!(editor.body(), "one\nfour");
        assert_eq!(editor.cursor(), (1, 0));
    }

    #[test]
    fn undoes_and_redoes_an_edit_group() {
        let mut editor = Editor::new("before");
        editor.checkpoint();
        editor.handle_key(key(KeyCode::End));
        editor.handle_key(key(KeyCode::Char('!')));

        assert!(editor.undo());
        assert_eq!(editor.body(), "before");

        assert!(editor.redo());
        assert_eq!(editor.body(), "before!");
    }

    #[test]
    fn a_new_checkpoint_clears_redo_history() {
        let mut editor = Editor::new("one");
        editor.checkpoint();
        editor.handle_key(key(KeyCode::Char('x')));
        assert!(editor.undo());

        editor.checkpoint();
        editor.handle_key(key(KeyCode::Char('y')));

        assert!(!editor.redo());
    }
}
