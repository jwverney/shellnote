mod db;
mod editor;
mod keybindings;

use std::{
    fs,
    io::{self, stdout},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use crossterm::{
    cursor::SetCursorStyle,
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use db::{default_title, Database, Note};
use editor::{byte_index, Editor};
use keybindings::{key_token, matches_any, matches_binding, Keybindings};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph},
    Frame, Terminal,
};
use signal_hook::{
    consts::signal::{SIGHUP, SIGINT, SIGTERM},
    flag,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const AUTOSAVE_DELAY: Duration = Duration::from_secs(2);

const THEMES: [Theme; 4] = [
    Theme::new(
        "black",
        Color::Rgb(15, 16, 18),
        Color::Rgb(225, 225, 220),
        Color::Rgb(255, 122, 69),
    ),
    Theme::new(
        "navy",
        Color::Rgb(14, 23, 38),
        Color::Rgb(220, 229, 240),
        Color::Rgb(91, 145, 255),
    ),
    Theme::new(
        "forest",
        Color::Rgb(22, 43, 27),
        Color::Rgb(232, 235, 220),
        Color::Rgb(184, 205, 110),
    ),
    Theme::new(
        "warm",
        Color::Rgb(236, 230, 216),
        Color::Rgb(32, 32, 30),
        Color::Rgb(190, 82, 46),
    ),
];

#[derive(Clone, Copy)]
struct Theme {
    name: &'static str,
    background: Color,
    foreground: Color,
    accent: Color,
}

impl Theme {
    const fn new(name: &'static str, background: Color, foreground: Color, accent: Color) -> Self {
        Self {
            name,
            background,
            foreground,
            accent,
        }
    }
}

enum Mode {
    Editing,
    NewTitle {
        input: String,
    },
    Browse {
        query: String,
        notes: Vec<Note>,
        selected: usize,
        rename_input: Option<String>,
        delete_confirmation: Option<(i64, String)>,
        kind: BrowserKind,
    },
}

#[derive(Clone, Copy, Debug)]
enum BrowserKind {
    Directory,
    FindFiles,
    LiveGrep,
}

#[derive(Clone, Debug)]
enum EditorMode {
    Normal,
    Insert,
    Visual { anchor: (usize, usize) },
    VisualLine { anchor_row: usize },
    Command { input: String },
}

#[derive(Clone, Debug)]
enum Yank {
    Characters(String),
    Lines(String),
}

#[derive(Clone, Copy)]
enum Selection {
    Characters {
        start: (usize, usize),
        end: (usize, usize),
    },
    Lines {
        start: usize,
        end: usize,
    },
}

struct WrappedRow {
    text: String,
    logical_row: usize,
    start_column: usize,
}

struct App {
    db: Database,
    note: Option<Note>,
    editor: Editor,
    keybindings: Keybindings,
    mode: Mode,
    editor_mode: EditorMode,
    normal_sequence: String,
    yank: Option<Yank>,
    editor_width: usize,
    preferred_visual_column: Option<usize>,
    theme_index: usize,
    dirty: bool,
    last_edit_at: Option<Instant>,
    message: String,
    should_quit: bool,
}

impl App {
    fn new(db: Database, keybindings: Keybindings) -> Result<Self> {
        let theme_name = db.setting("theme")?.unwrap_or_else(|| "black".to_owned());
        let theme_index = THEMES
            .iter()
            .position(|theme| theme.name == theme_name)
            .unwrap_or(0);
        let note = db.latest_note()?;
        let editor = Editor::new(note.as_ref().map_or("", |note| note.body.as_str()));
        let mode = if note.is_some() {
            Mode::Editing
        } else {
            Mode::NewTitle {
                input: String::new(),
            }
        };

        Ok(Self {
            db,
            note,
            editor,
            keybindings,
            mode,
            editor_mode: EditorMode::Normal,
            normal_sequence: String::new(),
            yank: None,
            editor_width: 80,
            preferred_visual_column: None,
            theme_index,
            dirty: false,
            last_edit_at: None,
            message: "Ready".to_owned(),
            should_quit: false,
        })
    }

    fn theme(&self) -> Theme {
        THEMES[self.theme_index]
    }

    fn selection(&self) -> Option<Selection> {
        match &self.editor_mode {
            EditorMode::Visual { anchor } => {
                let cursor = self.editor.cursor();
                let (start, end) = if *anchor <= cursor {
                    (*anchor, cursor)
                } else {
                    (cursor, *anchor)
                };
                Some(Selection::Characters { start, end })
            }
            EditorMode::VisualLine { anchor_row } => {
                let cursor_row = self.editor.cursor().0;
                Some(Selection::Lines {
                    start: (*anchor_row).min(cursor_row),
                    end: (*anchor_row).max(cursor_row),
                })
            }
            _ => None,
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> Result<()> {
        if key.kind != KeyEventKind::Press && key.kind != KeyEventKind::Repeat {
            return Ok(());
        }

        if matches!(self.mode, Mode::Editing) {
            self.handle_editor_key(key)
        } else if matches!(self.mode, Mode::NewTitle { .. }) {
            self.handle_title_key(key)
        } else {
            self.handle_browser_key(key)
        }
    }

    fn handle_editor_key(&mut self, key: KeyEvent) -> Result<()> {
        if matches_binding(key, &self.keybindings.general.normal_mode)
            || (key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c'))
        {
            self.editor_mode = EditorMode::Normal;
            self.normal_sequence.clear();
            self.message = "Normal mode".to_owned();
            return Ok(());
        }

        if matches!(self.editor_mode, EditorMode::Insert) {
            match key.code {
                KeyCode::Up => self.move_visual_cursor(-1),
                KeyCode::Down => self.move_visual_cursor(1),
                _ => {
                    self.preferred_visual_column = None;
                    if self.editor.handle_key(key) {
                        self.mark_modified();
                    }
                }
            }
            return Ok(());
        }

        if matches!(self.editor_mode, EditorMode::Command { .. }) {
            return self.handle_command_key(key);
        }

        if matches!(self.editor_mode, EditorMode::Visual { .. }) {
            return self.handle_visual_key(key, false);
        }

        if matches!(self.editor_mode, EditorMode::VisualLine { .. }) {
            return self.handle_visual_key(key, true);
        }

        self.handle_normal_key(key)
    }

    fn handle_normal_key(&mut self, key: KeyEvent) -> Result<()> {
        if !self.normal_sequence.is_empty() {
            return self.handle_normal_sequence(key);
        }

        let bindings = self.keybindings.normal.clone();
        if matches_binding(key, &bindings.insert) {
            self.editor.checkpoint();
            self.editor_mode = EditorMode::Insert;
            self.message = "Insert mode".to_owned();
        } else if matches_binding(key, &bindings.open_below) {
            self.editor.checkpoint();
            self.editor.open_line_below();
            self.mark_modified();
            self.editor_mode = EditorMode::Insert;
            self.message = "Insert mode".to_owned();
        } else if matches_binding(key, &bindings.visual) {
            self.editor_mode = EditorMode::Visual {
                anchor: self.editor.cursor(),
            };
            self.message = "Visual mode".to_owned();
        } else if matches_binding(key, &bindings.visual_line) {
            self.editor_mode = EditorMode::VisualLine {
                anchor_row: self.editor.cursor().0,
            };
            self.message = "Visual line mode".to_owned();
        } else if matches_binding(key, &bindings.command) {
            self.editor_mode = EditorMode::Command {
                input: String::new(),
            };
        } else if matches_binding(key, &bindings.undo) {
            if self.editor.undo() {
                self.mark_modified();
                self.message = "Undo".to_owned();
            } else {
                self.message = "Already at oldest change".to_owned();
            }
        } else if matches_binding(key, &bindings.redo) {
            if self.editor.redo() {
                self.mark_modified();
                self.message = "Redo".to_owned();
            } else {
                self.message = "Already at newest change".to_owned();
            }
        } else if matches_binding(key, &bindings.paste) {
            if let Some(yank) = self.yank.clone() {
                self.editor.checkpoint();
                match yank {
                    Yank::Characters(text) => self.editor.paste_after(&text),
                    Yank::Lines(text) => self.editor.paste_lines_below(&text),
                }
                self.mark_modified();
                self.message = "Pasted".to_owned();
            } else {
                self.message = "Nothing yanked".to_owned();
            }
        } else if matches_any(key, &bindings.left) {
            self.preferred_visual_column = None;
            self.editor.move_cursor(KeyCode::Left);
        } else if matches_any(key, &bindings.down) {
            self.move_visual_cursor(1);
        } else if matches_any(key, &bindings.up) {
            self.move_visual_cursor(-1);
        } else if matches_any(key, &bindings.right) {
            self.preferred_visual_column = None;
            self.editor.move_cursor(KeyCode::Right);
        } else if matches_any(key, &bindings.line_start) {
            self.preferred_visual_column = None;
            self.editor.move_cursor(KeyCode::Home);
        } else if matches_any(key, &bindings.line_end) {
            self.preferred_visual_column = None;
            self.editor.move_cursor(KeyCode::End);
        } else if let Some(token) = key_token(key) {
            if bindings.delete_line.starts_with(&token) {
                self.normal_sequence = token;
                if self.normal_sequence == bindings.delete_line {
                    self.normal_sequence.clear();
                    self.delete_current_line();
                } else {
                    self.message = self.normal_sequence.clone();
                }
                return Ok(());
            }
            let sequences = [
                (bindings.file_browser, BrowserKind::Directory),
                (bindings.find_files, BrowserKind::FindFiles),
                (bindings.live_grep, BrowserKind::LiveGrep),
            ];
            if let Some((binding, kind)) = sequences
                .iter()
                .find(|(binding, _)| binding.starts_with(&token))
            {
                self.normal_sequence = token;
                if self.normal_sequence == *binding {
                    self.normal_sequence.clear();
                    self.open_browser(*kind)?;
                } else {
                    self.message = self.normal_sequence.clone();
                }
            }
        }
        Ok(())
    }

    fn handle_normal_sequence(&mut self, key: KeyEvent) -> Result<()> {
        let Some(token) = key_token(key) else {
            self.normal_sequence.clear();
            return Ok(());
        };
        let candidate = format!("{}{token}", self.normal_sequence);
        let bindings = self.keybindings.normal.clone();
        let sequences = [
            (bindings.file_browser, BrowserKind::Directory),
            (bindings.find_files, BrowserKind::FindFiles),
            (bindings.live_grep, BrowserKind::LiveGrep),
        ];

        if candidate == bindings.delete_line {
            self.normal_sequence.clear();
            self.delete_current_line();
        } else if let Some((_, kind)) = sequences.iter().find(|(binding, _)| binding == &candidate)
        {
            self.normal_sequence.clear();
            self.open_browser(*kind)?;
        } else if bindings.delete_line.starts_with(&candidate)
            || sequences
                .iter()
                .any(|(binding, _)| binding.starts_with(&candidate))
        {
            self.normal_sequence = candidate;
            self.message = self.normal_sequence.clone();
        } else {
            self.normal_sequence.clear();
            self.message = "Unknown key sequence".to_owned();
        }
        Ok(())
    }

    fn delete_current_line(&mut self) {
        let row = self.editor.cursor().0;
        let deleted = self.editor.selected_lines(row, row);
        self.editor.checkpoint();
        self.editor.delete_current_line();
        self.yank = Some(Yank::Lines(deleted));
        self.mark_modified();
        self.message = "Deleted line".to_owned();
    }

    fn move_visual_cursor(&mut self, direction: isize) {
        let (rows, current_row, current_column) =
            wrapped_editor_rows(self.editor.lines(), self.editor.cursor(), self.editor_width);
        let target_row = if direction < 0 {
            current_row.checked_sub(1)
        } else {
            current_row.checked_add(1).filter(|row| *row < rows.len())
        };
        let Some(target_row) = target_row else {
            return;
        };

        let preferred = self.preferred_visual_column.unwrap_or(current_column);
        let target = &rows[target_row];
        let mut offset = character_offset_at_width(&target.text, preferred);
        let continues_on_next_visual_row = rows
            .get(target_row + 1)
            .is_some_and(|next| next.logical_row == target.logical_row);
        if continues_on_next_visual_row {
            offset = offset.min(target.text.chars().count().saturating_sub(1));
        }
        self.editor
            .set_cursor(target.logical_row, target.start_column + offset);
        self.preferred_visual_column = Some(preferred);
    }

    fn handle_visual_key(&mut self, key: KeyEvent, linewise: bool) -> Result<()> {
        let normal = self.keybindings.normal.clone();
        let visual = self.keybindings.visual.clone();

        if matches_binding(key, &visual.delete) {
            self.editor.checkpoint();
            if linewise {
                let anchor_row = match &self.editor_mode {
                    EditorMode::VisualLine { anchor_row } => *anchor_row,
                    _ => return Ok(()),
                };
                let cursor_row = self.editor.cursor().0;
                self.editor.delete_lines(anchor_row, cursor_row);
            } else {
                let anchor = match &self.editor_mode {
                    EditorMode::Visual { anchor } => *anchor,
                    _ => return Ok(()),
                };
                let cursor = self.editor.cursor();
                self.editor.delete_selection(anchor, cursor);
            }
            self.editor_mode = EditorMode::Normal;
            self.mark_modified();
        } else if matches_binding(key, &visual.yank) {
            let selected = if linewise {
                let anchor_row = match &self.editor_mode {
                    EditorMode::VisualLine { anchor_row } => *anchor_row,
                    _ => return Ok(()),
                };
                self.editor
                    .selected_lines(anchor_row, self.editor.cursor().0)
            } else {
                let anchor = match &self.editor_mode {
                    EditorMode::Visual { anchor } => *anchor,
                    _ => return Ok(()),
                };
                self.editor.selected_text(anchor, self.editor.cursor())
            };

            self.yank = Some(if linewise {
                Yank::Lines(selected.clone())
            } else {
                Yank::Characters(selected.clone())
            });
            self.editor_mode = EditorMode::Normal;
            self.message = format!("Yanked {} characters", selected.chars().count());
        } else if (!linewise && matches_binding(key, &normal.visual))
            || (linewise && matches_binding(key, &normal.visual_line))
        {
            self.editor_mode = EditorMode::Normal;
            self.message = "Normal mode".to_owned();
        } else if matches_any(key, &normal.left) {
            self.preferred_visual_column = None;
            self.editor.move_cursor(KeyCode::Left);
        } else if matches_any(key, &normal.down) {
            self.move_visual_cursor(1);
        } else if matches_any(key, &normal.up) {
            self.move_visual_cursor(-1);
        } else if matches_any(key, &normal.right) {
            self.preferred_visual_column = None;
            self.editor.move_cursor(KeyCode::Right);
        } else if matches_any(key, &normal.line_start) {
            self.preferred_visual_column = None;
            self.editor.move_cursor(KeyCode::Home);
        } else if matches_any(key, &normal.line_end) {
            self.preferred_visual_column = None;
            self.editor.move_cursor(KeyCode::End);
        }
        Ok(())
    }

    fn handle_command_key(&mut self, key: KeyEvent) -> Result<()> {
        match key.code {
            KeyCode::Enter => {
                let command = match &self.editor_mode {
                    EditorMode::Command { input } => input.trim().to_owned(),
                    _ => return Ok(()),
                };
                self.execute_command(&command)?;
            }
            KeyCode::Backspace => {
                let leave_command = match &mut self.editor_mode {
                    EditorMode::Command { input } => input.pop().is_none(),
                    _ => false,
                };
                if leave_command {
                    self.editor_mode = EditorMode::Normal;
                }
            }
            KeyCode::Char(character)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                if let EditorMode::Command { input } = &mut self.editor_mode {
                    input.push(character);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn execute_command(&mut self, command: &str) -> Result<()> {
        self.editor_mode = EditorMode::Normal;
        match command {
            "w" => self.save()?,
            "wq" => {
                self.save()?;
                self.should_quit = true;
            }
            "new" => {
                self.save_if_dirty()?;
                self.mode = Mode::NewTitle {
                    input: String::new(),
                };
                self.message = "Enter a title, or leave it blank for the current time".to_owned();
            }
            "theme" => self.cycle_theme()?,
            "" => {
                self.message = "Normal mode".to_owned();
            }
            _ => {
                self.message = format!("Not an editor command: {command}");
            }
        }
        Ok(())
    }

    fn mark_modified(&mut self) {
        self.preferred_visual_column = None;
        self.dirty = true;
        self.last_edit_at = Some(Instant::now());
        self.message = "Modified".to_owned();
    }

    fn handle_title_key(&mut self, key: KeyEvent) -> Result<()> {
        let Mode::NewTitle { input } = &mut self.mode else {
            return Ok(());
        };
        match key.code {
            KeyCode::Enter => {
                let title = if input.trim().is_empty() {
                    default_title()
                } else {
                    input.trim().to_owned()
                };
                let note = self.db.create_note(&title)?;
                self.note = Some(note);
                self.editor = Editor::new("");
                self.preferred_visual_column = None;
                self.editor_mode = EditorMode::Normal;
                self.dirty = false;
                self.last_edit_at = None;
                self.mode = Mode::Editing;
                self.message = format!("Created {title}");
            }
            KeyCode::Esc if self.note.is_some() => {
                self.mode = Mode::Editing;
                self.message = "New note cancelled".to_owned();
            }
            KeyCode::Backspace => {
                input.pop();
            }
            KeyCode::Char(character)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                input.push(character)
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_browser_key(&mut self, key: KeyEvent) -> Result<()> {
        let is_confirming_delete = matches!(
            self.mode,
            Mode::Browse {
                delete_confirmation: Some(_),
                ..
            }
        );
        if is_confirming_delete {
            return self.handle_delete_confirmation_key(key);
        }

        let is_renaming = matches!(
            self.mode,
            Mode::Browse {
                rename_input: Some(_),
                ..
            }
        );
        if is_renaming {
            return self.handle_rename_key(key);
        }

        let bindings = self.keybindings.browser.clone();
        if matches_binding(key, &bindings.close) {
            self.mode = if self.note.is_some() {
                Mode::Editing
            } else {
                Mode::NewTitle {
                    input: String::new(),
                }
            };
            self.message = "Browser closed".to_owned();
        } else if matches_binding(key, &bindings.open) {
            let selected_note = match &self.mode {
                Mode::Browse {
                    notes, selected, ..
                } => notes.get(*selected).cloned(),
                _ => None,
            };
            if let Some(note) = selected_note {
                self.editor = Editor::new(&note.body);
                self.preferred_visual_column = None;
                self.message = format!("Opened {}", note.title);
                self.note = Some(note);
                self.editor_mode = EditorMode::Normal;
                self.dirty = false;
                self.last_edit_at = None;
                self.mode = Mode::Editing;
            }
        } else if matches_any(key, &bindings.up) {
            if let Mode::Browse { selected, .. } = &mut self.mode {
                *selected = selected.saturating_sub(1);
            }
        } else if matches_any(key, &bindings.down) {
            if let Mode::Browse {
                notes, selected, ..
            } = &mut self.mode
            {
                if *selected + 1 < notes.len() {
                    *selected += 1;
                }
            }
        } else if matches_binding(key, &bindings.rename) {
            if let Mode::Browse {
                notes,
                selected,
                rename_input,
                ..
            } = &mut self.mode
            {
                if let Some(note) = notes.get(*selected) {
                    *rename_input = Some(note.title.clone());
                }
            }
        } else if matches_binding(key, &bindings.delete) {
            if let Mode::Browse {
                notes,
                selected,
                delete_confirmation,
                kind: BrowserKind::Directory,
                ..
            } = &mut self.mode
            {
                if let Some(note) = notes.get(*selected) {
                    *delete_confirmation = Some((note.id, note.title.clone()));
                }
            }
        } else {
            match key.code {
                KeyCode::Backspace => {
                    if let Mode::Browse { query, .. } = &mut self.mode {
                        query.pop();
                    }
                    self.refresh_browser()?;
                }
                KeyCode::Char(character)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    if let Mode::Browse { query, .. } = &mut self.mode {
                        query.push(character);
                    }
                    self.refresh_browser()?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn handle_delete_confirmation_key(&mut self, key: KeyEvent) -> Result<()> {
        match key.code {
            KeyCode::Char('y' | 'Y') => {
                let archived = match &self.mode {
                    Mode::Browse {
                        delete_confirmation: Some((id, title)),
                        selected,
                        ..
                    } => Some((*id, title.clone(), *selected)),
                    _ => None,
                };

                if let Some((note_id, title, previous_selection)) = archived {
                    self.db.archive_note(note_id)?;
                    if self.note.as_ref().is_some_and(|note| note.id == note_id) {
                        self.note = None;
                        self.editor = Editor::new("");
                        self.preferred_visual_column = None;
                        self.editor_mode = EditorMode::Normal;
                        self.dirty = false;
                        self.last_edit_at = None;
                    }
                    if let Mode::Browse {
                        delete_confirmation,
                        ..
                    } = &mut self.mode
                    {
                        *delete_confirmation = None;
                    }
                    self.refresh_browser()?;
                    if let Mode::Browse {
                        notes, selected, ..
                    } = &mut self.mode
                    {
                        *selected = previous_selection.min(notes.len().saturating_sub(1));
                    }
                    self.message = format!("Archived {title} for 30 days");
                }
            }
            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                if let Mode::Browse {
                    delete_confirmation,
                    ..
                } = &mut self.mode
                {
                    *delete_confirmation = None;
                }
                self.message = "Delete cancelled".to_owned();
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_rename_key(&mut self, key: KeyEvent) -> Result<()> {
        let browser = self.keybindings.browser.clone();
        if matches_binding(key, &browser.close) {
            if let Mode::Browse { rename_input, .. } = &mut self.mode {
                *rename_input = None;
            }
            self.message = "Rename cancelled".to_owned();
        } else if matches_binding(key, &browser.open) {
            let rename = match &self.mode {
                Mode::Browse {
                    notes,
                    selected,
                    rename_input: Some(input),
                    ..
                } => notes
                    .get(*selected)
                    .map(|note| (note.id, input.trim().to_owned())),
                _ => None,
            };

            if let Some((note_id, title)) = rename {
                if title.is_empty() {
                    self.message = "A note name cannot be empty".to_owned();
                    return Ok(());
                }

                self.db.rename_note(note_id, &title)?;
                if let Some(current_note) = &mut self.note {
                    if current_note.id == note_id {
                        current_note.title = title.clone();
                    }
                }
                if let Mode::Browse { rename_input, .. } = &mut self.mode {
                    *rename_input = None;
                }
                self.refresh_browser()?;
                self.message = format!("Renamed to {title}");
            }
        } else {
            match key.code {
                KeyCode::Backspace => {
                    if let Mode::Browse {
                        rename_input: Some(input),
                        ..
                    } = &mut self.mode
                    {
                        input.pop();
                    }
                }
                KeyCode::Char(character)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    if let Mode::Browse {
                        rename_input: Some(input),
                        ..
                    } = &mut self.mode
                    {
                        input.push(character);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn save(&mut self) -> Result<()> {
        if let Some(note) = &mut self.note {
            note.body = self.editor.body();
            self.db.save_note(note)?;
            self.dirty = false;
            self.last_edit_at = None;
            self.message = format!("Saved at {}", chrono::Local::now().format("%H:%M:%S"));
        }
        Ok(())
    }

    fn save_if_dirty(&mut self) -> Result<()> {
        if self.dirty {
            self.save()?;
        }
        Ok(())
    }

    fn autosave_if_idle(&mut self) -> Result<()> {
        let is_idle = self
            .last_edit_at
            .is_some_and(|edited_at| edited_at.elapsed() >= AUTOSAVE_DELAY);

        if self.dirty && is_idle {
            self.save()?;
            self.message = format!("Autosaved at {}", chrono::Local::now().format("%H:%M:%S"),);
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        let body = self.editor.body();
        if body.trim().is_empty() {
            if let Some(note) = self.note.take() {
                self.db.delete_note(note.id)?;
            }
            self.dirty = false;
            self.last_edit_at = None;
            return Ok(());
        }

        self.save_if_dirty()
    }

    fn open_browser(&mut self, kind: BrowserKind) -> Result<()> {
        self.save_if_dirty()?;
        let notes = match kind {
            BrowserKind::Directory => self.db.list_notes()?,
            BrowserKind::FindFiles => self.db.find_notes("")?,
            BrowserKind::LiveGrep => Vec::new(),
        };
        self.editor_mode = EditorMode::Normal;
        self.mode = Mode::Browse {
            query: String::new(),
            notes,
            selected: 0,
            rename_input: None,
            delete_confirmation: None,
            kind,
        };
        Ok(())
    }

    fn refresh_browser(&mut self) -> Result<()> {
        if let Mode::Browse {
            query,
            notes,
            selected,
            kind,
            ..
        } = &mut self.mode
        {
            *notes = match kind {
                BrowserKind::Directory => {
                    if query.is_empty() {
                        self.db.list_notes()?
                    } else {
                        self.db.find_notes(query)?
                    }
                }
                BrowserKind::FindFiles => self.db.find_notes(query)?,
                BrowserKind::LiveGrep => self.db.grep_notes(query)?,
            };
            *selected = 0;
        }
        Ok(())
    }

    fn cycle_theme(&mut self) -> Result<()> {
        self.theme_index = (self.theme_index + 1) % THEMES.len();
        let theme_name = THEMES[self.theme_index].name;
        self.db.set_setting("theme", theme_name)?;
        self.message = format!("Background: {theme_name}");
        Ok(())
    }
}

fn main() -> Result<()> {
    let database_path = database_path()?;
    let db = Database::open(&database_path)
        .with_context(|| format!("could not open {}", database_path.display()))?;
    db.purge_expired_archives()?;
    let keybindings = Keybindings::load()?;
    let mut app = App::new(db, keybindings)?;

    enable_raw_mode()?;
    let mut output = stdout();
    execute!(output, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(output);
    let mut terminal = Terminal::new(backend)?;

    let exit_requested = Arc::new(AtomicBool::new(false));
    for signal in [SIGHUP, SIGINT, SIGTERM] {
        flag::register(signal, Arc::clone(&exit_requested))?;
    }

    let run_result = run(&mut terminal, &mut app, &exit_requested);
    let save_result = app.finish();

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        SetCursorStyle::DefaultUserShape,
        LeaveAlternateScreen
    )?;
    terminal.show_cursor()?;
    run_result?;
    save_result
}

fn run(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    exit_requested: &AtomicBool,
) -> Result<()> {
    while !app.should_quit {
        if exit_requested.load(Ordering::Relaxed) {
            app.should_quit = true;
            continue;
        }

        terminal.draw(|frame| draw(frame, app))?;
        let cursor_style =
            if matches!(app.mode, Mode::Editing) && matches!(app.editor_mode, EditorMode::Insert) {
                SetCursorStyle::BlinkingBar
            } else {
                SetCursorStyle::SteadyBlock
            };
        execute!(terminal.backend_mut(), cursor_style)?;
        if event::poll(Duration::from_millis(250))? {
            if let Event::Key(key) = event::read()? {
                app.handle_key(key)?;
            }
        }
        app.autosave_if_idle()?;
    }
    Ok(())
}

fn database_path() -> Result<PathBuf> {
    let base = dirs::data_local_dir().context("could not determine your user data directory")?;
    let directory = base.join("shellnote");
    fs::create_dir_all(&directory)?;
    Ok(directory.join("notes.sqlite3"))
}

fn draw(frame: &mut Frame, app: &mut App) {
    let theme = app.theme();
    frame.render_widget(
        Block::default().style(Style::default().bg(theme.background)),
        frame.area(),
    );

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(frame.area());

    draw_header(frame, app, sections[0], theme);
    draw_editor(frame, app, sections[1], theme);
    draw_footer(frame, app, sections[2], theme);

    match &app.mode {
        Mode::NewTitle { input } => draw_title_dialog(frame, input, theme),
        Mode::Browse {
            query,
            notes,
            selected,
            rename_input,
            delete_confirmation,
            kind,
        } => {
            draw_browser(frame, query, notes, *selected, *kind, theme);
            if let Some(input) = rename_input {
                draw_rename_dialog(frame, input, theme);
            }
            if let Some((_, title)) = delete_confirmation {
                draw_delete_confirmation_dialog(frame, title, theme);
            }
        }
        Mode::Editing => {}
    }
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect, theme: Theme) {
    let title = app
        .note
        .as_ref()
        .map_or("New note", |note| note.title.as_str());
    let dirty = if app.dirty { "  •" } else { "" };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                " shellnote ",
                Style::default()
                    .fg(theme.background)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {title}{dirty}"),
                Style::default().fg(theme.foreground).bg(theme.background),
            ),
        ])),
        area,
    );
}

fn draw_editor(frame: &mut Frame, app: &mut App, area: Rect, theme: Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let width = area.width as usize;
    if app.editor_width != width {
        app.editor_width = width;
        app.preferred_visual_column = None;
    }
    let visible_height = area.height as usize;
    let (rows, cursor_row, cursor_column) =
        wrapped_editor_rows(app.editor.lines(), app.editor.cursor(), width);
    app.editor.keep_cursor_visible(cursor_row, visible_height);
    let scroll = app.editor.scroll();
    let selection = app.selection();
    let text: Vec<Line<'static>> = rows
        .iter()
        .skip(scroll)
        .take(visible_height)
        .map(|row| styled_editor_row(row, selection, theme))
        .collect();
    frame.render_widget(
        Paragraph::new(text).style(Style::default().fg(theme.foreground).bg(theme.background)),
        area,
    );

    if matches!(app.mode, Mode::Editing) && !matches!(app.editor_mode, EditorMode::Command { .. }) {
        let visible_row = cursor_row.saturating_sub(scroll) as u16;
        let visible_column = cursor_column.min(area.width.saturating_sub(1) as usize) as u16;
        frame.set_cursor_position((area.x + visible_column, area.y + visible_row));
    }
}

fn wrapped_editor_rows(
    lines: &[String],
    cursor: (usize, usize),
    width: usize,
) -> (Vec<WrappedRow>, usize, usize) {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut cursor_visual_row = 0;
    let mut cursor_visual_column = 0;

    for (line_index, line) in lines.iter().enumerate() {
        let ranges = wrapped_ranges(line, width);
        let first_visual_row = rows.len();

        if line_index == cursor.0 {
            let cursor_byte = byte_index(line, cursor.1);
            let segment_index = ranges
                .iter()
                .enumerate()
                .find_map(|(index, (_, end))| {
                    let is_last = index + 1 == ranges.len();
                    (cursor_byte < *end || is_last).then_some(index)
                })
                .unwrap_or(0);
            let (start, _) = ranges[segment_index];
            cursor_visual_row = first_visual_row + segment_index;
            cursor_visual_column = line[start..cursor_byte].width();
        }

        rows.extend(ranges.into_iter().map(|(start, end)| WrappedRow {
            text: line[start..end].to_owned(),
            logical_row: line_index,
            start_column: line[..start].chars().count(),
        }));
    }

    (rows, cursor_visual_row, cursor_visual_column)
}

fn character_offset_at_width(text: &str, target_width: usize) -> usize {
    let mut width = 0;
    let mut characters = 0;
    for character in text.chars() {
        let character_width = character.width().unwrap_or(0);
        if width + character_width > target_width {
            break;
        }
        width += character_width;
        characters += 1;
    }
    characters
}

fn styled_editor_row(
    row: &WrappedRow,
    selection: Option<Selection>,
    theme: Theme,
) -> Line<'static> {
    let selected_style = Style::default().fg(theme.background).bg(theme.accent);
    let normal_style = Style::default().fg(theme.foreground).bg(theme.background);

    if row.text.is_empty() {
        let selected = matches!(
            selection,
            Some(Selection::Lines { start, end })
                if row.logical_row >= start && row.logical_row <= end
        );
        return Line::from(Span::styled(
            if selected { " " } else { "" }.to_owned(),
            if selected {
                selected_style
            } else {
                normal_style
            },
        ));
    }

    let spans = row
        .text
        .chars()
        .enumerate()
        .map(|(offset, character)| {
            let position = (row.logical_row, row.start_column + offset);
            let selected = match selection {
                Some(Selection::Characters { start, end }) => position >= start && position <= end,
                Some(Selection::Lines { start, end }) => {
                    row.logical_row >= start && row.logical_row <= end
                }
                None => false,
            };
            Span::styled(
                character.to_string(),
                if selected {
                    selected_style
                } else {
                    normal_style
                },
            )
        })
        .collect::<Vec<_>>();

    Line::from(spans)
}

fn wrapped_ranges(line: &str, width: usize) -> Vec<(usize, usize)> {
    if line.is_empty() {
        return vec![(0, 0)];
    }

    let characters: Vec<(usize, char)> = line.char_indices().collect();
    let mut ranges = Vec::new();
    let mut start_index = 0;

    while start_index < characters.len() {
        let mut index = start_index;
        let mut current_width = 0;
        let mut last_word_break = None;
        let mut end_index = characters.len();

        while index < characters.len() {
            let character = characters[index].1;
            let character_width = character.width().unwrap_or(0);

            if index > start_index && current_width + character_width > width {
                end_index = if character.is_whitespace() {
                    // Keep a boundary space with the preceding visual row. If
                    // it lands just outside the viewport it is harmlessly
                    // clipped, while the next row begins at the next word.
                    index + 1
                } else {
                    // Prefer the most recent word boundary. A word wider than
                    // the viewport has no boundary, so hard-wrap that word.
                    last_word_break.unwrap_or(index)
                };
                break;
            }

            current_width += character_width;
            if character.is_whitespace() {
                last_word_break = Some(index + 1);
            }
            index += 1;
        }

        if end_index <= start_index {
            end_index = start_index + 1;
        }

        let start_byte = characters[start_index].0;
        let end_byte = characters
            .get(end_index)
            .map_or(line.len(), |(byte, _)| *byte);
        ranges.push((start_byte, end_byte));
        start_index = end_index;
    }

    ranges
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect, theme: Theme) {
    let content = match &app.editor_mode {
        EditorMode::Command { input } if matches!(app.mode, Mode::Editing) => {
            format!(":{input}")
        }
        EditorMode::Insert => "-- INSERT --".to_owned(),
        EditorMode::Visual { .. } => "-- VISUAL --".to_owned(),
        EditorMode::VisualLine { .. } => "-- VISUAL LINE --".to_owned(),
        EditorMode::Normal | EditorMode::Command { .. } => app.message.clone(),
    };
    frame.render_widget(
        Paragraph::new(format!(" {content}"))
            .style(Style::default().fg(theme.background).bg(theme.foreground)),
        area,
    );

    if let EditorMode::Command { input } = &app.editor_mode {
        if matches!(app.mode, Mode::Editing) {
            let cursor_x = area.x + 2 + input.width() as u16;
            frame.set_cursor_position((cursor_x.min(area.right().saturating_sub(1)), area.y));
        }
    }
}

fn draw_title_dialog(frame: &mut Frame, input: &str, theme: Theme) {
    let area = centered_fixed_height_rect(64, 7, frame.area());
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title(" New note ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.accent))
        .style(Style::default().bg(theme.background).fg(theme.foreground));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(
        Paragraph::new(vec![
            Line::raw("Title (Enter uses the current date and time):"),
            Line::raw(""),
            Line::styled(format!("> {input}"), Style::default().fg(theme.accent)),
        ]),
        inner,
    );
    let cursor_x = inner.x + 2 + input.width() as u16;
    frame.set_cursor_position((
        cursor_x.min(inner.right().saturating_sub(1)),
        (inner.y + 2).min(inner.bottom().saturating_sub(1)),
    ));
}

fn draw_browser(
    frame: &mut Frame,
    query: &str,
    notes: &[Note],
    selected: usize,
    kind: BrowserKind,
    theme: Theme,
) {
    let area = centered_rect(82, 78, frame.area());
    frame.render_widget(Clear, area);
    let title = match kind {
        BrowserKind::Directory => " Notes ",
        BrowserKind::FindFiles => " Find files — name or date ",
        BrowserKind::LiveGrep => " Live grep — entry contents ",
    };
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.accent))
        .style(Style::default().bg(theme.background).fg(theme.foreground));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(1)])
        .split(inner);
    frame.render_widget(
        Paragraph::new(format!("Search: {query}"))
            .style(Style::default().fg(theme.accent).bg(theme.background)),
        sections[0],
    );

    let items: Vec<ListItem<'_>> = notes
        .iter()
        .map(|note| {
            let preview = match kind {
                BrowserKind::LiveGrep => matching_line(&note.body, query),
                BrowserKind::Directory => note
                    .body
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("")
                    .trim(),
                BrowserKind::FindFiles => "",
            };
            let created_at = display_datetime(&note.created_at);
            ListItem::new(Line::from(vec![
                Span::styled(&note.title, Style::default().add_modifier(Modifier::BOLD)),
                Span::styled(
                    format!("  {created_at}"),
                    Style::default().add_modifier(Modifier::DIM),
                ),
                Span::raw(if preview.is_empty() {
                    String::new()
                } else {
                    format!("  —  {preview}")
                }),
            ]))
        })
        .collect();
    let mut state = ListState::default().with_selected((!notes.is_empty()).then_some(selected));
    frame.render_stateful_widget(
        List::new(items)
            .highlight_symbol("› ")
            .highlight_style(
                Style::default()
                    .fg(theme.background)
                    .bg(theme.foreground)
                    .add_modifier(Modifier::BOLD)
                    .remove_modifier(Modifier::DIM),
            )
            .style(Style::default().fg(theme.foreground).bg(theme.background)),
        sections[1],
        &mut state,
    );
}

fn draw_delete_confirmation_dialog(frame: &mut Frame, title: &str, theme: Theme) {
    let area = centered_rect(52, 20, frame.area());
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title(" Archive note ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.accent))
        .style(Style::default().bg(theme.background).fg(theme.foreground));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(
        Paragraph::new(vec![
            Line::raw(format!("Archive “{title}” for 30 days?")),
            Line::raw(""),
            Line::styled(
                "y = archive    n = cancel",
                Style::default().fg(theme.accent),
            ),
        ]),
        inner,
    );
}

fn display_datetime(value: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| value.chars().take(16).collect())
}

fn matching_line<'a>(body: &'a str, query: &str) -> &'a str {
    let query = query.to_lowercase();
    body.lines()
        .find(|line| line.to_lowercase().contains(&query))
        .unwrap_or("")
        .trim()
}

fn draw_rename_dialog(frame: &mut Frame, input: &str, theme: Theme) {
    let area = centered_fixed_height_rect(62, 7, frame.area());
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title(" Rename note ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.accent))
        .style(Style::default().bg(theme.background).fg(theme.foreground));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(
        Paragraph::new(format!("> {input}"))
            .style(Style::default().fg(theme.accent).bg(theme.background)),
        inner,
    );
    let cursor_x = inner.x + 2 + input.width() as u16;
    frame.set_cursor_position((cursor_x.min(inner.right().saturating_sub(1)), inner.y));
}

fn centered_fixed_height_rect(percent_x: u16, height: u16, area: Rect) -> Rect {
    let height = height.min(area.height);
    let y = area.y + area.height.saturating_sub(height) / 2;
    let vertical = Rect::new(area.x, y, area.width, height);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical)[1]
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_editor_content_to_the_available_width() {
        let lines = vec!["abcdefgh".to_owned(), "xy".to_owned()];

        let (rows, cursor_row, cursor_column) = wrapped_editor_rows(&lines, (0, 6), 4);

        let text = rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>();
        assert_eq!(text, vec!["abcd", "efgh", "xy"]);
        assert_eq!((cursor_row, cursor_column), (1, 2));
    }

    #[test]
    fn wrapping_respects_wide_unicode_characters() {
        let lines = vec!["ab界cd".to_owned()];

        let (rows, _, _) = wrapped_editor_rows(&lines, (0, 0), 4);

        let text = rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>();
        assert_eq!(text, vec!["ab界", "cd"]);
    }

    #[test]
    fn wrapping_prefers_word_boundaries() {
        let lines = vec!["alpha beta gamma".to_owned()];

        let (rows, _, _) = wrapped_editor_rows(&lines, (0, 0), 10);

        let text = rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>();
        assert_eq!(text, vec!["alpha beta ", "gamma"]);
    }

    #[test]
    fn wrapping_splits_a_word_only_when_it_is_too_wide() {
        let lines = vec!["short extraordinary".to_owned()];

        let (rows, _, _) = wrapped_editor_rows(&lines, (0, 0), 8);

        let text = rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>();
        assert_eq!(text, vec!["short ", "extraord", "inary"]);
    }

    #[test]
    fn live_grep_preview_returns_the_matching_line() {
        let body = "first line\nThe orange state matters\nlast line";

        assert_eq!(matching_line(body, "ORANGE"), "The orange state matters");
        assert_eq!(matching_line(body, "missing"), "");
    }
}
