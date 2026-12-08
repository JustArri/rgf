use super::{Prompt, Step, Theme, to_u16};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};

/// Most choices shown at once; the list scrolls.
const VISIBLE: usize = 10;

pub struct Choice<T> {
    pub label: String,

    /// Shown dimmed after the label.
    pub detail: String,

    pub value: T,
}

impl<T> Choice<T> {
    pub fn new(label: impl Into<String>, value: T) -> Self {
        Self { label: label.into(), detail: String::new(), value }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }
}

pub struct Select<T> {
    question: String,
    choices: Vec<Choice<T>>,
    index: usize,
}

impl<T: Clone> Select<T> {
    pub fn new(question: &str, choices: Vec<Choice<T>>) -> Self {
        Self { question: question.to_owned(), choices, index: 0 }
    }

    pub fn default_index(mut self, index: usize) -> Self {
        self.index = index.min(self.choices.len().saturating_sub(1));
        self
    }

    fn visible(&self, rows: usize) -> std::ops::Range<usize> {
        let rows = rows.max(1);
        let start = (self.index + 1).saturating_sub(rows);

        start..(start + rows).min(self.choices.len())
    }
}

impl<T: Clone> Prompt for Select<T> {
    type Output = T;

    fn height(&self) -> u16 {
        to_u16(self.choices.len().min(VISIBLE) + 2)
    }

    fn render(&self, frame: &mut Frame, theme: &Theme) {
        let area = frame.area();

        let mut lines = vec![Line::from(vec![theme.mark(), Span::raw(self.question.clone())])];

        let rows = area.height.saturating_sub(2) as usize;

        for i in self.visible(rows) {
            let choice = &self.choices[i];
            let on = i == self.index;

            let marker = if on { Span::styled("› ", theme.accent()) } else { Span::raw("  ") };
            let label_style = if on { theme.selected() } else { Style::default() };

            let mut spans = vec![
                Span::raw("  "),
                marker,
                Span::styled(format!(" {} ", choice.label), label_style),
            ];

            if !choice.detail.is_empty() {
                spans.push(Span::styled(format!("  {}", choice.detail), theme.dim()));
            }

            lines.push(Line::from(spans));
        }

        frame.render_widget(Paragraph::new(lines), area);

        let hint = Line::styled("  ↑/↓ move · 1-9 pick · Enter choose · Esc cancel", theme.dim());
        let bottom = Rect { y: area.bottom().saturating_sub(1), height: 1, ..area };

        frame.render_widget(Paragraph::new(hint), bottom);
    }

    fn handle(&mut self, key: KeyEvent) -> Step<T> {
        let last = self.choices.len().saturating_sub(1);

        match key.code {
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                self.index = if self.index == 0 { last } else { self.index - 1 };
            }

            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.index = if self.index == last { 0 } else { self.index + 1 };
            }

            KeyCode::Home => self.index = 0,
            KeyCode::End => self.index = last,

            KeyCode::Char(c @ '1'..='9') => {
                let i = (c as usize) - ('1' as usize);

                if i <= last {
                    self.index = i;
                    return Step::Done(self.choices[i].value.clone());
                }
            }

            KeyCode::Enter if !self.choices.is_empty() => {
                return Step::Done(self.choices[self.index].value.clone());
            }

            KeyCode::Esc => return Step::Cancel,

            _ => {}
        }

        Step::Continue
    }

    fn question(&self) -> String {
        self.question.clone()
    }

    fn describe(&self, _: &T) -> String {
        match self.choices.get(self.index) {
            Some(choice) => choice.label.clone(),
            None => String::new(),
        }
    }
}
