use crate::{
    error::{Error, Result},
    git::Git,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// Where the project version is kept.
///
/// A version script is called from the repository root as:
/// - `SCRIPT get` prints the version (`X.Y.Z`) of the working tree,
/// - `SCRIPT get REF` prints the version at a git revision,
/// - `SCRIPT set X.Y.Z` writes the version.
///
/// Files the script changes are committed together with the version bump.
#[derive(Debug, Clone)]
pub enum VersionSource {
    File(String),
    Script(PathBuf),
}

impl VersionSource {
    /// Content describing the version, not yet validated. A missing version file
    /// gives `None`.
    pub fn read(&self) -> Result<Option<String>> {
        match self {
            VersionSource::File(path) => {
                if !Path::new(path).is_file() {
                    return Ok(None);
                }

                match fs::read_to_string(path) {
                    Ok(content) => Ok(Some(content)),
                    Err(e) => Err(Error::io(path, e)),
                }
            }

            VersionSource::Script(script) => run_script(script, &["get"]).map(Some),
        }
    }

    /// Version at a git revision, with trailing newlines removed.
    pub fn read_at(&self, git: &Git, rev: &str) -> Result<String> {
        match self {
            VersionSource::File(path) => {
                let spec = format!("{rev}:{path}");
                let out = git.output(&["show", &spec])?;

                Ok(out.trimmed().to_owned())
            }

            VersionSource::Script(script) => {
                let out = run_script(script, &["get", rev])?;

                Ok(out.trim_end_matches('\n').to_owned())
            }
        }
    }

    pub fn write(&self, version: &str) -> Result<()> {
        match self {
            VersionSource::File(path) => match fs::write(path, format!("{version}\n")) {
                Ok(()) => Ok(()),
                Err(e) => Err(Error::io(path, e)),
            },

            VersionSource::Script(script) => {
                run_script(script, &["set", version])?;

                Ok(())
            }
        }
    }

    /// Only a version file needs to exist (and be created by `--init`); a script
    /// reads the project's own files.
    pub fn file(&self) -> Option<&str> {
        match self {
            VersionSource::File(path) => Some(path),
            VersionSource::Script(_) => None,
        }
    }
}

/// Stdout is returned, stderr goes to the terminal.
fn run_script(script: &Path, args: &[&str]) -> Result<String> {
    let command = format!("{} {}", script.display(), args.join(" "));

    let result = Command::new(script).args(args).stderr(Stdio::inherit()).output();

    let out = match result {
        Ok(out) => out,
        Err(e) => return Err(Error::CommandSpawn { cmd: command, source: e }),
    };

    if !out.status.success() {
        return Err(Error::CommandFailed(command));
    }

    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
