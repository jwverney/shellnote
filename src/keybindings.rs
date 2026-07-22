use std::{fs, path::PathBuf};

use anyhow::{Context, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::Deserialize;

const DEFAULT_KEYBINDINGS: &str = include_str!("../keybindings.toml");

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Keybindings {
    pub general: GeneralBindings,
    pub normal: NormalBindings,
    pub visual: VisualBindings,
    pub browser: BrowserBindings,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct GeneralBindings {
    pub normal_mode: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct NormalBindings {
    pub insert: String,
    pub open_below: String,
    pub visual: String,
    pub visual_line: String,
    pub command: String,
    pub undo: String,
    pub redo: String,
    pub paste: String,
    pub delete_line: String,
    pub file_browser: String,
    pub find_files: String,
    pub live_grep: String,
    pub left: Vec<String>,
    pub down: Vec<String>,
    pub up: Vec<String>,
    pub right: Vec<String>,
    pub line_start: Vec<String>,
    pub line_end: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct VisualBindings {
    pub delete: String,
    pub yank: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct BrowserBindings {
    pub rename: String,
    pub delete: String,
    pub open: String,
    pub close: String,
    pub up: Vec<String>,
    pub down: Vec<String>,
}

impl Keybindings {
    pub fn load() -> Result<Self> {
        let path = config_path()?;
        if !path.exists() {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&path, DEFAULT_KEYBINDINGS)?;
        }

        let contents = fs::read_to_string(&path)
            .with_context(|| format!("could not read {}", path.display()))?;
        toml::from_str(&contents)
            .with_context(|| format!("invalid keybindings in {}", path.display()))
    }
}

impl Default for GeneralBindings {
    fn default() -> Self {
        Self {
            normal_mode: "Esc".to_owned(),
        }
    }
}

impl Default for NormalBindings {
    fn default() -> Self {
        Self {
            insert: "i".to_owned(),
            open_below: "o".to_owned(),
            visual: "v".to_owned(),
            visual_line: "V".to_owned(),
            command: ":".to_owned(),
            undo: "u".to_owned(),
            redo: "C-r".to_owned(),
            paste: "p".to_owned(),
            delete_line: "dd".to_owned(),
            file_browser: "\\fb".to_owned(),
            find_files: "\\ff".to_owned(),
            live_grep: "\\fg".to_owned(),
            left: vec!["h".to_owned(), "Left".to_owned()],
            down: vec!["j".to_owned(), "Down".to_owned()],
            up: vec!["k".to_owned(), "Up".to_owned()],
            right: vec!["l".to_owned(), "Right".to_owned()],
            line_start: vec!["0".to_owned(), "Home".to_owned()],
            line_end: vec!["$".to_owned(), "End".to_owned()],
        }
    }
}

impl Default for VisualBindings {
    fn default() -> Self {
        Self {
            delete: "d".to_owned(),
            yank: "y".to_owned(),
        }
    }
}

impl Default for BrowserBindings {
    fn default() -> Self {
        Self {
            rename: "R".to_owned(),
            delete: "Delete".to_owned(),
            open: "Enter".to_owned(),
            close: "Esc".to_owned(),
            up: vec!["k".to_owned(), "Up".to_owned()],
            down: vec!["j".to_owned(), "Down".to_owned()],
        }
    }
}

pub fn matches_binding(key: KeyEvent, binding: &str) -> bool {
    key_token(key).as_deref() == Some(binding)
}

pub fn matches_any(key: KeyEvent, bindings: &[String]) -> bool {
    let Some(token) = key_token(key) else {
        return false;
    };
    bindings.iter().any(|binding| binding == &token)
}

pub fn key_token(key: KeyEvent) -> Option<String> {
    match key.code {
        KeyCode::Char(character) if key.modifiers.contains(KeyModifiers::CONTROL) => {
            Some(format!("C-{}", character.to_ascii_lowercase()))
        }
        KeyCode::Char(character) if key.modifiers.contains(KeyModifiers::ALT) => {
            Some(format!("A-{character}"))
        }
        KeyCode::Char(character) => Some(character.to_string()),
        KeyCode::Enter => Some("Enter".to_owned()),
        KeyCode::Esc => Some("Esc".to_owned()),
        KeyCode::Backspace => Some("Backspace".to_owned()),
        KeyCode::Delete => Some("Delete".to_owned()),
        KeyCode::Left => Some("Left".to_owned()),
        KeyCode::Right => Some("Right".to_owned()),
        KeyCode::Up => Some("Up".to_owned()),
        KeyCode::Down => Some("Down".to_owned()),
        KeyCode::Home => Some("Home".to_owned()),
        KeyCode::End => Some("End".to_owned()),
        KeyCode::Tab => Some("Tab".to_owned()),
        _ => None,
    }
}

fn config_path() -> Result<PathBuf> {
    let base = dirs::config_dir().context("could not determine your config directory")?;
    Ok(base.join("shellnote").join("keybindings.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_keybindings_parse() {
        let bindings: Keybindings =
            toml::from_str(DEFAULT_KEYBINDINGS).expect("bundled keybindings must parse");
        assert_eq!(bindings.normal.undo, "u");
        assert_eq!(bindings.normal.file_browser, "\\fb");
        assert_eq!(bindings.normal.find_files, "\\ff");
        assert_eq!(bindings.normal.live_grep, "\\fg");
        assert_eq!(bindings.normal.paste, "p");
        assert_eq!(bindings.normal.open_below, "o");
        assert_eq!(bindings.normal.delete_line, "dd");
        assert_eq!(bindings.visual.yank, "y");
    }

    #[test]
    fn formats_control_keys() {
        let key = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert_eq!(key_token(key).as_deref(), Some("C-r"));
    }
}
