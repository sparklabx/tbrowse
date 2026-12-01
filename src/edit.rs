//! The one-line editor behind the `o`/`O` and `/` prompts. The cursor counts chars, not bytes or cells.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// A word stops at URL punctuation and space.
const SEPARATORS: &str = "/.?&=-_: ";

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Edit {
    pub text: String,
    /// In chars, 0..=char count.
    pub cursor: usize,
}

impl Edit {
    /// Cursor at the end.
    pub fn new(text: String) -> Self {
        let cursor = text.chars().count();
        Edit { text, cursor }
    }

    fn chars(&self) -> Vec<char> {
        self.text.chars().collect()
    }

    fn set(&mut self, chars: &[char], cursor: usize) {
        self.text = chars.iter().collect();
        self.cursor = cursor;
    }

    /// Where Ctrl+Left lands: one separator, or a whole run of word chars.
    fn word_left(&self) -> usize {
        let c = self.chars();
        let mut i = self.cursor;
        match c.get(i.wrapping_sub(1)) {
            Some(ch) if SEPARATORS.contains(*ch) => i -= 1,
            _ => {
                while i > 0 && !SEPARATORS.contains(c[i - 1]) {
                    i -= 1
                }
            }
        }
        i
    }

    fn word_right(&self) -> usize {
        let c = self.chars();
        let mut i = self.cursor;
        match c.get(i) {
            Some(ch) if SEPARATORS.contains(*ch) => i += 1,
            _ => {
                while i < c.len() && !SEPARATORS.contains(c[i]) {
                    i += 1
                }
            }
        }
        i
    }

    /// Handles editing keys; false for any other key (Enter, Esc, ...).
    pub fn key(&mut self, k: KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let mut c = self.chars();
        match k.code {
            // terminals send Ctrl+Backspace as Backspace+CONTROL, or as 0x08 which crossterm reads as Ctrl+H
            KeyCode::Backspace | KeyCode::Char('h') if ctrl => {
                let to = self.word_left();
                c.drain(to..self.cursor);
                self.set(&c, to);
            }
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    c.remove(self.cursor - 1);
                    self.set(&c, self.cursor - 1);
                }
            }
            KeyCode::Delete => {
                if self.cursor < c.len() {
                    c.remove(self.cursor);
                    self.set(&c, self.cursor);
                }
            }
            KeyCode::Left if ctrl => self.cursor = self.word_left(),
            KeyCode::Right if ctrl => self.cursor = self.word_right(),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(c.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = c.len(),
            KeyCode::Char(ch) if !ctrl && !k.modifiers.contains(KeyModifiers::ALT) => {
                c.insert(self.cursor, ch);
                self.set(&c, self.cursor + 1);
            }
            _ => return false,
        }
        true
    }
}
