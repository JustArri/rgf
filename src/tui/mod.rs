mod changelog;
mod confirm;
mod input;
mod select;

use crate::error::{Error, Result};
pub use changelog::ChangelogForm;
pub use confirm::Confirm;
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    style::Stylize,
    terminal,
};
pub use input::Input;
use ratatui::{
    Frame, Terminal, TerminalOptions, Viewport,
    backend::CrosstermBackend,
    style::{Color, Modifier, Style},
    text::Span,
};
pub use select::{Choice, Select};
use std::io::{self, Write};

pub enum Step<T> {
    Continue,
    Done(T),
    Cancel,
}

/// One question drawn below the cursor. Once answered, it is replaced by a
/// single line with the question and the answer.
pub trait Prompt {
    type Output;

    /// Lines the prompt needs; it gets fewer on a small terminal.
    fn height(&self) -> u16;

    fn render(&self, frame: &mut Frame, theme: &Theme);

    fn handle(&mut self, key: KeyEvent) -> Step<Self::Output>;

    /// Shown with the answer after the prompt is closed.
    fn question(&self) -> String;

    fn describe(&self, answer: &Self::Output) -> String;
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub color: bool,
}

impl Theme {
    pub fn accent(&self) -> Style {
        if self.color {
            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::BOLD)
        }
    }

    pub fn selected(&self) -> Style {
        if self.color {
            Style::new().fg(Color::Black).bg(Color::Cyan)
        } else {
            Style::new().add_modifier(Modifier::REVERSED)
        }
    }

    pub fn dim(&self) -> Style {
        Style::new().add_modifier(Modifier::DIM)
    }

    pub fn error(&self) -> Style {
        if self.color { Style::new().fg(Color::Red) } else { Style::new() }
    }

    /// `? ` before every question.
    pub fn mark(&self) -> Span<'static> {
        Span::styled("? ", self.accent())
    }
}

/// Sizes are `u16` in ratatui; anything larger does not fit a terminal anyway.
pub fn to_u16(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

/// Raw mode is left on an error or panic too.
struct RawMode;

impl RawMode {
    fn enable() -> Result<Self> {
        terminal::enable_raw_mode().map_err(Error::Terminal)?;

        Ok(RawMode)
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

fn is_interrupt(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c')
}

/// `None` when the user cancels with Esc; Ctrl-C stops rgf.
pub fn run<P: Prompt>(mut prompt: P, theme: Theme) -> Result<Option<P::Output>> {
    let rows = match terminal::size() {
        Ok((_, rows)) => rows,
        Err(_) => 24,
    };

    let height = prompt.height().min(rows.saturating_sub(1)).max(1);

    let raw = RawMode::enable()?;

    let options = TerminalOptions { viewport: Viewport::Inline(height) };
    let mut term = Terminal::with_options(CrosstermBackend::new(io::stdout()), options)
        .map_err(Error::Terminal)?;

    let mut origin;

    let result = loop {
        let frame = term.draw(|frame| prompt.render(frame, &theme)).map_err(Error::Terminal)?;
        origin = frame.buffer.area.as_position();

        let Event::Key(key) = event::read().map_err(Error::Terminal)? else {
            continue;
        };

        if key.kind != KeyEventKind::Press {
            continue;
        }

        if is_interrupt(&key) {
            break Err(Error::Interrupted);
        }

        match prompt.handle(key) {
            Step::Continue => {}
            Step::Done(answer) => break Ok(Some(answer)),
            Step::Cancel => break Ok(None),
        }
    };

    term.clear().map_err(Error::Terminal)?;

    // clear() puts the cursor back where the prompt left it; the summary
    // replaces the prompt from its first line
    term.set_cursor_position(origin).map_err(Error::Terminal)?;
    term.show_cursor().map_err(Error::Terminal)?;

    drop(term);
    drop(raw);

    let mut stdout = io::stdout();

    let question = prompt.question();

    let answer = match &result {
        Ok(Some(answer)) => prompt.describe(answer),
        Ok(None) => "cancelled".to_owned(),
        Err(_) => "interrupted".to_owned(),
    };

    if theme.color {
        let _ = writeln!(stdout, "{} {question} {}", "✔".green(), answer.cyan());
    } else {
        let _ = writeln!(stdout, "✔ {question} {answer}");
    }

    let _ = stdout.flush();

    result
}

/// Single-line text editing with the usual shell keys.
#[derive(Debug, Clone, Default)]
pub struct LineEdit {
    text: String,

    /// In characters, not bytes.
    cursor: usize,
}

impl LineEdit {
    pub fn new(text: &str) -> Self {
        Self { text: text.to_owned(), cursor: text.chars().count() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    fn byte_index(&self, chars: usize) -> usize {
        match self.text.char_indices().nth(chars) {
            Some((i, _)) => i,
            None => self.text.len(),
        }
    }

    /// Display width of the text before the cursor.
    pub fn cursor_width(&self) -> u16 {
        let before = &self.text[..self.byte_index(self.cursor)];

        to_u16(Span::raw(before).width())
    }

    /// Returns `false` for keys it does not handle.
    pub fn handle(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let len = self.text.chars().count();

        match key.code {
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = len,

            KeyCode::Char('u') if ctrl => {
                let at = self.byte_index(self.cursor);
                self.text.replace_range(..at, "");
                self.cursor = 0;
            }

            KeyCode::Char('k') if ctrl => {
                let at = self.byte_index(self.cursor);
                self.text.truncate(at);
            }

            KeyCode::Char('w') if ctrl => {
                let chars: Vec<char> = self.text.chars().collect();
                let mut start = self.cursor;

                while start > 0 && chars[start - 1] == ' ' {
                    start -= 1;
                }

                while start > 0 && chars[start - 1] != ' ' {
                    start -= 1;
                }

                let from = self.byte_index(start);
                let to = self.byte_index(self.cursor);

                self.text.replace_range(from..to, "");
                self.cursor = start;
            }

            KeyCode::Char(c) if !ctrl => {
                let at = self.byte_index(self.cursor);
                self.text.insert(at, c);
                self.cursor += 1;
            }

            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                let at = self.byte_index(self.cursor);
                self.text.remove(at);
            }

            KeyCode::Delete if self.cursor < len => {
                let at = self.byte_index(self.cursor);
                self.text.remove(at);
            }

            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(len),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = len,

            KeyCode::Backspace | KeyCode::Delete => {}

            _ => return false,
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    #[test]
    fn edits_text() {
        let mut edit = LineEdit::new("héllo");

        edit.handle(key(KeyCode::Left));
        edit.handle(key(KeyCode::Backspace));
        edit.handle(key(KeyCode::Char('L')));

        assert_eq!(edit.text(), "hélLo");
        assert_eq!(edit.cursor_width(), 4);

        edit.handle(key(KeyCode::End));
        edit.handle(key(KeyCode::Char(' ')));
        edit.handle(key(KeyCode::Char('x')));
        edit.handle(ctrl('w'));

        assert_eq!(edit.text(), "hélLo ");

        edit.handle(ctrl('u'));

        assert_eq!(edit.text(), "");
    }
}
