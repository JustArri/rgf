use super::{LineEdit, Prompt, Step, Theme, to_u16};
use crate::changelog::KEYWORDS;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    text::{Line, Span},
    widgets::Paragraph,
};

const COMMIT_ROWS: usize = 4;
const ENTRY_ROWS: usize = 6;

/// Width of the widest keyword, so entry texts line up.
const KEYWORD_WIDTH: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Editor,

    /// Index of the selected entry.
    List(usize),
}

/// Changelog entries as `(index into KEYWORDS, message)`.
pub struct ChangelogForm {
    question: String,
    commits: Vec<String>,
    entries: Vec<(usize, String)>,
    keyword: usize,
    edit: LineEdit,
    focus: Focus,
}

impl ChangelogForm {
    pub fn new(question: &str, commits: Vec<String>, default_keyword: usize) -> Self {
        Self {
            question: question.to_owned(),
            commits,
            entries: Vec::new(),
            keyword: default_keyword,
            edit: LineEdit::default(),
            focus: Focus::Editor,
        }
    }

    fn commit_rows(&self) -> usize {
        if self.commits.is_empty() { 0 } else { self.commits.len().min(COMMIT_ROWS) + 1 }
    }

    fn handle_editor(&mut self, key: KeyEvent) -> Step<Vec<(usize, String)>> {
        match key.code {
            KeyCode::Tab => self.keyword = (self.keyword + 1) % KEYWORDS.len(),
            KeyCode::BackTab => self.keyword = (self.keyword + KEYWORDS.len() - 1) % KEYWORDS.len(),

            KeyCode::Enter => {
                let text = self.edit.text().trim().to_owned();

                if text.is_empty() {
                    return Step::Done(self.entries.clone());
                }

                self.entries.push((self.keyword, text));
                self.edit.clear();
            }

            KeyCode::Esc => return Step::Cancel,

            KeyCode::Up if !self.entries.is_empty() => {
                self.focus = Focus::List(self.entries.len() - 1);
            }

            _ => {
                self.edit.handle(key);
            }
        }

        Step::Continue
    }

    fn handle_list(&mut self, key: KeyEvent, index: usize) -> Step<Vec<(usize, String)>> {
        match key.code {
            KeyCode::Up => self.focus = Focus::List(index.saturating_sub(1)),

            KeyCode::Down if index + 1 < self.entries.len() => {
                self.focus = Focus::List(index + 1);
            }

            KeyCode::Down | KeyCode::Esc => self.focus = Focus::Editor,

            // the entry moves back into the editor
            KeyCode::Enter | KeyCode::Char('e') => {
                let (keyword, text) = self.entries.remove(index);

                self.keyword = keyword;
                self.edit = LineEdit::new(&text);
                self.focus = Focus::Editor;
            }

            KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('d') => {
                self.entries.remove(index);

                if self.entries.is_empty() {
                    self.focus = Focus::Editor;
                } else {
                    self.focus = Focus::List(index.min(self.entries.len() - 1));
                }
            }

            _ => {}
        }

        Step::Continue
    }
}

impl Prompt for ChangelogForm {
    type Output = Vec<(usize, String)>;

    fn height(&self) -> u16 {
        to_u16(1 + self.commit_rows() + 1 + ENTRY_ROWS + 2)
    }

    fn render(&self, frame: &mut Frame, theme: &Theme) {
        let area = frame.area();
        let mut lines = vec![Line::from(vec![theme.mark(), Span::raw(self.question.clone())])];

        if !self.commits.is_empty() {
            lines.push(Line::styled("  Commits:", theme.dim()));

            for commit in self.commits.iter().take(COMMIT_ROWS) {
                lines.push(Line::styled(format!("    {commit}"), theme.dim()));
            }
        }

        lines.push(Line::styled("  Entries:", theme.dim()));

        // rows left for entries once the editor and the hint are drawn
        let used = lines.len() + 2;
        let rows = (area.height as usize).saturating_sub(used).max(1);

        if self.entries.is_empty() {
            lines.push(Line::styled("    none yet", theme.dim()));
        }

        let selected = match self.focus {
            Focus::List(i) => Some(i),
            Focus::Editor => None,
        };

        let last = selected.unwrap_or(self.entries.len().saturating_sub(1));
        let start = (last + 1).saturating_sub(rows);

        for (i, (keyword, text)) in self.entries.iter().enumerate().skip(start).take(rows) {
            let keyword = format!("{:KEYWORD_WIDTH$}", KEYWORDS[*keyword]);

            let line = if selected == Some(i) {
                Line::from(vec![
                    Span::styled("  › ", theme.accent()),
                    Span::styled(format!("{keyword} {text}"), theme.selected()),
                ])
            } else {
                Line::from(vec![
                    Span::raw("    "),
                    Span::styled(keyword, theme.accent()),
                    Span::raw(format!(" {text}")),
                ])
            };

            lines.push(line);
        }

        frame.render_widget(Paragraph::new(lines), area);

        let keyword = format!("‹ {} ›", KEYWORDS[self.keyword]);
        let keyword_width = to_u16(Span::raw(keyword.as_str()).width());

        let editor = Line::from(vec![
            Span::raw("  "),
            Span::styled(keyword, theme.selected()),
            Span::raw(" "),
            Span::raw(self.edit.text().to_owned()),
        ]);

        let hint = match self.focus {
            Focus::Editor => {
                "  Tab kind · Enter add · Enter on empty line done · ↑ edit entries · Esc cancel"
            }

            Focus::List(_) => "  ↑/↓ move · Enter edit · Del remove · Esc back",
        };

        let editor_area = Rect { y: area.bottom().saturating_sub(2), height: 1, ..area };
        let hint_area = Rect { y: area.bottom().saturating_sub(1), height: 1, ..area };

        // keep the cursor visible when the text is wider than the terminal
        let before = 2 + keyword_width + 1 + self.edit.cursor_width();
        let scroll = before.saturating_sub(area.width.saturating_sub(1));

        frame.render_widget(Paragraph::new(editor).scroll((0, scroll)), editor_area);
        frame.render_widget(Paragraph::new(Line::styled(hint, theme.dim())), hint_area);

        if self.focus == Focus::Editor {
            frame.set_cursor_position(Position::new(area.x + before - scroll, editor_area.y));
        }
    }

    fn handle(&mut self, key: KeyEvent) -> Step<Self::Output> {
        match self.focus {
            Focus::Editor => self.handle_editor(key),
            Focus::List(index) => self.handle_list(key, index),
        }
    }

    fn question(&self) -> String {
        self.question.clone()
    }

    fn describe(&self, entries: &Self::Output) -> String {
        match entries.len() {
            0 => "no entries".to_owned(),
            1 => "1 entry".to_owned(),
            n => format!("{n} entries"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_text(form: &mut ChangelogForm, text: &str) {
        for c in text.chars() {
            form.handle(key(KeyCode::Char(c)));
        }
    }

    #[test]
    fn collects_entries() {
        let mut form = ChangelogForm::new("q", Vec::new(), 0);

        type_text(&mut form, "New thing");
        form.handle(key(KeyCode::Enter));

        form.handle(key(KeyCode::BackTab));
        form.handle(key(KeyCode::BackTab));
        type_text(&mut form, "Bug");
        form.handle(key(KeyCode::Enter));

        // edit the first entry: it goes back into the editor
        form.handle(key(KeyCode::Up));
        form.handle(key(KeyCode::Up));
        form.handle(key(KeyCode::Enter));
        type_text(&mut form, "!");
        form.handle(key(KeyCode::Enter));

        let Step::Done(entries) = form.handle(key(KeyCode::Enter)) else {
            panic!("an empty line finishes the form");
        };

        assert_eq!(entries, vec![(4, "Bug".to_owned()), (0, "New thing!".to_owned())]);
    }

    #[test]
    fn esc_cancels() {
        let mut form = ChangelogForm::new("q", Vec::new(), 0);

        type_text(&mut form, "New thing");
        form.handle(key(KeyCode::Enter));

        assert!(matches!(form.handle(key(KeyCode::Esc)), Step::Cancel));
    }
}
