use crate::error::{Error, Result};
use std::{
    ffi::OsStr,
    fmt,
    io::Read,
    process::{Command, Stdio},
};

pub const MIN_VERSION: Version = Version(1, 8, 0);

#[derive(Debug, Clone)]
pub struct Output {
    pub success: bool,

    /// Stdout, or stdout and stderr combined for [`Git::combined`].
    pub text: String,
}

impl Output {
    /// Trailing newlines removed, as shell `$(...)` does.
    pub fn trimmed(&self) -> &str {
        self.text.trim_end_matches('\n')
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Takes the first word containing a digit; missing minor and patch default to zero.
pub fn parse_version(s: &str) -> Option<Version> {
    let part = s
        .split_whitespace()
        .flat_map(|w| w.split(|c: char| !c.is_ascii_digit() && c != '.'))
        .find(|p| p.chars().any(|c| c.is_ascii_digit()))?;

    let mut it = part.split('.').filter(|p| !p.is_empty());
    let major = it.next()?.parse().ok()?;
    let minor = it.next().map_or(Some(0), |p| p.parse().ok())?;
    let patch = it.next().map_or(Some(0), |p| p.parse().ok())?;

    Some(Version(major, minor, patch))
}

fn join_args<S: AsRef<OsStr>>(args: &[S]) -> String {
    args.iter().map(|a| a.as_ref().to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ")
}

/// Runs the git CLI. A library (git2, gix) is not used on purpose: the tool must
/// behave like the original script, including git's error output, credential
/// prompts and hooks.
#[derive(Debug, Clone)]
pub struct Git {
    /// Print `+ git <args>` to stderr before traced commands, as omgf does.
    trace: bool,
}

impl Git {
    pub fn new(trace: bool) -> Self {
        Self { trace }
    }

    fn command<S: AsRef<OsStr>>(args: &[S]) -> Command {
        let mut cmd = Command::new("git");
        cmd.args(args).stdin(Stdio::inherit());
        cmd
    }

    /// Stdout captured, stderr passed through, traced.
    pub fn output<S: AsRef<OsStr>>(&self, args: &[S]) -> Result<Output> {
        if self.trace {
            eprintln!("+ git {}", join_args(args));
        }

        let out = Self::command(args).stderr(Stdio::inherit()).output().map_err(Error::GitSpawn)?;

        Ok(Output {
            success: out.status.success(),
            text: String::from_utf8_lossy(&out.stdout).into_owned(),
        })
    }

    /// Like [`Git::output`], failure becomes [`Error::GitFailed`].
    pub fn run<S: AsRef<OsStr>>(&self, args: &[S]) -> Result<Output> {
        let out = self.output(args)?;

        if out.success { Ok(out) } else { Err(Error::GitFailed { args: join_args(args) }) }
    }

    /// Stdout captured, stderr discarded, not traced (shell `2>/dev/null`).
    pub fn quiet<S: AsRef<OsStr>>(&self, args: &[S]) -> Result<Output> {
        let out = Self::command(args).stderr(Stdio::null()).output().map_err(Error::GitSpawn)?;

        Ok(Output {
            success: out.status.success(),
            text: String::from_utf8_lossy(&out.stdout).into_owned(),
        })
    }

    /// Stdout and stderr captured together (shell `$(git ... 2>&1)`). As in the
    /// shell, the trace line becomes part of the captured text.
    pub fn combined<S: AsRef<OsStr>>(&self, args: &[S]) -> Result<Output> {
        let (mut reader, writer) = std::io::pipe().map_err(Error::GitSpawn)?;
        let writer2 = writer.try_clone().map_err(Error::GitSpawn)?;

        let mut child =
            Self::command(args).stdout(writer).stderr(writer2).spawn().map_err(Error::GitSpawn)?;

        let mut buf = Vec::new();
        reader.read_to_end(&mut buf).map_err(Error::GitSpawn)?;
        let status = child.wait().map_err(Error::GitSpawn)?;

        let mut text = String::new();

        if self.trace {
            text.push_str(&format!("+ git {}\n", join_args(args)));
        }

        text.push_str(&String::from_utf8_lossy(&buf));

        Ok(Output { success: status.success(), text })
    }

    pub fn version(&self) -> Option<Version> {
        let out = self.quiet(&["--version"]).ok()?;
        parse_version(&out.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_git_version() {
        assert_eq!(parse_version("git version 2.43.0"), Some(Version(2, 43, 0)));
    }

    #[test]
    fn parses_windows_git_version() {
        assert_eq!(parse_version("git version 2.34.1.windows.1"), Some(Version(2, 34, 1)));
    }

    #[test]
    fn parses_short_version() {
        assert_eq!(parse_version("git version 1.8"), Some(Version(1, 8, 0)));
    }

    #[test]
    fn parses_version_with_extra_text() {
        assert_eq!(parse_version("git version foo 3.1.4 bar"), Some(Version(3, 1, 4)));
    }

    #[test]
    fn no_version() {
        assert_eq!(parse_version("git version foo"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn ignores_leading_non_digits() {
        assert_eq!(parse_version("version v2.10.7"), Some(Version(2, 10, 7)));
    }

    #[test]
    fn min_version_ordering() {
        assert!(Version(1, 7, 9) < MIN_VERSION);
        assert!(Version(2, 0, 0) > MIN_VERSION);
    }
}
