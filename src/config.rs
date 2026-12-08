use crate::{
    changelog,
    error::{Error, Result},
    url::Instance,
};
use std::{collections::HashMap, env, fs, path::PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorMode {
    Always,
    Never,

    #[default]
    Auto,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Behave like the original omgf script, including its quirks.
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

    /// Print executed git commands to stderr; always on in compat mode.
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

    /// Run whenever the version file is written, see `App::write_version`.
    pub version_file_gen_cmd: Option<String>,

    pub version_file_gen_args: Vec<String>,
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

    /// Prefix of stable branch and tag names: `v` or empty.
    pub prefix: String,

    pub instances: Vec<Instance>,
}

impl Settings {
    pub fn compat(&self) -> bool {
        self.opts.compat
    }

    /// Priority from lowest: defaults, config files, `RGF_*` environment
    /// variables, command-line options. Environment variables of the options are
    /// read by the CLI parser.
    pub fn resolve(opts: Options) -> Result<Self> {
        if opts.compat { Self::resolve_omgf(opts) } else { Self::resolve_rgf(opts) }
    }

    /// Config files `/etc/rgf` and `~/.config/rgf` with `RGF_*` keys; their paths
    /// can be changed by `$RGF_GLOBAL_CONFIG` and `$RGF_USER_CONFIG`.
    fn resolve_rgf(opts: Options) -> Result<Self> {
        let user_default = match env::var("XDG_CONFIG_HOME") {
            Ok(x) if !x.is_empty() => format!("{x}/rgf"),
            _ => format!("{}/.config/rgf", env::var("HOME").unwrap_or_default()),
        };

        let vars = read_configs(&[
            env_or("RGF_GLOBAL_CONFIG", "/etc/rgf"),
            env_or("RGF_USER_CONFIG", &user_default),
        ])?;

        let cfg = |k: &str| scalar(&vars, k).filter(|v| !v.is_empty());

        let pick = |o: &Option<String>, k: &str, d: &str| {
            o.clone().or_else(|| cfg(k)).unwrap_or_else(|| d.to_owned())
        };

        let origin = pick(&opts.remote, "RGF_REMOTE", "origin");
        let no_prefix = opts.no_prefix || cfg("RGF_NO_PREFIX").is_some_and(|v| is_true(&v));

        let header = env::var("RGF_CHANGELOG_HEADER")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| cfg("RGF_CHANGELOG_HEADER"))
            .unwrap_or_else(|| changelog::DEFAULT_HEADER.to_owned());

        let gen_cmd = opts.version_file_gen_cmd.clone().or_else(|| cfg("RGF_VERSION_FILE_GEN_CMD"));

        let gen_args = if opts.version_file_gen_args.is_empty() {
            match vars.get("RGF_VERSION_FILE_GEN_ARGS") {
                Some(Value::Array(a)) => a.clone(),
                Some(Value::Scalar(s)) => vec![s.clone()],
                None => Vec::new(),
            }
        } else {
            opts.version_file_gen_args.clone()
        };

        let settings = Settings {
            main_branch: pick(&opts.main_branch, "RGF_MAIN", "main"),
            dev_branch: pick(&opts.dev_branch, "RGF_DEV", "dev"),
            release_branch: pick(&opts.release_branch, "RGF_RELEASE", "release"),
            feature_prefix: pick(&opts.feature_prefix, "RGF_FEATURE_PREFIX", "feature"),
            hotfix_prefix: pick(&opts.hotfix_prefix, "RGF_HOTFIX_PREFIX", "hotfix"),
            upstream: pick(&opts.upstream, "RGF_UPSTREAM", &origin),
            origin,
            changelog_file: pick(&opts.changelog_file, "RGF_CHANGELOG", "CHANGELOG.md"),
            version_file: pick(&opts.version_file, "RGF_VERSION_FILE", "VERSION"),
            changelog_header: header,
            prefix: version_prefix(no_prefix),
            instances: instances(&vars, "RGF_INSTANCES"),
            opts: Options {
                version_file_gen_cmd: gen_cmd,
                version_file_gen_args: gen_args,
                ..opts
            },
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
        let mut vars: HashMap<String, Value> = HashMap::new();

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

        let files = read_configs(&[
            env_or("GLOBAL_CONFIG_FILE", "/etc/omgf"),
            env_or("USER_CONFIG_FILE", &format!("{home}/.config/omgf")),
        ])?;

        let upstream_explicit = env::var("OMGF_UPSTREAM").is_ok_and(|v| !v.is_empty())
            || files.contains_key("OMGF_UPSTREAM");

        vars.extend(files);

        let get = |k: &str| scalar(&vars, k).unwrap_or_default();
        let pick = |o: &Option<String>, k: &str| o.clone().unwrap_or_else(|| get(k));

        // upstream follows --remote unless it is configured separately
        let upstream = match (&opts.upstream, &opts.remote) {
            (Some(u), _) => u.clone(),
            (None, Some(r)) if !upstream_explicit => r.clone(),
            _ => get("OMGF_UPSTREAM"),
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
            prefix: version_prefix(no_prefix),
            instances: instances(&vars, "SELF_RUNNED_INSTANCES"),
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
    env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| d.to_owned())
}

fn is_true(v: &str) -> bool {
    !matches!(v.to_lowercase().as_str(), "" | "0" | "false" | "no" | "off")
}

/// Missing files are skipped, later files override earlier ones.
fn read_configs(paths: &[String]) -> Result<HashMap<String, Value>> {
    let mut vars = HashMap::new();

    for path in paths {
        let path = PathBuf::from(path);

        if !path.is_file() {
            continue;
        }

        let content = fs::read_to_string(&path).map_err(|e| Error::io(&path, e))?;
        vars.extend(parse_shell_config(&content));
    }

    Ok(vars)
}

/// An array used as a scalar gives its first item, as in bash.
fn scalar(vars: &HashMap<String, Value>, k: &str) -> Option<String> {
    match vars.get(k)? {
        Value::Scalar(s) => Some(s.clone()),
        Value::Array(a) => a.first().cloned(),
    }
}

/// Items are `"<url part> <provider>"`.
fn instances(vars: &HashMap<String, Value>, k: &str) -> Vec<Instance> {
    match vars.get(k) {
        Some(Value::Array(items)) => items.iter().filter_map(|i| parse_instance(i)).collect(),
        Some(Value::Scalar(s)) => parse_instance(s).into_iter().collect(),
        None => Vec::new(),
    }
}

fn parse_instance(s: &str) -> Option<Instance> {
    let mut words = s.split_whitespace();

    Some(Instance {
        uri: words.next()?.to_owned(),
        provider: words.next().unwrap_or("").to_owned(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Scalar(String),
    Array(Vec<String>),
}

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),

    /// `(` right after `NAME=`, starting an array.
    Open,

    Close,
    End,
}

fn tokenize(src: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = src.chars().peekable();
    let mut word = String::new();
    let mut in_word = false;

    let flush = |word: &mut String, in_word: &mut bool, tokens: &mut Vec<Token>| {
        if *in_word {
            tokens.push(Token::Word(std::mem::take(word)));
            *in_word = false;
        }
    };

    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;

                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }

                    word.push(c);
                }
            }

            '"' => {
                in_word = true;

                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,

                        '\\' => match chars.peek() {
                            Some(&n @ ('"' | '\\' | '$' | '`')) => {
                                word.push(n);
                                chars.next();
                            }

                            Some('\n') => {
                                chars.next();
                            }

                            _ => word.push('\\'),
                        },

                        c => word.push(c),
                    }
                }
            }

            '\\' => {
                in_word = true;

                match chars.next() {
                    Some('\n') | None => {}
                    Some(n) => word.push(n),
                }
            }

            '#' if !in_word => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }

                tokens.push(Token::End);
            }

            '\n' | ';' => {
                flush(&mut word, &mut in_word, &mut tokens);
                tokens.push(Token::End);
            }

            '(' if in_word && word.ends_with('=') => {
                flush(&mut word, &mut in_word, &mut tokens);
                tokens.push(Token::Open);
            }

            ')' => {
                flush(&mut word, &mut in_word, &mut tokens);
                tokens.push(Token::Close);
            }

            c if c.is_whitespace() => flush(&mut word, &mut in_word, &mut tokens),

            c => {
                in_word = true;
                word.push(c);
            }
        }
    }

    flush(&mut word, &mut in_word, &mut tokens);

    tokens
}

fn is_name(s: &str) -> bool {
    let mut it = s.chars();

    matches!(it.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && it.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Reads variable assignments of a bash config file without running it:
/// `NAME=value`, `export`/`declare`/`readonly` prefixes and arrays
/// `NAME=("a b" c)`. Commands are skipped and no expansions are performed.
pub fn parse_shell_config(src: &str) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    let mut tokens = tokenize(src).into_iter().peekable();

    while let Some(tok) = tokens.next() {
        let Token::Word(w) = tok else { continue };

        if matches!(w.as_str(), "export" | "declare" | "typeset" | "readonly" | "local")
            || w.starts_with('-')
        {
            continue;
        }

        let Some((name, value)) = w.split_once('=') else {
            while let Some(t) = tokens.peek() {
                if *t == Token::End {
                    break;
                }

                tokens.next();
            }

            continue;
        };

        if !is_name(name) {
            continue;
        }

        if value.is_empty() && tokens.peek() == Some(&Token::Open) {
            tokens.next();

            let mut items = Vec::new();

            for t in tokens.by_ref() {
                match t {
                    Token::Word(i) => items.push(i),
                    Token::Close => break,
                    _ => {}
                }
            }

            out.push((name.to_owned(), Value::Array(items)));
        } else {
            out.push((name.to_owned(), Value::Scalar(value.to_owned())));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_user_config() {
        let src = "# Configuration file for OMGF\n\ndeclare -a SELF_RUNNED_INSTANCES=(\"git.example.local gitlab\")\n";

        assert_eq!(
            parse_shell_config(src),
            vec![(
                "SELF_RUNNED_INSTANCES".to_owned(),
                Value::Array(vec!["git.example.local gitlab".to_owned()])
            )]
        );
    }

    #[test]
    fn parses_scalars_and_multiline() {
        let src = "OMGF_DEV=develop; export OMGF_ORIGIN='up stream'\nOMGF_CHANGELOG_HEADER=\"# A\nB \\\"q\\\"\" # c\necho hi there\nX=(a 'b c'\n d)\n";

        assert_eq!(
            parse_shell_config(src),
            vec![
                ("OMGF_DEV".to_owned(), Value::Scalar("develop".into())),
                ("OMGF_ORIGIN".to_owned(), Value::Scalar("up stream".into())),
                ("OMGF_CHANGELOG_HEADER".to_owned(), Value::Scalar("# A\nB \"q\"".into())),
                ("X".to_owned(), Value::Array(vec!["a".into(), "b c".into(), "d".into()])),
            ]
        );
    }
}
