use std::collections::{BTreeMap, HashMap, HashSet};

use color_eyre::eyre::{eyre, Result};
use config::{ConfigError, Value, ValueKind};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{
    de::{value::Error as ValueError, IntoDeserializer},
    Deserialize,
};

use super::written_in;

/// The only screen that has keybindings.
const HOME: &str = "Home";

/// Action names v0.1.1 accepted in a configuration and nostui no longer has. The
/// configuration it shipped binds `<Ctrl-z>` to the first, so refusing them would stop
/// everyone who started from a copy of that file.
///
/// To be removed in 0.3.0, which makes them unknown actions like any other.
const RETIRED_ACTIONS: [&str; 6] = ["Suspend", "Tick", "Render", "Resume", "Refresh", "Help"];

// Screen-specific keybindings
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyBindings {
    pub home: HashMap<KeyEvent, Action>,
}

/// The keybindings of one configuration, before the defaults are merged in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct UserKeyBindings {
    bindings: KeyBindings,
    /// Keys bound to one of [`RETIRED_ACTIONS`]. Kept apart from keys nobody mentioned: a
    /// default on one of these would make a key that did nothing in v0.1.1 act, and `f`
    /// and `t` publish.
    unbound: HashSet<KeyEvent>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub enum Action {
    // Navigation
    ScrollUp,
    ScrollDown,
    ScrollToTop,
    ScrollToBottom,
    Unselect,

    // Compose/interactions
    NewTextNote,
    ReplyTextNote,
    React,
    Repost,

    // Tab management
    OpenAuthorTimeline,
    OpenMentionTimeline,
    CloseCurrentTab,
    PrevTab,
    NextTab,

    // System
    Quit,
    SubmitTextNote,
}

impl Action {
    /// Whether holding the key goes on doing this.
    ///
    /// What is published cannot be recalled, so it takes a press each. Everything else
    /// goes on, closing tabs included: a held key cannot be told from one pressed twice
    /// quickly, and ignoring somebody who closes two tabs in a row costs more than a tab
    /// that can be opened again. There is no wildcard, so that a new action has to say
    /// which it is (#543).
    pub fn repeats(&self) -> bool {
        match self {
            Self::ScrollUp
            | Self::ScrollDown
            | Self::ScrollToTop
            | Self::ScrollToBottom
            | Self::Unselect
            | Self::NewTextNote
            | Self::ReplyTextNote
            | Self::OpenAuthorTimeline
            | Self::OpenMentionTimeline
            | Self::CloseCurrentTab
            | Self::PrevTab
            | Self::NextTab
            | Self::Quit => true,
            Self::React | Self::Repost | Self::SubmitTextNote => false,
        }
    }
}

impl UserKeyBindings {
    /// Reads the value of `keybindings`, adding what it ignores to `warnings`.
    ///
    /// Anything that would otherwise be dropped in silence is an error that names the
    /// binding and the file: a screen that does not exist, keybindings under no screen,
    /// and a sequence of keys, which nothing would ever match.
    pub(super) fn read(value: Value, warnings: &mut Vec<String>) -> Result<Self, ConfigError> {
        let mut read = Self::default();

        for (screen, value) in table("keybindings", value)? {
            let name = format!("keybindings.{screen}");
            if screen != HOME {
                let problem = if matches!(value.kind, ValueKind::String(_)) {
                    format!("is not inside a screen: move it into `keybindings.{HOME}`")
                } else {
                    format!("is not a screen nostui has: the only one is `{HOME}`")
                };
                return Err(invalid(&name, &written_in(&value), &problem));
            }

            for (raw_key, value) in table(&name, value)? {
                let name = format!("{name}.{raw_key}");
                let file = written_in(&value);
                let key = parse_binding(&raw_key)
                    .map_err(|problem| invalid(&name, &file, &problem.to_string()))?;
                let ValueKind::String(action) = value.kind else {
                    return Err(invalid(&name, &file, "has to be the name of an action"));
                };

                if RETIRED_ACTIONS.contains(&action.as_str()) {
                    warnings.push(format!(
                        "`{name}`{file} is ignored: nostui no longer has the action \
                         `{action}`, and will refuse to start with it from 0.3.0"
                    ));
                    read.unbound.insert(key);
                } else {
                    let action = Action::deserialize(action.into_deserializer())
                        .map_err(|e: ValueError| invalid(&name, &file, &format!("has an {e}")))?;
                    read.bindings.home.insert(key, action);
                }
            }
        }

        Ok(read)
    }

    /// These keybindings, with `defaults` on the keys they say nothing about.
    pub(super) fn over(self, defaults: Self) -> KeyBindings {
        let mut home = defaults.bindings.home;
        home.retain(|key, _| !self.unbound.contains(key));
        home.extend(self.bindings.home);

        KeyBindings { home }
    }
}

fn invalid(name: &str, file: &str, problem: &str) -> ConfigError {
    ConfigError::Message(format!("`{name}`{file} {problem}"))
}

/// Sorted, so that which error is reported, and which of two spellings of one key wins,
/// is the same on every start.
fn table(name: &str, value: Value) -> Result<BTreeMap<String, Value>, ConfigError> {
    let file = written_in(&value);
    match value.kind {
        ValueKind::Table(table) => Ok(table.into_iter().collect()),
        _ => Err(invalid(name, &file, "has to be a table of keybindings")),
    }
}

/// The one key a binding names.
fn parse_binding(raw: &str) -> Result<KeyEvent> {
    match parse_key_sequence(raw)?.as_slice() {
        [key] => Ok(*key),
        _ => Err(eyre!(
            "is a sequence of keys, which nostui does not support: bind a single key"
        )),
    }
}

pub fn parse_key_event(raw: &str) -> Result<KeyEvent> {
    let raw_lower = raw.to_ascii_lowercase();
    let (remaining, modifiers) = extract_modifiers(&raw_lower);
    parse_key_code_with_modifiers(remaining, modifiers)
}

fn extract_modifiers(raw: &str) -> (&str, KeyModifiers) {
    let mut modifiers = KeyModifiers::empty();
    let mut current = raw;

    loop {
        match current {
            rest if rest.starts_with("ctrl-") => {
                modifiers.insert(KeyModifiers::CONTROL);
                current = &rest[5..];
            }
            rest if rest.starts_with("alt-") => {
                modifiers.insert(KeyModifiers::ALT);
                current = &rest[4..];
            }
            rest if rest.starts_with("shift-") => {
                modifiers.insert(KeyModifiers::SHIFT);
                current = &rest[6..];
            }
            _ => break, // break out of the loop if no known prefix is detected
        };
    }

    (current, modifiers)
}

fn parse_key_code_with_modifiers(raw: &str, mut modifiers: KeyModifiers) -> Result<KeyEvent> {
    let c = match raw {
        "esc" => KeyCode::Esc,
        "enter" => KeyCode::Enter,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "backtab" => {
            modifiers.insert(KeyModifiers::SHIFT);
            KeyCode::BackTab
        }
        "backspace" => KeyCode::Backspace,
        "delete" => KeyCode::Delete,
        "insert" => KeyCode::Insert,
        "f1" => KeyCode::F(1),
        "f2" => KeyCode::F(2),
        "f3" => KeyCode::F(3),
        "f4" => KeyCode::F(4),
        "f5" => KeyCode::F(5),
        "f6" => KeyCode::F(6),
        "f7" => KeyCode::F(7),
        "f8" => KeyCode::F(8),
        "f9" => KeyCode::F(9),
        "f10" => KeyCode::F(10),
        "f11" => KeyCode::F(11),
        "f12" => KeyCode::F(12),
        "space" => KeyCode::Char(' '),
        "hyphen" => KeyCode::Char('-'),
        "minus" => KeyCode::Char('-'),
        "tab" => KeyCode::Tab,
        c if c.len() == 1 => {
            let mut c = c
                .chars()
                .next()
                .expect("c has exactly one char because c.len() == 1");
            if modifiers.contains(KeyModifiers::SHIFT) {
                c = c.to_ascii_uppercase();
            }
            KeyCode::Char(c)
        }
        _ => return Err(eyre!("names a key nostui does not know: {raw}")),
    };
    Ok(KeyEvent::new(c, modifiers))
}

pub fn key_event_to_string(key_event: &KeyEvent) -> String {
    let char;
    let key_code = match key_event.code {
        KeyCode::Backspace => "backspace",
        KeyCode::Enter => "enter",
        KeyCode::Left => "left",
        KeyCode::Right => "right",
        KeyCode::Up => "up",
        KeyCode::Down => "down",
        KeyCode::Home => "home",
        KeyCode::End => "end",
        KeyCode::PageUp => "pageup",
        KeyCode::PageDown => "pagedown",
        KeyCode::Tab => "tab",
        KeyCode::BackTab => "backtab",
        KeyCode::Delete => "delete",
        KeyCode::Insert => "insert",
        KeyCode::F(c) => {
            char = format!("f({c})");
            &char
        }
        KeyCode::Char(' ') => "space",
        KeyCode::Char(c) => {
            char = c.to_string();
            &char
        }
        KeyCode::Esc => "esc",
        KeyCode::Null => "",
        KeyCode::CapsLock => "",
        KeyCode::Menu => "",
        KeyCode::ScrollLock => "",
        KeyCode::Media(_) => "",
        KeyCode::NumLock => "",
        KeyCode::PrintScreen => "",
        KeyCode::Pause => "",
        KeyCode::KeypadBegin => "",
        KeyCode::Modifier(_) => "",
    };

    let mut modifiers = Vec::with_capacity(3);

    if key_event.modifiers.intersects(KeyModifiers::CONTROL) {
        modifiers.push("ctrl");
    }

    if key_event.modifiers.intersects(KeyModifiers::SHIFT) {
        modifiers.push("shift");
    }

    if key_event.modifiers.intersects(KeyModifiers::ALT) {
        modifiers.push("alt");
    }

    let mut key = modifiers.join("-");

    if !key.is_empty() {
        key.push('-');
    }
    key.push_str(key_code);

    key
}

fn parse_key_sequence(raw: &str) -> Result<Vec<KeyEvent>> {
    if raw.chars().filter(|c| *c == '>').count() != raw.chars().filter(|c| *c == '<').count() {
        return Err(eyre!("has a `<` or `>` without its pair"));
    }
    let raw = if !raw.contains("><") {
        let raw = raw.strip_prefix('<').unwrap_or(raw);
        let raw = raw.strip_prefix('>').unwrap_or(raw);
        raw
    } else {
        raw
    };
    let sequences = raw
        .split("><")
        .map(|seq| {
            if let Some(s) = seq.strip_prefix('<') {
                s
            } else if let Some(s) = seq.strip_suffix('>') {
                s
            } else {
                seq
            }
        })
        .collect::<Vec<_>>();

    sequences.into_iter().map(parse_key_event).collect()
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn simple_keys() -> Result<()> {
        assert_eq!(
            parse_key_event("a")?,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::empty())
        );

        assert_eq!(
            parse_key_event("enter")?,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty())
        );

        assert_eq!(
            parse_key_event("esc")?,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::empty())
        );

        Ok(())
    }

    #[test]
    fn with_modifiers() -> Result<()> {
        assert_eq!(
            parse_key_event("ctrl-a")?,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)
        );

        assert_eq!(
            parse_key_event("alt-enter")?,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)
        );

        assert_eq!(
            parse_key_event("shift-esc")?,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::SHIFT)
        );

        Ok(())
    }

    #[test]
    fn multiple_modifiers() -> Result<()> {
        assert_eq!(
            parse_key_event("ctrl-alt-a")?,
            KeyEvent::new(
                KeyCode::Char('a'),
                KeyModifiers::CONTROL | KeyModifiers::ALT
            )
        );

        assert_eq!(
            parse_key_event("ctrl-shift-enter")?,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL | KeyModifiers::SHIFT)
        );

        Ok(())
    }

    #[test]
    fn reverse_multiple_modifiers() {
        assert_eq!(
            key_event_to_string(&KeyEvent::new(
                KeyCode::Char('a'),
                KeyModifiers::CONTROL | KeyModifiers::ALT
            )),
            "ctrl-alt-a".to_string()
        );
    }

    #[test]
    fn invalid_keys() {
        assert!(parse_key_event("invalid-key").is_err());
        assert!(parse_key_event("ctrl-invalid-key").is_err());
    }

    #[test]
    fn case_insensitivity() -> Result<()> {
        assert_eq!(
            parse_key_event("CTRL-a")?,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)
        );

        assert_eq!(
            parse_key_event("AlT-eNtEr")?,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)
        );

        Ok(())
    }
}
