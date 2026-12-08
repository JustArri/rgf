use crate::{
    changelog,
    error::{Error, Result},
    shell_config::{self, Value, Vars},
    url::Instance,
};
use serde::Deserialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub const CONFIG_FILE: &str = "config.toml";
pub const REPO_CONFIG_FILE: &str = ".rgf.toml";
pub const SCRIPT_DIR: &str = "version";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorMode {
    Always,
    Never,

    #[default]
    Auto,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Read omgf's configuration and give the same results as omgf (with its bugs
    /// fixed); only the user interface differs.
    pub compat: bool,

    /// Prefix of error messages (`<prog_name>[error]: ...`).
    pub prog_name: String,

    pub conform: bool,
    pub color: ColorMode,
    pub force: bool,
    pub init: bool,
    pub major: bool,
    pub dry_run: bool,
    pub request: bool,
    pub verbose: bool,
    pub what_now: bool,
    pub yes: bool,

    /// Print executed git commands to stderr.
    pub trace: bool,

    pub main_branch: Option<String>,
    pub dev_branch: Option<String>,
    pub release_branch: Option<String>,
    pub feature_prefix: Option<String>,
    pub hotfix_prefix: Option<String>,
    pub remote: Option<String>,
    pub upstream: Option<String>,
    pub changelog_file: Option<String>,
    pub version_file: Option<String>,
    pub no_prefix: bool,

    /// Name of a script in the config directories, or a path to one.
    pub version_script: Option<String>,

    pub args: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub opts: Options,
    pub main_branch: String,
    pub dev_branch: String,
    pub release_branch: String,
    pub feature_prefix: String,
    pub hotfix_prefix: String,
    pub origin: String,
    pub upstream: String,
    pub changelog_file: String,
    pub version_file: String,
    pub changelog_header: String,

    /// When set, the version is managed by this script instead of the version file.
    pub version_script: Option<PathBuf>,

    /// The version script is a path given by the repository's `.rgf.toml`, so it
    /// may come from someone else and has to be approved before it runs.
    pub version_script_from_repo: bool,

    /// Prefix of stable branch and tag names: `v` or empty.
    pub prefix: String,

    pub instances: Vec<Instance>,
}

/// Content of `config.toml`. Every key is optional; the user's file overrides
/// the system one key by key.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct ConfigFile {
    main: Option<String>,
    dev: Option<String>,
    release: Option<String>,
    feature_prefix: Option<String>,
    hotfix_prefix: Option<String>,
    remote: Option<String>,
    upstream: Option<String>,
    changelog: Option<String>,
    changelog_header: Option<String>,
    version_file: Option<String>,
    version_script: Option<String>,
    no_prefix: Option<bool>,
    instances: Option<Vec<InstanceEntry>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstanceEntry {
    /// Matched as a substring of the remote URL.
    url: String,

    provider: String,
}

impl ConfigFile {
    fn read(path: &Path) -> Result<Option<Self>> {
        if !path.is_file() {
            return Ok(None);
        }

        let content = fs::read_to_string(path).map_err(|e| Error::io(path, e))?;

        match toml::from_str(&content) {
            Ok(config) => Ok(Some(config)),
            Err(e) => Err(Error::Usage(format!("{}: {e}", path.display()))),
        }
    }

    fn merge(self, over: ConfigFile) -> ConfigFile {
        ConfigFile {
            main: over.main.or(self.main),
            dev: over.dev.or(self.dev),
            release: over.release.or(self.release),
            feature_prefix: over.feature_prefix.or(self.feature_prefix),
            hotfix_prefix: over.hotfix_prefix.or(self.hotfix_prefix),
            remote: over.remote.or(self.remote),
            upstream: over.upstream.or(self.upstream),
            changelog: over.changelog.or(self.changelog),
            changelog_header: over.changelog_header.or(self.changelog_header),
            version_file: over.version_file.or(self.version_file),
            version_script: over.version_script.or(self.version_script),
            no_prefix: over.no_prefix.or(self.no_prefix),
            instances: over.instances.or(self.instances),
        }
    }

    /// A script path in the repository's config is relative to the repository
    /// root, not to the directory rgf was started in.
    fn anchor_to(mut self, root: &Path) -> ConfigFile {
        if let Some(script) = &self.version_script
            && is_path(script)
            && Path::new(script).is_relative()
        {
            self.version_script = Some(root.join(script).to_string_lossy().into_owned());
        }

        self
    }
}

pub fn repo_root() -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .stderr(Stdio::null())
        .output()
        .ok()?;

    if !out.status.success() {
        return None;
    }

    let root = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_owned();

    if root.is_empty() {
        return None;
    }

    Some(PathBuf::from(root))
}

fn pick_dev(opts: &Options, config: &ConfigFile) -> String {
    match (&opts.dev_branch, &config.dev) {
        (Some(dev), _) | (None, Some(dev)) => dev.clone(),
        (None, None) => "dev".to_owned(),
    }
}

fn git_stdout(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).stderr(Stdio::null()).output().ok()?;

    if !out.status.success() {
        return None;
    }

    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `.rgf.toml` of a branch that does not have it yet (the main branch before
/// the next release, older feature branches): the one committed on dev, or else
/// the newest one committed on any local branch.
fn committed_repo_config(dev: &str) -> Option<String> {
    if let Some(content) = git_stdout(&["show", &format!("refs/heads/{dev}:{REPO_CONFIG_FILE}")]) {
        return Some(content);
    }

    let commit = git_stdout(&["log", "-1", "--branches", "--format=%H", "--", REPO_CONFIG_FILE])?;
    let commit = commit.trim();

    if commit.is_empty() {
        return None;
    }

    // a deleted file is not shown
    git_stdout(&["show", &format!("{commit}:{REPO_CONFIG_FILE}")])
}

/// Checks that `content` is a valid rgf config file.
pub fn check(content: &str) -> std::result::Result<(), String> {
    match toml::from_str::<ConfigFile>(content) {
        Ok(_) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// rgf config directories, user's first: `$RGF_USER_DIR` or
/// `$XDG_CONFIG_HOME/rgf` or `~/.config/rgf`, then `$RGF_SYSTEM_DIR` or
/// `/etc/rgf`. Each may contain `config.toml` and a `version/` script directory.
pub fn config_dirs() -> Vec<PathBuf> {
    let user = match env::var("RGF_USER_DIR") {
        Ok(dir) if !dir.is_empty() => PathBuf::from(dir),

        _ => match env::var("XDG_CONFIG_HOME") {
            Ok(xdg) if !xdg.is_empty() => PathBuf::from(xdg).join("rgf"),
            _ => PathBuf::from(env::var("HOME").unwrap_or_default()).join(".config/rgf"),
        },
    };

    let system = PathBuf::from(env_or("RGF_SYSTEM_DIR", "/etc/rgf"));

    vec![user, system]
}

/// Scripts in the `version/` directories by name, the user's first; a name in
/// both directories is the user's.
pub fn installed_scripts() -> Vec<(String, PathBuf)> {
    let mut scripts: Vec<(String, PathBuf)> = Vec::new();

    for dir in config_dirs() {
        let Ok(entries) = fs::read_dir(dir.join(SCRIPT_DIR)) else {
            continue;
        };

        // unreadable entries are skipped
        let mut found: Vec<(String, PathBuf)> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .filter_map(|path| Some((path.file_name()?.to_str()?.to_owned(), path.clone())))
            .filter(|(name, _)| !scripts.iter().any(|(known, _)| known == name))
            .collect();

        found.sort();
        scripts.extend(found);
    }

    scripts
}

pub fn is_path(script: &str) -> bool {
    script.contains('/') || script.contains(std::path::MAIN_SEPARATOR)
}

/// A name containing a path separator is a path (relative to the directory rgf
/// was started in), any other name is looked up in the `version/` directories.
fn resolve_script(name: &str) -> Result<PathBuf> {
    if is_path(name) {
        let path = PathBuf::from(name);

        if !path.is_file() {
            return Err(Error::Usage(format!("version script '{name}' not found")));
        }

        // rgf changes to the repository root later
        return match path.canonicalize() {
            Ok(absolute) => Ok(absolute),
            Err(e) => Err(Error::io(path, e)),
        };
    }

    let dirs: Vec<PathBuf> = config_dirs().into_iter().map(|d| d.join(SCRIPT_DIR)).collect();

    for dir in &dirs {
        let path = dir.join(name);

        if path.is_file() {
            return Ok(path);
        }
    }

    let searched: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();

    Err(Error::Usage(format!("version script '{name}' not found in {}", searched.join(", "))))
}

impl Settings {
    pub fn compat(&self) -> bool {
        self.opts.compat
    }

    /// Command-line options (and their `RGF_*` environment variables, read by the
    /// CLI parser) override config files, which override defaults. Outside compat
    /// mode the repository's `.rgf.toml` overrides the user's and system's files.
    pub fn resolve(opts: Options) -> Result<Self> {
        if opts.compat { Self::resolve_omgf(opts) } else { Self::resolve_rgf(opts, None) }
    }

    /// Like [`Settings::resolve`] with `content` in place of the repository's
    /// `.rgf.toml`, e.g. one not written yet.
    pub fn resolve_with_repo_config(opts: Options, content: &str) -> Result<Self> {
        Self::resolve_rgf(opts, Some(content))
    }

    fn resolve_rgf(opts: Options, repo_config: Option<&str>) -> Result<Self> {
        let mut config = ConfigFile::default();

        // system first, so the user's file overrides it
        for dir in config_dirs().iter().rev() {
            if let Some(file) = ConfigFile::read(&dir.join(CONFIG_FILE))? {
                config = config.merge(file);
            }
        }

        let mut repo_script_is_path = false;

        let repo_file = match (repo_config, repo_root()) {
            (Some(content), root) => {
                let root = root.unwrap_or_else(|| PathBuf::from("."));
                let file = toml::from_str(content).map_err(|e| Error::Usage(e.to_string()))?;

                Some((root, file))
            }

            (None, Some(root)) => match ConfigFile::read(&root.join(REPO_CONFIG_FILE))? {
                Some(file) => Some((root, file)),

                None => {
                    let dev = pick_dev(&opts, &config);

                    match committed_repo_config(&dev) {
                        Some(content) => {
                            let file = toml::from_str(&content).map_err(|e| {
                                Error::Usage(format!(
                                    "{REPO_CONFIG_FILE} committed in the repository: {e}"
                                ))
                            })?;

                            Some((root, file))
                        }

                        None => None,
                    }
                }
            },

            // outside a repository there is no repository config
            (None, None) => None,
        };

        if let Some((root, file)) = repo_file {
            if let Some(script) = &file.version_script {
                repo_script_is_path = is_path(script);
            }

            config = config.merge(file.anchor_to(&root));
        }

        let pick = |o: &Option<String>, c: &Option<String>, default: &str| {
            o.clone().or_else(|| c.clone()).unwrap_or_else(|| default.to_owned())
        };

        let origin = pick(&opts.remote, &config.remote, "origin");
        let no_prefix = opts.no_prefix || config.no_prefix.unwrap_or(false);

        let version_script = match opts.version_script.clone().or(config.version_script.clone()) {
            Some(name) => Some(resolve_script(&name)?),
            None => None,
        };

        let mut instances = Vec::new();

        for entry in config.instances.unwrap_or_default() {
            instances.push(Instance { uri: entry.url, provider: entry.provider });
        }

        let settings = Settings {
            main_branch: pick(&opts.main_branch, &config.main, "main"),
            dev_branch: pick(&opts.dev_branch, &config.dev, "dev"),
            release_branch: pick(&opts.release_branch, &config.release, "release"),
            feature_prefix: pick(&opts.feature_prefix, &config.feature_prefix, "feature"),
            hotfix_prefix: pick(&opts.hotfix_prefix, &config.hotfix_prefix, "hotfix"),
            upstream: pick(&opts.upstream, &config.upstream, &origin),
            origin,
            changelog_file: pick(&opts.changelog_file, &config.changelog, "CHANGELOG.md"),
            version_file: pick(&opts.version_file, &config.version_file, "VERSION"),
            changelog_header: pick(&None, &config.changelog_header, changelog::DEFAULT_HEADER),
            version_script,
            version_script_from_repo: opts.version_script.is_none() && repo_script_is_path,
            prefix: version_prefix(no_prefix),
            instances,
            opts,
        };

        settings.validate()?;

        Ok(settings)
    }

    /// `OMGF_*` environment variables and the omgf config files
    /// (`$GLOBAL_CONFIG_FILE` or `/etc/omgf`, `$USER_CONFIG_FILE` or
    /// `~/.config/omgf`), as the original script reads them. Command-line options
    /// still take precedence.
    fn resolve_omgf(opts: Options) -> Result<Self> {
        let origin = env_or("OMGF_ORIGIN", "origin");
        let mut vars = Vars::new();

        for (k, v) in [
            ("OMGF_CHANGELOG", env_or("OMGF_CHANGELOG", "CHANGELOG.md")),
            ("OMGF_VERSION", env_or("OMGF_VERSION", "VERSION")),
            ("OMGF_DEV", env_or("OMGF_DEV", "dev")),
            ("OMGF_UPSTREAM", env_or("OMGF_UPSTREAM", &origin)),
            ("OMGF_ORIGIN", origin.clone()),
            ("OMGF_CHANGELOG_HEADER", env_or("OMGF_CHANGELOG_HEADER", changelog::DEFAULT_HEADER)),
        ] {
            vars.insert(k.to_owned(), Value::Scalar(v));
        }

        // the script computes the prefix before it reads config files
        let no_prefix = opts.no_prefix || !env::var("OMGF_NOPREFIX").unwrap_or_default().is_empty();

        let home = env::var("HOME").unwrap_or_default();

        let files = shell_config::read_files(&[
            env_or("GLOBAL_CONFIG_FILE", "/etc/omgf"),
            env_or("USER_CONFIG_FILE", &format!("{home}/.config/omgf")),
        ])?;

        let upstream_explicit = env::var("OMGF_UPSTREAM").is_ok_and(|v| !v.is_empty())
            || files.contains_key("OMGF_UPSTREAM");

        vars.extend(files);

        let get = |k: &str| shell_config::scalar(&vars, k).unwrap_or_default();
        let pick = |o: &Option<String>, k: &str| o.clone().unwrap_or_else(|| get(k));

        // upstream follows --remote unless it is configured separately
        let upstream = match (&opts.upstream, &opts.remote) {
            (Some(u), _) => u.clone(),
            (None, Some(r)) if !upstream_explicit => r.clone(),
            _ => get("OMGF_UPSTREAM"),
        };

        // only an explicit option enables a script, omgf itself has none
        let version_script = match &opts.version_script {
            Some(name) => Some(resolve_script(name)?),
            None => None,
        };

        let settings = Settings {
            main_branch: opts.main_branch.clone().unwrap_or_else(|| "master".into()),
            dev_branch: pick(&opts.dev_branch, "OMGF_DEV"),
            release_branch: opts.release_branch.clone().unwrap_or_else(|| "release".into()),
            feature_prefix: opts.feature_prefix.clone().unwrap_or_else(|| "feature".into()),
            hotfix_prefix: opts.hotfix_prefix.clone().unwrap_or_else(|| "hotfix".into()),
            origin: pick(&opts.remote, "OMGF_ORIGIN"),
            upstream,
            changelog_file: pick(&opts.changelog_file, "OMGF_CHANGELOG"),
            version_file: pick(&opts.version_file, "OMGF_VERSION"),
            changelog_header: get("OMGF_CHANGELOG_HEADER"),
            version_script,
            version_script_from_repo: false,
            prefix: version_prefix(no_prefix),
            instances: omgf_instances(&vars),
            opts,
        };

        settings.validate()?;

        Ok(settings)
    }

    fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("main branch", &self.main_branch),
            ("dev branch", &self.dev_branch),
            ("release branch", &self.release_branch),
            ("feature prefix", &self.feature_prefix),
            ("hotfix prefix", &self.hotfix_prefix),
            ("remote", &self.origin),
            ("version file", &self.version_file),
        ] {
            if value.is_empty() {
                return Err(Error::Usage(format!("{name} must not be empty")));
            }
        }

        // branches are classified by the part of their name before the first '-'
        for (name, value) in
            [("feature prefix", &self.feature_prefix), ("hotfix prefix", &self.hotfix_prefix)]
        {
            if value.contains('-') {
                return Err(Error::Usage(format!("{name} '{value}' must not contain '-'")));
            }
        }

        Ok(())
    }
}

fn version_prefix(no_prefix: bool) -> String {
    if no_prefix { String::new() } else { "v".to_owned() }
}

/// Shell `${VAR:=default}`: an empty variable gets the default too.
fn env_or(k: &str, d: &str) -> String {
    match env::var(k) {
        Ok(v) if !v.is_empty() => v,
        _ => d.to_owned(),
    }
}

/// `SELF_RUNNED_INSTANCES` items are `"<url part> <provider>"`.
fn omgf_instances(vars: &Vars) -> Vec<Instance> {
    let items = match vars.get("SELF_RUNNED_INSTANCES") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Scalar(s)) => vec![s.clone()],
        None => Vec::new(),
    };

    let mut instances = Vec::new();

    for item in items {
        let mut words = item.split_whitespace();

        let Some(uri) = words.next() else {
            continue;
        };

        let provider = words.next().unwrap_or("");

        instances.push(Instance { uri: uri.to_owned(), provider: provider.to_owned() });
    }

    instances
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_file() {
        let src = r#"
            main = "master"
            version-script = "cargo"
            no-prefix = true

            [[instances]]
            url = "git.example.local"
            provider = "gitlab"
        "#;

        let config: ConfigFile = toml::from_str(src).unwrap();

        assert_eq!(config.main.as_deref(), Some("master"));
        assert_eq!(config.version_script.as_deref(), Some("cargo"));
        assert_eq!(config.no_prefix, Some(true));
        assert_eq!(config.instances.unwrap()[0].provider, "gitlab");
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(toml::from_str::<ConfigFile>("mian = \"x\"").is_err());
    }

    #[test]
    fn user_config_overrides_system() {
        let system: ConfigFile = toml::from_str("main = \"a\"\ndev = \"d\"").unwrap();
        let user: ConfigFile = toml::from_str("main = \"b\"").unwrap();

        let merged = system.merge(user);

        assert_eq!(merged.main.as_deref(), Some("b"));
        assert_eq!(merged.dev.as_deref(), Some("d"));
    }

    #[test]
    fn repo_script_path_is_relative_to_root() {
        let root = Path::new("/repo");

        let path: ConfigFile = toml::from_str("version-script = \"scripts/v\"").unwrap();
        let name: ConfigFile = toml::from_str("version-script = \"cargo\"").unwrap();
        let absolute: ConfigFile = toml::from_str("version-script = \"/opt/v\"").unwrap();

        assert_eq!(path.anchor_to(root).version_script.as_deref(), Some("/repo/scripts/v"));
        assert_eq!(name.anchor_to(root).version_script.as_deref(), Some("cargo"));
        assert_eq!(absolute.anchor_to(root).version_script.as_deref(), Some("/opt/v"));
    }
}
