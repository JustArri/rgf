use crate::{
    config::ColorMode,
    error::{Error, Result},
    tui::{self, Confirm, Prompt, Theme},
};
use std::{
    env,
    io::{self, BufRead, IsTerminal, Write},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Done,
    Fail,
    Skip,
}

/// omgf checks `/proc/$$/fd/1`; a redirect to a file is not a pipe.
fn stdout_is_pipe() -> bool {
    #[cfg(unix)]
    {
        use std::os::{fd::AsFd, unix::fs::FileTypeExt};

        io::stdout()
            .as_fd()
            .try_clone_to_owned()
            .map(std::fs::File::from)
            .and_then(|f| f.metadata())
            .is_ok_and(|m| m.file_type().is_fifo())
    }

    #[cfg(not(unix))]
    {
        !io::stdout().is_terminal()
    }
}

fn env_num(name: &str) -> Option<u16> {
    env::var(name).ok()?.trim().parse().ok()
}

/// omgf's questions start with `* `, which the TUI does not need.
fn question(prompt: &str) -> &str {
    prompt.strip_prefix("* ").unwrap_or(prompt)
}

pub struct Ui {
    verbose: bool,
    yes: bool,
    stdout_pipe: bool,
    colorize: bool,
    columns: u16,
    lines: u16,
    stdin_tty: bool,
    stdin: io::StdinLock<'static>,

    /// Questions are asked through the TUI; otherwise answers are read from
    /// stdin line by line, as omgf does.
    interactive: bool,

    theme: Theme,

    /// Cursor position (0-based column, row) where the status of the running
    /// progress message is written.
    saved_pos: Option<(u16, u16)>,

    /// Prefix of error messages (`<prog_name>[error]: ...`).
    prog_name: String,
}

impl Ui {
    pub fn new(verbose: bool, yes: bool, color: ColorMode, prog_name: &str) -> Self {
        let stdout_pipe = stdout_is_pipe();
        let size = crossterm::terminal::size().ok();

        let colorize = match color {
            ColorMode::Always => true,
            ColorMode::Never => false,
            ColorMode::Auto => !stdout_pipe && env::var_os("NO_COLOR").is_none(),
        };

        Self {
            verbose,
            yes,
            stdout_pipe,
            colorize,
            columns: env_num("COLUMNS").or(size.map(|s| s.0)).unwrap_or(80),
            lines: env_num("LINES").or(size.map(|s| s.1)).unwrap_or(24),
            stdin_tty: io::stdin().is_terminal(),
            stdin: io::stdin().lock(),
            interactive: io::stdin().is_terminal() && io::stdout().is_terminal(),
            theme: Theme { color: colorize },
            saved_pos: None,
            prog_name: prog_name.to_owned(),
        }
    }

    pub fn err(&self, msg: &str) {
        eprintln!("{}[error]: {msg}", self.prog_name);
    }

    /// Printed only in verbose mode.
    pub fn out(&self, s: &str) {
        if self.verbose {
            print!("{s}");
            let _ = io::stdout().flush();
        }
    }

    /// Printed regardless of verbosity.
    pub fn say(&self, s: &str) {
        print!("{s}");
        let _ = io::stdout().flush();
    }

    pub fn sayln(&self, s: &str) {
        println!("{s}");
    }

    fn status_text(&self, status: Status) -> String {
        let (text, color) = match status {
            Status::Done => ("  ok  ", 2),
            Status::Fail => (" fail ", 1),
            Status::Skip => (" skip ", 4),
        };

        if self.colorize { format!("\x1b[3{color}m{text}\x1b(B\x1b[m") } else { text.to_owned() }
    }

    fn plain_progress(&self) -> bool {
        self.stdout_pipe || self.columns < 41
    }

    /// Prints `[ ....  ] msg`; [`Ui::msg_end`] later overwrites the dots with the
    /// status. Without a terminal it prints `msg` and the status follows on the
    /// same line.
    pub fn msg_start(&mut self, msg: &str) {
        if !self.verbose {
            return;
        }

        let mut stdout = io::stdout();

        if self.plain_progress() {
            let _ = write!(stdout, "{msg}");
            let _ = stdout.flush();
            return;
        }

        let _ = write!(stdout, "[ ");
        let _ = stdout.flush();

        self.saved_pos = crossterm::cursor::position().ok();

        let _ = writeln!(stdout, " ....  ] {msg}");
        let _ = stdout.flush();
    }

    pub fn msg_end(&mut self, status: Status) {
        if !self.verbose {
            return;
        }

        let text = self.status_text(status);
        let mut stdout = io::stdout();

        if self.plain_progress() {
            let _ = writeln!(stdout, " [ {text} ]");
            let _ = stdout.flush();
            return;
        }

        match self.saved_pos.take() {
            Some((col, mut row)) => {
                // printing the message on the last line scrolled the screen up
                if row + 1 >= self.lines {
                    row = row.saturating_sub(1);
                }

                let _ = crossterm::execute!(stdout, crossterm::cursor::MoveTo(col, row));
                let _ = writeln!(stdout, "{text}");
            }

            None => {
                let _ = writeln!(stdout, "\x1b[1A\r[ {text}");
            }
        }

        let _ = stdout.flush();
    }

    /// `None` on end of input. A last line without a newline also counts as end
    /// of input, as with shell `read`.
    pub fn read_line(&mut self) -> Result<Option<String>> {
        let mut line = String::new();
        let n = self.stdin.read_line(&mut line).map_err(Error::Terminal)?;

        if n == 0 || !line.ends_with('\n') {
            return Ok(None);
        }

        line.pop();

        if line.ends_with('\r') {
            line.pop();
        }

        Ok(Some(line))
    }

    pub fn stdin_is_tty(&self) -> bool {
        self.stdin_tty
    }

    pub fn interactive(&self) -> bool {
        self.interactive
    }

    /// `--yes`: questions with a default answer are not asked.
    pub fn assume_yes(&self) -> bool {
        self.yes
    }

    /// Esc cancels the whole operation.
    pub fn ask<P: Prompt>(&self, prompt: P) -> Result<P::Output> {
        match tui::run(prompt, self.theme)? {
            Some(answer) => Ok(answer),
            None => Err(Error::Cancelled),
        }
    }

    /// `None` when the user skips the question with Esc.
    pub fn ask_optional<P: Prompt>(&self, prompt: P) -> Result<Option<P::Output>> {
        tui::run(prompt, self.theme)
    }

    /// The answer defaults to yes. When stdin is not a terminal the answer is
    /// read from it without printing the prompt, as omgf does.
    pub fn confirm(&mut self, prompt: &str) -> Result<bool> {
        if self.yes {
            return Ok(true);
        }

        if self.interactive {
            return self.ask(Confirm::new(question(prompt), true));
        }

        let mut prompt = prompt.to_owned();

        loop {
            let reply = if self.stdin_tty {
                self.ask_tty(&format!("{prompt} [YES/No] "))?
            } else {
                self.read_line()?
            };

            let Some(reply) = reply else { return Ok(false) };

            match reply.to_lowercase().as_str() {
                "" | "y" | "yes" => return Ok(true),
                "n" | "no" => return Ok(false),
                _ => prompt = "Type YES or No".to_owned(),
            }
        }
    }

    /// Unlike `confirm`, `--yes` does not answer this and an empty answer means
    /// no.
    pub fn confirm_strict(&mut self, prompt: &str) -> Result<bool> {
        if self.interactive {
            return self.ask(Confirm::new(question(prompt), false));
        }

        let mut prompt = prompt.to_owned();

        loop {
            let Some(reply) = self.ask_tty(&format!("{prompt} [yes/NO] "))? else {
                return Ok(false);
            };

            match reply.to_lowercase().as_str() {
                "y" | "yes" => return Ok(true),
                "" | "n" | "no" => return Ok(false),
                _ => prompt = "Type yes or NO".to_owned(),
            }
        }
    }

    /// Uses `/dev/tty` so the prompt is shown even when stdout is silenced.
    fn ask_tty(&mut self, prompt: &str) -> Result<Option<String>> {
        #[cfg(unix)]
        {
            use std::{fs::OpenOptions, io::BufReader};

            if let Ok(tty) = OpenOptions::new().read(true).write(true).open("/dev/tty") {
                let mut writer = tty.try_clone().map_err(Error::Terminal)?;
                write!(writer, "{prompt}").map_err(Error::Terminal)?;
                writer.flush().map_err(Error::Terminal)?;

                let mut line = String::new();
                let n = BufReader::new(tty).read_line(&mut line).map_err(Error::Terminal)?;

                if n == 0 || !line.ends_with('\n') {
                    return Ok(None);
                }

                line.pop();

                return Ok(Some(line));
            }
        }

        let mut stderr = io::stderr();
        write!(stderr, "{prompt}").map_err(Error::Terminal)?;
        stderr.flush().map_err(Error::Terminal)?;

        self.read_line()
    }
}
