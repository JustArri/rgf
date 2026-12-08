use super::{Prompt, Step, Theme, to_u16};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};

pub struct Confirm {
    question: String,
    details: Vec<String>,
    yes: bool,
}

impl Confirm {
    pub fn new(question: &str, default: bool) -> Self {
        Self { question: question.to_owned(), details: Vec::new(), yes: default }
    }

    /// Lines shown under the question, e.g. what is going to happen.
    pub fn details(mut self, lines: Vec<String>) -> Self {
        self.details = lines;
        self
    }
}

impl Prompt for Confirm {
    type Output = bool;

    fn height(&self) -> u16 {
        to_u16(self.details.len() + 2)
    }

    fn render(&self, frame: &mut Frame, theme: &Theme) {
        let area = frame.area();

        let button = |label: &'static str, on: bool| {
            let style = if on { theme.selected() } else { theme.dim() };

            Span::styled(format!(" {label} "), style)
        };

        let question = Line::from(vec![
            theme.mark(),
            Span::raw(self.question.clone()),
            Span::raw("  "),
            button("Yes", self.yes),
            Span::raw(" "),
            button("No", !self.yes),
        ]);

        let mut lines = vec![question];

        for detail in &self.details {
            lines.push(Line::styled(format!("  {detail}"), theme.dim()));
        }

        frame.render_widget(Paragraph::new(lines), area);

        let hint = Line::styled("  ←/→ choose · y/n · Enter confirm · Esc no", theme.dim());
        let bottom = Rect { y: area.bottom().saturating_sub(1), height: 1, ..area };

        frame.render_widget(Paragraph::new(hint), bottom);
    }

    fn handle(&mut self, key: KeyEvent) -> Step<bool> {
        match key.code {
            KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab => {
                self.yes = !self.yes;
                Step::Continue
            }

            KeyCode::Char('y' | 'Y') => Step::Done(true),
            KeyCode::Char('n' | 'N') | KeyCode::Esc => Step::Done(false),
            KeyCode::Enter => Step::Done(self.yes),

            _ => Step::Continue,
        }
    }

    fn question(&self) -> String {
        self.question.clone()
    }

    fn describe(&self, answer: &bool) -> String {
        if *answer { "Yes".to_owned() } else { "No".to_owned() }
    }
}
