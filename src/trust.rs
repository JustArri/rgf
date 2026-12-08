use crate::{
    config,
    error::{Error, Result},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub const TRUST_FILE: &str = "trusted-scripts";

/// Approved scripts are remembered by path and content, so a script that changes
/// (for example after a pull) has to be approved again.
fn store() -> PathBuf {
    config::config_dirs()[0].join(TRUST_FILE)
}

fn entry(script: &Path) -> Result<String> {
    let content = fs::read(script).map_err(|e| Error::io(script, e))?;
    let digest = Sha256::digest(&content);

    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();

    Ok(format!("{hex} {}", script.display()))
}

fn contains(store: &str, entry: &str) -> bool {
    store.lines().any(|line| line == entry)
}

pub fn is_trusted(script: &Path) -> Result<bool> {
    let path = store();

    let content = match fs::read_to_string(&path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(Error::io(path, e)),
    };

    Ok(contains(&content, &entry(script)?))
}

pub fn trust(script: &Path) -> Result<()> {
    let path = store();
    let line = entry(script)?;

    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    }

    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| Error::io(&path, e))?;

    writeln!(file, "{line}").map_err(|e| Error::io(&path, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_whole_lines_only() {
        let store = "abc /repo/script\ndef /other\n";

        assert!(contains(store, "abc /repo/script"));
        assert!(!contains(store, "abc /repo"));
        assert!(!contains(store, "def /repo/script"));
    }
}
