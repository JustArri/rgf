use super::{LineEdit, Prompt, Step, Theme, to_u16};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    text::{Line, Span},
    widgets::Paragraph,
};

type Validator = Box<dyn Fn(&str) -> Result<(), String>>;

pub struct Input {
    question: String,

    /// Shown before the text and part of the answer, e.g. `feature-`.
    prefix: String,

    edit: LineEdit,
    validate: Validator,
    error: Option<String>,
    hint: String,

    /// What Esc does, as shown in the hint.
    esc: &'static str,
}

impl Input {
    pub fn new(question: &str, initial: &str) -> Self {
        Self {
            question: question.to_owned(),
            prefix: String::new(),
            edit: LineEdit::new(initial),
            validate: Box::new(|_| Ok(())),
            error: None,
            hint: String::new(),
            esc: "cancel",
        }
    }

    pub fn prefix(mut self, prefix: &str) -> Self {
        self.prefix = prefix.to_owned();
        self
    }

    /// Checked on Enter with the whole answer (prefix included).
    pub fn validate(mut self, validate: impl Fn(&str) -> Result<(), String> + 'static) -> Self {
        self.validate = Box::new(validate);
        self
    }

    pub fn hint(mut self, hint: &str) -> Self {
        self.hint = hint.to_owned();
        self
    }

    /// For a field opened from a list, which Esc returns to.
    pub fn esc_goes_back(mut self) -> Self {
        self.esc = "back";
        self
    }

    fn answer(&self) -> String {
        format!("{}{}", self.prefix, self.edit.text())
    }
}

impl Prompt for Input {
    type Output = String;

    fn height(&self) -> u16 {
        3
    }

    fn render(&self, frame: &mut Frame, theme: &Theme) {
        let area = frame.area();

        let question = Line::from(vec![theme.mark(), Span::raw(self.question.clone())]);

        let field = Line::from(vec![
            Span::styled("  › ", theme.accent()),
            Span::styled(self.prefix.clone(), theme.dim()),
            Span::raw(self.edit.text().to_owned()),
        ]);

        let status = match &self.error {
            Some(error) => Line::styled(format!("  {error}"), theme.error()),

            None if self.hint.is_empty() => {
                Line::styled(format!("  Enter accept · Esc {}", self.esc), theme.dim())
            }

            None => Line::styled(
                format!("  {} · Enter accept · Esc {}", self.hint, self.esc),
                theme.dim(),
            ),
        };

        frame.render_widget(Paragraph::new(vec![question]), Rect { height: 1, ..area });

        // keep the cursor visible when the text is wider than the terminal
        let before = 4 + to_u16(Span::raw(self.prefix.as_str()).width()) + self.edit.cursor_width();
        let scroll = before.saturating_sub(area.width.saturating_sub(1));

        let field_area = Rect { y: area.y + 1, height: 1, ..area };
        frame.render_widget(Paragraph::new(field).scroll((0, scroll)), field_area);

        let status_area = Rect { y: area.y + 2, height: 1, ..area };
        frame.render_widget(Paragraph::new(status), status_area);

        frame.set_cursor_position(Position::new(area.x + before - scroll, area.y + 1));
    }

    fn handle(&mut self, key: KeyEvent) -> Step<String> {
        match key.code {
            KeyCode::Enter => {
                let answer = self.answer();

                match (self.validate)(&answer) {
                    Ok(()) => return Step::Done(answer),
                    Err(e) => self.error = Some(e),
                }
            }

            KeyCode::Esc => return Step::Cancel,

            _ => {
                if self.edit.handle(key) {
                    self.error = None;
                }
            }
        }

        Step::Continue
    }

    fn question(&self) -> String {
        self.question.clone()
    }

    fn describe(&self, answer: &String) -> String {
        if answer.is_empty() { "(empty)".to_owned() } else { answer.clone() }
    }
}
