use crate::{
    changelog::{self, Entry},
    config::{self, REPO_CONFIG_FILE, Settings},
    config_editor, config_file,
    error::{Error, Result},
    git::{self, Git},
    trust,
    tui::{ChangelogForm, Choice, Input, Select},
    ui::{Status, Ui},
    url::{self, Instance},
    version::{self, RepoVersion},
    version_source::VersionSource,
};
use regex::Regex;
use std::{env, fs, path::Path};
use toml_edit::DocumentMut;

const REFSHEADS: &str = "refs/heads";
const PR_SUFFIX: &str = " (push and get pull request URL)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyword {
    Hotfix,
    Release,
    Feature,
    Pull,
    Push,
}

impl Keyword {
    pub fn parse(s: &str) -> Option<Self> {
        let keywords = [
            ("hotfix", Keyword::Hotfix),
            ("release", Keyword::Release),
            ("feature", Keyword::Feature),
            ("pull", Keyword::Pull),
            ("push", Keyword::Push),
        ];

        for (name, keyword) in keywords {
            if name.eq_ignore_ascii_case(s) {
                return Some(keyword);
            }
        }

        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    StartFeature,
    StartHotfix,
    FinishFeature,
    CreateRelease,
    MergeRelease,
    FinishRelease,
    FinishHotfix,
    Pull,
    Push,
    SwitchTo(String),
}

enum BranchChoice {
    New(String),
    Existing(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BranchKind {
    /// Detached HEAD, the main branch or a stable branch (`vX.Y`).
    Stable,

    Dev,
    Feature,
    Release,
    Hotfix,
    Unknown,
}

/// omgf runs with `nocasematch`, so its branch name comparisons ignore case.
fn eq_nc(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// For the branch name input; `name` includes the prefix.
fn validate_new_branch(name: &str, prefix: &str) -> std::result::Result<(), String> {
    if name.len() <= prefix.len() {
        return Err("Type a name".to_owned());
    }

    let git = Git::new(false);

    let valid = match git.quiet(&["check-ref-format", "--branch", name]) {
        Ok(out) => out.success,
        Err(_) => false,
    };

    if !valid {
        return Err(format!("'{name}' is not a valid branch name"));
    }

    let refname = format!("{REFSHEADS}/{name}");

    let exists = match git.quiet(&["rev-parse", "--verify", "--quiet", &refname]) {
        Ok(out) => out.success,
        Err(_) => false,
    };

    if exists {
        return Err(format!("Branch '{name}' already exists"));
    }

    Ok(())
}

fn user_name() -> Result<String> {
    match whoami::username() {
        Ok(name) => Ok(name.to_lowercase()),
        Err(e) => Err(Error::failed(format!("Unable to get user name: {e}"))),
    }
}

/// Compat mode changes only where settings come from; omgf's quirks are fixed in
/// both modes.
pub struct App {
    s: Settings,
    git: Git,
    ui: Ui,
    source: VersionSource,
    ver: RepoVersion,

    /// Stable branch of the current version (`vX.Y`), `$master` in omgf.
    stable: String,

    /// Current branch at the time the version was loaded, `$gf_branch` in omgf.
    branch: String,

    stashed: bool,

    /// Command-line keyword and its spelling as typed.
    par_kw: Option<(Keyword, String)>,

    par_name: Option<String>,

    /// The user already chose the action in the menu, so its confirmation is
    /// not asked again.
    preconfirmed: bool,

    provider_asked: bool,
}

impl App {
    pub fn new(settings: Settings) -> Self {
        let opts = &settings.opts;

        let ui = Ui::new(opts.verbose, opts.yes, opts.color, &opts.prog_name);
        let git = Git::new(opts.trace);

        let stable = format!("{}0.0", settings.prefix);

        let source = match &settings.version_script {
            Some(script) => VersionSource::Script(script.clone()),
            None => VersionSource::File(settings.version_file.clone()),
        };

        Self {
            s: settings,
            git,
            ui,
            source,
            ver: RepoVersion::default(),
            stable,
            branch: String::new(),
            stashed: false,
            par_kw: None,
            par_name: None,
            preconfirmed: false,
            provider_asked: false,
        }
    }

    fn compat(&self) -> bool {
        self.s.compat()
    }

    pub fn print_error(&self, err: &Error) {
        self.ui.err(&err.to_string());

        // the user stopped rgf, nothing went wrong
        if matches!(err, Error::Cancelled | Error::Interrupted) {
            return;
        }

        if let Some(summary) = err.kind().summary() {
            self.ui.err(summary);
        }
    }

    pub fn run(&mut self) -> Result<()> {
        // `rgf feature config` still starts a feature named 'config'
        if !self.compat() && self.s.opts.args == ["config"] {
            if !self.ui.interactive() {
                return Err(Error::Usage("'config' needs a terminal".to_owned()));
            }

            return config_editor::edit(&mut self.ui);
        }

        let repo_config = self.ask_init()?;

        self.approve_version_script()?;

        if self.s.opts.dry_run {
            return self.what_now();
        }

        self.validate()?;

        // cancelling leaves the repository as it was, local changes included
        if let Err(e) = self.process() {
            if matches!(e, Error::Cancelled | Error::Interrupted) {
                self.stash_pop()?;
            }

            return Err(e);
        }

        if let Some(doc) = repo_config {
            self.save_repo_config(&doc)?;
        }

        self.stash_pop()?;
        self.what_now()
    }

    /// `--init` in a terminal asks for the repository's settings. They are used
    /// right away; `.rgf.toml` is written once the repository is set up, so the
    /// working tree is clean while rgf checks it.
    fn ask_init(&mut self) -> Result<Option<DocumentMut>> {
        let opts = &self.s.opts;

        if !opts.init || opts.compat || !self.ui.interactive() || self.ui.assume_yes() {
            return Ok(None);
        }

        let root = match config::repo_root() {
            Some(root) => root,
            None => env::current_dir().map_err(|e| Error::io(".", e))?,
        };

        let existing = config_file::read(&root.join(REPO_CONFIG_FILE))?;
        let doc = config_editor::ask_init(&self.ui, &self.s, &root, existing)?;

        self.s = Settings::resolve_with_repo_config(self.s.opts.clone(), &doc.to_string())?;
        self.stable = format!("{}0.0", self.s.prefix);

        self.source = match &self.s.version_script {
            Some(script) => VersionSource::Script(script.clone()),
            None => VersionSource::File(self.s.version_file.clone()),
        };

        // the user has just chosen the script
        if let Some(script) = &self.s.version_script
            && self.s.version_script_from_repo
            && !trust::is_trusted(script)?
        {
            trust::trust(script)?;
        }

        Ok(Some(doc))
    }

    /// Runs in the repository root, after `--init` set the repository up. The
    /// settings are committed to dev: a commit on the main branch would move
    /// it past its release tag. Branches without the file read dev's copy.
    fn save_repo_config(&mut self, doc: &DocumentMut) -> Result<()> {
        let path = Path::new(REPO_CONFIG_FILE);
        let content = doc.to_string();

        let prev = self.current_branch()?;
        let dev = self.s.dev_branch.clone();

        self.checkout(&[&dev])?;

        let existed = path.is_file();

        let old = fs::read_to_string(path).unwrap_or_default();

        if content == old {
            return self.checkout(&[&prev]);
        }

        let msg = if existed {
            format!("Update {REPO_CONFIG_FILE}")
        } else {
            format!("Add {REPO_CONFIG_FILE}")
        };

        self.ui.msg_start(&msg);

        config_file::write(path, doc)?;

        self.git.run(&["add", REPO_CONFIG_FILE])?;
        self.git.run(&["commit", "-m", &msg])?;

        self.ui.msg_end(Status::Done);

        self.checkout(&[&prev])
    }

    fn approve_version_script(&mut self) -> Result<()> {
        let Some(script) = self.s.version_script.clone() else { return Ok(()) };

        if !self.s.version_script_from_repo || trust::is_trusted(&script)? {
            return Ok(());
        }

        let msg = format!("* Allow version script '{}' from .rgf.toml?", script.display());

        if !self.ui.confirm_strict(&msg)? {
            return Err(Error::UntrustedScript(script));
        }

        trust::trust(&script)
    }

    fn current_branch(&self) -> Result<String> {
        let out = self.git.output(&["rev-parse", "--abbrev-ref", "HEAD"])?;

        Ok(out.trimmed().to_owned())
    }

    /// Like `$(git rev-parse rev)` in the shell: on failure git prints the
    /// argument itself, which is used for the comparison anyway.
    fn rev_parse(&self, rev: &str, quiet: bool) -> Result<String> {
        let args = ["rev-parse", rev];

        let out = if quiet { self.git.quiet(&args)? } else { self.git.output(&args)? };

        Ok(out.trimmed().to_owned())
    }

    fn commits_differ(&self, a: &str, b: &str, quiet: bool) -> Result<bool> {
        let a = self.rev_parse(a, quiet)?;
        let b = self.rev_parse(b, quiet)?;

        Ok(a != b)
    }

    fn status_empty(&self, quiet: bool) -> Result<bool> {
        let args = ["status", "--porcelain"];

        let out = if quiet { self.git.quiet(&args)? } else { self.git.output(&args)? };

        Ok(out.trimmed().is_empty())
    }

    fn checkout(&self, args: &[&str]) -> Result<()> {
        let mut full = vec!["checkout"];
        full.extend_from_slice(args);

        let out = self.git.combined(&full)?;

        if out.success { Ok(()) } else { Err(Error::failed(out.trimmed())) }
    }

    fn fetch(&mut self, args: &[&str]) -> Result<()> {
        self.ui.msg_start(&format!("Fetching {}", args.join(" ")));

        let mut full = vec!["fetch", "--update-head-ok"];
        full.extend_from_slice(args);

        let out = self.git.combined(&full)?;

        if !out.success {
            return Err(Error::failed(out.trimmed()));
        }

        self.ui.msg_end(Status::Done);

        Ok(())
    }

    fn tag(&self, tag: &str) -> Result<()> {
        let message = format!("--message={tag}");
        let out = self.git.combined(&["tag", &message, tag])?;

        if out.success { Ok(()) } else { Err(Error::failed(out.trimmed())) }
    }

    fn push(&mut self, args: &[&str]) -> Result<()> {
        self.ui.msg_start(&format!("Pushing {}", args.join(" ")));

        let mut full = vec!["push"];
        full.extend_from_slice(args);

        let out = self.git.combined(&full)?;

        if !out.success {
            return Err(Error::failed(out.trimmed()));
        }

        self.ui.msg_end(Status::Done);

        Ok(())
    }

    fn checkout_new_branch(&mut self, name: &str) -> Result<()> {
        self.ui.msg_start(&format!("Creating branch '{name}'"));
        self.checkout(&["-b", name])?;
        self.ui.msg_end(Status::Done);

        Ok(())
    }

    /// Creates the branch from its remote counterpart when it exists, otherwise
    /// from `to`.
    fn create_branch(&mut self, name: &str, to: &str) -> Result<()> {
        let to = if self.remote_branch_exists(name)? {
            format!("{}/{name}", self.s.origin)
        } else {
            to.to_owned()
        };

        self.ui.msg_start(&format!("Creating branch '{name}' on '{to}'"));

        let out = self.git.output(&["branch", name, &to])?;

        if !out.success {
            return Err(Error::GitFailed { args: format!("branch {name} {to}") });
        }

        self.ui.msg_end(Status::Done);

        Ok(())
    }

    /// Any revision counts, so a tag of the same name makes it "exist" too, as in
    /// omgf.
    fn local_branch_exists(&self, name: &str) -> Result<bool> {
        let out = self.git.quiet(&["rev-parse", "--verify", name])?;

        Ok(out.success)
    }

    fn remote_branch_exists(&self, name: &str) -> Result<bool> {
        let out = self.git.quiet(&["ls-remote", "--heads", &self.s.origin])?;

        // offline: fall back to remote-tracking branches
        if !out.success {
            let tracking = format!("refs/remotes/{}/{name}", self.s.origin);
            let out = self.git.quiet(&["show-ref", "--verify", "--quiet", &tracking])?;

            return Ok(out.success);
        }

        let suffix = format!("{REFSHEADS}/{name}");

        for line in out.text.lines() {
            if line.ends_with(&suffix) {
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn branch_exists(&self, name: &str) -> Result<bool> {
        if self.local_branch_exists(name)? {
            return Ok(true);
        }

        self.remote_branch_exists(name)
    }

    fn tag_here(&self, tag: &str) -> Result<bool> {
        let out = self.git.output(&["tag", "--points-at", "HEAD"])?;

        for line in out.text.lines() {
            if line == tag {
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn tags(&self) -> Result<Vec<String>> {
        let out = self.git.output(&["tag"])?;

        Ok(out.text.lines().map(str::to_owned).collect())
    }

    fn repo_exists(&self) -> bool {
        match self.git.quiet(&["rev-parse", "--git-dir"]) {
            Ok(out) => out.success,
            Err(_) => false,
        }
    }

    fn remote_exists(&self) -> Result<()> {
        let key = format!("remote.{}.url", self.s.origin);
        let out = self.git.output(&["config", &key])?;

        if out.success {
            Ok(())
        } else {
            Err(Error::failed(format!("Remote url for '{}' does not exist", self.s.origin)))
        }
    }

    fn remote_url(&self, remote: &str) -> Result<String> {
        let key = format!("remote.{remote}.url");
        let out = self.git.output(&["config", &key])?;

        Ok(url::trim_url(out.trimmed()))
    }

    fn commit_all(&self, msg: &str) -> Result<()> {
        self.git.run(&["commit", "-am", msg])?;

        Ok(())
    }

    /// Whether `to` has commits that `from` does not (`git log from..to`).
    fn has_additional_commits(&self, from: &str, to: &str) -> Result<bool> {
        let range = format!("{from}..{to}");
        let out = self.git.output(&["log", &range])?;

        Ok(!out.trimmed().is_empty())
    }

    /// Merges `from` into `into` and checks out the original branch again. With
    /// `no_commit` the merge is left uncommitted on `into`.
    fn merge_branches(&mut self, from: &str, into: &str, no_commit: bool) -> Result<()> {
        let prev = self.current_branch()?;

        self.ui.msg_start(&format!("Merging '{from}' into branch '{into}'"));

        if !self.has_additional_commits(into, from)? {
            self.ui.msg_end(Status::Skip);
            return Ok(());
        }

        self.checkout(&[into])?;

        let commit = if no_commit { "--no-commit" } else { "--commit" };

        let out = self.git.combined(&["merge", "--no-ff", commit, from])?;

        if !out.success {
            return Err(Error::Conflict(out.trimmed().to_owned()));
        }

        if !no_commit {
            self.checkout(&[&prev])?;
        }

        self.ui.msg_end(Status::Done);

        Ok(())
    }

    /// Deletes the processed branch locally and on the remote.
    fn delete_branch(&mut self) -> Result<()> {
        let branch = self.branch.clone();

        if eq_nc(&self.current_branch()?, &branch) {
            let dev = self.s.dev_branch.clone();
            self.checkout(&[&dev])?;
        }

        if self.remote_branch_exists(&branch)? {
            self.ui.msg_start(&format!("Deleting remote branch '{branch}'"));

            let refspec = format!(":{REFSHEADS}/{branch}");
            let out = self.git.combined(&["push", &self.s.origin, &refspec])?;

            if !out.success {
                return Err(Error::failed(out.trimmed()));
            }

            self.ui.msg_end(Status::Done);
        }

        self.ui.msg_start(&format!("Deleting local branch '{branch}'"));
        self.git.run(&["branch", "-d", &branch])?;
        self.ui.msg_end(Status::Done);

        Ok(())
    }

    fn stash(&mut self) -> Result<()> {
        if self.status_empty(true)? {
            return Ok(());
        }

        self.ui.msg_start("Stashing files");

        self.git.run(&["add", "-A"])?;
        self.git.run(&["stash"])?;

        if !self.status_empty(true)? {
            self.ui.msg_end(Status::Fail);
            return Err(Error::GitFailed { args: "stash".into() });
        }

        self.stashed = true;
        self.ui.msg_end(Status::Done);

        Ok(())
    }

    fn stash_pop(&mut self) -> Result<()> {
        if !self.stashed {
            return Ok(());
        }

        self.ui.msg_start("Popping stashed files");

        let out = self.git.output(&["stash", "pop"])?;

        if !out.success {
            self.ui.msg_end(Status::Fail);
            return Err(Error::GitFailed { args: "stash pop".into() });
        }

        self.ui.msg_end(Status::Done);

        Ok(())
    }

    fn read_file(path: &str) -> Result<String> {
        match fs::read_to_string(path) {
            Ok(content) => Ok(content),
            Err(e) => Err(Error::io(path, e)),
        }
    }

    fn write_file(path: &str, content: &str) -> Result<()> {
        match fs::write(path, content) {
            Ok(()) => Ok(()),
            Err(e) => Err(Error::io(path, e)),
        }
    }

    /// Name of the version in commit messages: the version file, or "version"
    /// when a script manages it.
    fn version_label(&self) -> String {
        match self.source.file() {
            Some(path) => path.to_owned(),
            None => "version".to_owned(),
        }
    }

    fn load_version(&mut self) -> Result<()> {
        let Some(content) = self.source.read()? else {
            return Err(Error::not_conform("Version file not found"));
        };

        let from_script = self.source.file().is_none();

        self.ver = match version::parse_version_file(&content) {
            Ok(v) => v,

            Err(_) if from_script => {
                let output = content.trim();

                return Err(Error::failed(format!(
                    "Version script printed '{output}', expected MAJOR.MINOR.PATCH"
                )));
            }

            Err(version::VersionFileError::Empty) => {
                return Err(Error::not_conform("Version file is empty"));
            }

            Err(version::VersionFileError::InvalidFormat) => {
                return Err(Error::failed("Invalid version file content format"));
            }
        };

        self.stable = format!("{}{}.{}", self.s.prefix, self.ver.major, self.ver.minor);
        self.branch = self.current_branch()?;

        Ok(())
    }

    fn stable_tag(&self) -> String {
        format!("{}.{}", self.stable, self.ver.patch)
    }

    /// Returns `true` when the file is missing and should be created. An empty
    /// path is accepted when `allow_empty_path` is set (no changelog).
    fn file_needs_init(&self, path: &str, allow_empty_path: bool) -> Result<bool> {
        if Path::new(path).is_file() {
            return Ok(false);
        }

        if path.is_empty() && allow_empty_path {
            return Ok(false);
        }

        if !self.s.opts.conform {
            // omgf's wording, "or empty" belongs to the version file
            let or_empty = if allow_empty_path { "" } else { " or empty" };

            return Err(Error::not_conform(format!("Missing{or_empty} file '{path}'")));
        }

        Ok(true)
    }

    fn commit_init_file(&mut self, path: &str, content_written: Result<()>) -> Result<()> {
        content_written?;

        self.git.run(&["add", path])?;
        self.git.run(&["commit", "-m", &format!("Initializing '{path}' file")])?;

        Ok(())
    }

    fn validate(&mut self) -> Result<()> {
        self.validate_requirements()?;
        self.validate_git_repository()?;
        self.validate_files()?;

        let branch = self.branch.clone();
        self.validate_main_tag(&branch)?;

        self.validate_dev()?;
        self.validate_status_empty()?;
        self.validate_changelog_heading()?;
        self.validate_params()
    }

    fn validate_requirements(&self) -> Result<()> {
        let installed = match self.git.version() {
            Some(v) if v >= git::MIN_VERSION => return Ok(()),
            Some(v) => v.to_string(),
            None => "no Git installed".to_owned(),
        };

        Err(Error::failed(format!(
            "OMGF requires Git version {} or later (you have {installed})",
            git::MIN_VERSION
        )))
    }

    fn validate_git_repository(&mut self) -> Result<()> {
        let conform = self.s.opts.conform;

        // rgf works from the repository root, wherever it is started
        let out = self.git.quiet(&["rev-parse", "--show-toplevel"])?;

        if out.success {
            let root = out.trimmed().to_owned();

            if let Err(e) = env::set_current_dir(&root) {
                return Err(Error::io(root, e));
            }
        }

        if !self.repo_exists() {
            if !conform {
                return Err(Error::not_conform("Git repository does not exist"));
            }

            self.ui.msg_start("Initializing git repository");
            self.git.run(&["init"])?;

            let head = format!("{REFSHEADS}/{}", self.s.main_branch);
            self.git.run(&["symbolic-ref", "HEAD", &head])?;

            self.ui.msg_end(Status::Done);
        }

        let has_commits = self.git.quiet(&["log"])?.success;
        let main = self.s.main_branch.clone();

        if !has_commits {
            if !conform {
                return Err(Error::not_conform("Git repository without commits"));
            }

            self.initial_commit()?;
        } else if !self.local_branch_exists(&main)? {
            if !conform {
                return Err(Error::not_conform(format!("Missing branch '{main}'")));
            }

            self.create_branch(&main, "HEAD")?;
        }

        Ok(())
    }

    fn initial_commit(&mut self) -> Result<()> {
        if self.status_empty(true)? {
            return Ok(());
        }

        self.ui.msg_start("Initial commit");

        let added = self.git.output(&["add", "-A"])?.success;

        let committed = if added {
            self.git.output(&["commit", "-m", "Commit initial files"])?.success
        } else {
            false
        };

        if !committed {
            return Err(Error::failed("Unable to commit existing files"));
        }

        self.ui.msg_end(Status::Done);

        Ok(())
    }

    fn validate_files(&mut self) -> Result<()> {
        if let Some(version_file) = self.source.file().map(str::to_owned)
            && self.file_needs_init(&version_file, false)?
        {
            self.ui.msg_start(&format!("Initializing '{version_file}' file"));

            let written = self.source.write("0.0.0");
            self.commit_init_file(&version_file, written)?;

            self.ui.msg_end(Status::Done);
        }

        let changelog_file = self.s.changelog_file.clone();

        if self.file_needs_init(&changelog_file, true)? {
            self.ui.msg_start(&format!("Initializing '{changelog_file}' file"));

            let content = format!("{}\n", self.s.changelog_header);
            let written = Self::write_file(&changelog_file, &content);
            self.commit_init_file(&changelog_file, written)?;

            self.ui.msg_end(Status::Done);
        }

        self.load_version()
    }

    /// The main and stable branches must have the current version tag on HEAD.
    fn validate_main_tag(&mut self, branch: &str) -> Result<()> {
        let on_stable = eq_nc(branch, &self.s.main_branch) || eq_nc(branch, &self.stable);

        if !on_stable {
            return Ok(());
        }

        let tag = self.stable_tag();

        if self.tag_here(&tag)? {
            return Ok(());
        }

        if !self.s.opts.conform {
            return Err(Error::not_conform(format!("Missing tag '{tag}' on current HEAD")));
        }

        self.tag(&tag)
    }

    /// Last commit of main missing in dev (`git cherry -v dev main`), empty when
    /// there is none.
    fn main_last_change(&self) -> Result<String> {
        let out = self.git.output(&["cherry", "-v", &self.s.dev_branch, &self.s.main_branch])?;

        let Some(last) = out.trimmed().lines().last() else {
            return Ok(String::new());
        };

        match last.split(' ').nth(1) {
            Some(hash) => Ok(hash.to_owned()),
            None => Ok(String::new()),
        }
    }

    fn validate_dev(&mut self) -> Result<()> {
        let dev = self.s.dev_branch.clone();
        let main = self.s.main_branch.clone();

        if !self.local_branch_exists(&dev)? {
            if !self.s.opts.conform {
                return Err(Error::not_conform(format!("Missing branch '{dev}'")));
            }

            self.create_branch(&dev, &main)?;
        }

        let last_change = self.main_last_change()?;

        if last_change.is_empty() {
            return Ok(());
        }

        let out = self.git.output(&["branch", "--contains", &last_change])?;
        let mut merged = false;

        for line in out.text.lines() {
            // lines are `* name` or `  name`
            let name = line.get(2..).unwrap_or("").trim();

            if name == dev {
                merged = true;
            }
        }

        if merged {
            return Ok(());
        }

        if !self.s.opts.conform {
            return Err(Error::not_conform(format!("Branch {main} is not merged with '{dev}'")));
        }

        self.merge_branches(&last_change, &dev, false)
    }

    fn validate_status_empty(&mut self) -> Result<()> {
        if self.s.opts.force {
            return self.stash();
        }

        if self.status_empty(false)? { Ok(()) } else { Err(Error::Uncommitted) }
    }

    fn validate_changelog_heading(&mut self) -> Result<()> {
        let path = self.s.changelog_file.clone();

        // an unreadable changelog is treated as one without a heading
        let content = fs::read_to_string(&path).unwrap_or_default();

        if changelog::has_heading(&content) {
            return Ok(());
        }

        if !self.s.opts.conform {
            return Err(Error::not_conform(format!("File {path} missing '# Heading'")));
        }

        let msg = format!("Add default heading to {path}");

        self.ui.msg_start(&msg);

        let new = format!("{}\n{}\n", self.s.changelog_header, content.trim_end_matches('\n'));
        Self::write_file(&path, &new)?;
        self.commit_all(&msg)?;

        self.ui.msg_end(Status::Done);

        Ok(())
    }

    fn validate_params(&mut self) -> Result<()> {
        let args = self.s.opts.args.clone();

        match args.as_slice() {
            [] => {}

            [one] => match Keyword::parse(one) {
                Some(keyword) => self.par_kw = Some((keyword, one.clone())),
                None => self.par_name = Some(one.clone()),
            },

            [kw, name] => {
                let Some(keyword) = Keyword::parse(kw) else {
                    return Err(Error::failed(format!("Parameter '{kw}' is not a valid keyword")));
                };

                self.par_kw = Some((keyword, kw.clone()));
                self.par_name = Some(name.clone());
            }

            _ => return Err(Error::failed("Wrong number of parameters")),
        }

        let Some(name) = &self.par_name else {
            return Ok(());
        };

        if name.is_empty() {
            return Ok(());
        }

        let refname = format!("{REFSHEADS}/{name}");
        let out = self.git.output(&["check-ref-format", &refname])?;

        if !out.success {
            return Err(Error::failed("Invalid branch name format"));
        }

        Ok(())
    }

    /// `vX.Y`, case-insensitive as in omgf.
    fn is_stable_name(&self, name: &str) -> bool {
        let pattern = format!(r"(?i)^{}\d+\.\d+$", regex::escape(&self.s.prefix));

        match Regex::new(&pattern) {
            Ok(re) => re.is_match(name),
            Err(_) => false,
        }
    }

    /// Decided by the part of the name before the first `-`; rgf also accepts
    /// the whole name for main, dev and release.
    fn classify(&self, branch: &str) -> BranchKind {
        let head = match branch.split_once('-') {
            Some((head, _)) => head,
            None => branch,
        };

        let is = |name: &str| eq_nc(head, name) || eq_nc(branch, name);

        if eq_nc(head, "HEAD") || is(&self.s.main_branch) || self.is_stable_name(head) {
            BranchKind::Stable
        } else if is(&self.s.dev_branch) {
            BranchKind::Dev
        } else if eq_nc(head, &self.s.feature_prefix) {
            BranchKind::Feature
        } else if is(&self.s.release_branch) {
            BranchKind::Release
        } else if eq_nc(head, &self.s.hotfix_prefix) {
            BranchKind::Hotfix
        } else {
            BranchKind::Unknown
        }
    }

    /// First free name of `name`, `name-1`, `name-2`, ...
    fn free_branch_name(&self, name: &str) -> Result<String> {
        if !self.branch_exists(name)? {
            return Ok(name.to_owned());
        }

        let mut count = 1;

        loop {
            let candidate = format!("{name}-{count}");

            if !self.branch_exists(&candidate)? {
                return Ok(candidate);
            }

            count += 1;
        }
    }

    /// `<prefix>-<name>`, made unique. An empty name means the user name; a name
    /// that already has the prefix is used as it is.
    fn prefix_branch(&self, prefix: &str, name: &str) -> Result<String> {
        let dashed = format!("{prefix}-").to_lowercase();

        if name.to_lowercase().starts_with(&dashed) {
            return Ok(name.to_owned());
        }

        let name = if name.is_empty() { user_name()? } else { name.to_owned() };

        self.free_branch_name(&format!("{prefix}-{name}"))
    }

    fn user_hotfix_branch(&self) -> Result<String> {
        self.prefix_branch(&self.s.hotfix_prefix, &user_name()?)
    }

    fn process(&mut self) -> Result<()> {
        if self.s.opts.init {
            let dev = self.s.dev_branch.clone();
            return self.checkout(&[&dev]);
        }

        match (self.par_kw.clone(), self.par_name.clone()) {
            (None, None) => self.process_branch(),
            (Some((keyword, _)), None) => self.process_keyword(keyword),
            (keyword, Some(name)) => self.process_name(keyword.map(|(k, _)| k), &name),
        }
    }

    /// No arguments: the action depends on the current branch. In a terminal the
    /// user picks it from a menu with that action preselected.
    fn process_branch(&mut self) -> Result<()> {
        let branch = self.branch.clone();
        let kind = self.classify(&branch);

        if self.ui.interactive() && !self.ui.assume_yes() {
            let action = self.ask_action(kind)?;

            self.preconfirmed = matches!(
                action,
                Action::FinishFeature
                    | Action::MergeRelease
                    | Action::FinishRelease
                    | Action::FinishHotfix
            );

            let result = self.run_action(action);
            self.preconfirmed = false;

            return result;
        }

        let action = match kind {
            BranchKind::Stable => Action::StartHotfix,
            BranchKind::Dev => Action::StartFeature,
            BranchKind::Feature => Action::FinishFeature,
            BranchKind::Release => Action::MergeRelease,
            BranchKind::Hotfix => Action::FinishHotfix,

            BranchKind::Unknown => {
                return Err(Error::failed(format!("Current branch '{branch}' is not recognized")));
            }
        };

        self.run_action(action)
    }

    fn ask_action(&mut self, kind: BranchKind) -> Result<Action> {
        let branch = self.branch.clone();
        let dev = self.s.dev_branch.clone();
        let main = self.s.main_branch.clone();
        let release = self.s.release_branch.clone();
        let pr = self.s.opts.request;

        let merge_detail = |into: &str| {
            if pr {
                format!("push and get a pull request URL for '{into}'")
            } else {
                format!("into '{into}'")
            }
        };

        let mut choices = match kind {
            BranchKind::Stable => vec![
                Choice::new("Start a hotfix", Action::StartHotfix)
                    .detail(format!("from the latest {} tag", self.stable)),
                Choice::new(format!("Switch to '{dev}'"), Action::SwitchTo(dev.clone())),
            ],

            BranchKind::Dev => vec![
                Choice::new("Start a feature", Action::StartFeature)
                    .detail("new branch or one in progress"),
                Choice::new("Create a release", Action::CreateRelease)
                    .detail(format!("branch '{release}' from '{dev}'")),
            ],

            BranchKind::Feature => vec![
                Choice::new(format!("Finish feature '{branch}'"), Action::FinishFeature)
                    .detail(merge_detail(&dev)),
                Choice::new("Start another feature", Action::StartFeature),
                Choice::new(format!("Switch to '{dev}'"), Action::SwitchTo(dev.clone())),
            ],

            BranchKind::Release => vec![
                Choice::new(format!("Merge '{release}' into '{dev}'"), Action::MergeRelease)
                    .detail("keeps the release open"),
                Choice::new("Finish the release", Action::FinishRelease)
                    .detail("stable branch, tag and merge into main"),
            ],

            BranchKind::Hotfix => vec![
                Choice::new(format!("Finish hotfix '{branch}'"), Action::FinishHotfix)
                    .detail(merge_detail(&self.stable)),
            ],

            BranchKind::Unknown => vec![
                Choice::new(format!("Switch to '{dev}'"), Action::SwitchTo(dev.clone())),
                Choice::new(format!("Switch to '{main}'"), Action::SwitchTo(main.clone())),
            ],
        };

        choices.push(Choice::new("Pull", Action::Pull).detail("fetch branches and tags"));
        choices.push(Choice::new("Push", Action::Push).detail("push branches and tags"));

        let question = format!("What do you want to do on '{branch}'?");

        self.ui.ask(Select::new(&question, choices))
    }

    fn run_action(&mut self, action: Action) -> Result<()> {
        match action {
            Action::StartFeature => self.start_feature(),
            Action::StartHotfix => self.start_hotfix(),
            Action::FinishFeature => self.merge_feature(),
            Action::CreateRelease => self.release(),
            Action::MergeRelease => self.merge_release(),
            Action::FinishRelease => self.release_release(),
            Action::FinishHotfix => self.merge_hotfix(),
            Action::Pull => self.pull(),
            Action::Push => self.push_all(),
            Action::SwitchTo(branch) => self.checkout_branch(&branch),
        }
    }

    /// Confirmation of an action the user may already have chosen in the menu.
    fn confirm_action(&mut self, msg: &str) -> Result<bool> {
        if self.preconfirmed {
            self.preconfirmed = false;
            return Ok(true);
        }

        self.ui.confirm(msg)
    }

    fn start_feature(&mut self) -> Result<()> {
        let prefix = self.s.feature_prefix.clone();

        let result = match self.ask_branch(&prefix, "feature")? {
            BranchChoice::Existing(branch) => self.checkout_branch(&branch),
            BranchChoice::New(branch) => self.feature(&branch),
        };

        self.preconfirmed = false;

        result
    }

    fn start_hotfix(&mut self) -> Result<()> {
        let prefix = self.s.hotfix_prefix.clone();

        let result = match self.ask_branch(&prefix, "hotfix")? {
            BranchChoice::Existing(branch) => self.checkout_branch(&branch),
            BranchChoice::New(branch) => self.hotfix(&branch, None),
        };

        self.preconfirmed = false;

        result
    }

    fn prefixed_branches(&self, prefix: &str) -> Result<Vec<String>> {
        let pattern = format!("{REFSHEADS}/{prefix}-*");
        let out = self.git.quiet(&["for-each-ref", "--format=%(refname:short)", &pattern])?;

        Ok(out.text.lines().map(str::to_owned).collect())
    }

    /// Without a terminal (or with `--yes`) it is a new branch named after the
    /// user, as in omgf.
    fn ask_branch(&mut self, prefix: &str, kind: &str) -> Result<BranchChoice> {
        let default = self.prefix_branch(prefix, "")?;

        if !self.ui.interactive() || self.ui.assume_yes() {
            return Ok(BranchChoice::New(default));
        }

        let existing = self.prefixed_branches(prefix)?;

        if !existing.is_empty() {
            let mut choices = vec![Choice::new(format!("New {kind} branch"), None)];

            for branch in existing {
                choices.push(Choice::new(branch.clone(), Some(branch)).detail("continue"));
            }

            let question = format!("Start a new {kind} or continue one?");

            if let Some(branch) = self.ui.ask(Select::new(&question, choices))? {
                return Ok(BranchChoice::Existing(branch));
            }
        }

        let dashed = format!("{prefix}-");
        let initial = default.strip_prefix(&dashed).unwrap_or(&default).to_owned();
        let question = format!("Name of the new {kind} branch");

        let input = Input::new(&question, &initial)
            .prefix(&dashed)
            .validate(move |name| validate_new_branch(name, &dashed));

        let branch = self.ui.ask(input)?;

        // the name was just typed, asking to create it again would be noise
        self.preconfirmed = true;

        Ok(BranchChoice::New(branch))
    }

    fn process_keyword(&mut self, keyword: Keyword) -> Result<()> {
        match keyword {
            Keyword::Hotfix => self.start_hotfix(),
            Keyword::Feature => self.start_feature(),

            Keyword::Release => {
                if eq_nc(&self.branch, &self.s.release_branch) {
                    self.release_release()
                } else {
                    self.release()
                }
            }

            Keyword::Pull => self.pull(),
            Keyword::Push => self.push_all(),
        }
    }

    /// A branch name was given; without a keyword the current branch decides
    /// between hotfix and feature.
    fn process_name(&mut self, keyword: Option<Keyword>, name: &str) -> Result<()> {
        let keyword = match keyword {
            Some(keyword) => keyword,

            None => match self.classify(&self.branch) {
                BranchKind::Stable | BranchKind::Release | BranchKind::Hotfix => Keyword::Hotfix,
                BranchKind::Dev | BranchKind::Feature => Keyword::Feature,

                BranchKind::Unknown => {
                    return Err(Error::failed(format!(
                        "Current branch '{}' is not recognized",
                        self.branch
                    )));
                }
            },
        };

        match keyword {
            Keyword::Hotfix => {
                let prefix = self.s.hotfix_prefix.clone();
                self.hotfix(&prefix, Some(name))
            }

            Keyword::Feature => {
                let branch = format!("{}-{name}", self.s.feature_prefix);
                self.feature(&branch)
            }

            _ => {
                let typed = match &self.par_kw {
                    Some((_, typed)) => typed.clone(),
                    None => String::new(),
                };

                Err(Error::failed(format!("'{typed}' with second parameter is not supported")))
            }
        }
    }

    fn checkout_branch(&mut self, branch: &str) -> Result<()> {
        self.ui.msg_start(&format!("Checkout '{branch}'"));

        if eq_nc(&self.current_branch()?, branch) {
            self.ui.msg_end(Status::Skip);
            return Ok(());
        }

        self.checkout(&[branch])?;
        self.ui.msg_end(Status::Done);

        Ok(())
    }

    /// Returns `false` when the user declines.
    fn confirm_checkout(&mut self, branch: &str, msg: Option<&str>) -> Result<bool> {
        let msg = match msg {
            Some(msg) => msg.to_owned(),
            None => format!("* Branch '{branch}' already exists, checkout?"),
        };

        if !self.ui.confirm(&msg)? {
            // compat: omgf exits with an error, which scripts may rely on
            if self.compat() {
                return Err(Error::Declined);
            }

            return Ok(false);
        }

        self.checkout_branch(branch)?;

        Ok(true)
    }

    fn release(&mut self) -> Result<()> {
        let release = self.s.release_branch.clone();
        let dev = self.s.dev_branch.clone();
        let main = self.s.main_branch.clone();

        if self.branch_exists(&release)? {
            self.confirm_checkout(&release, None)?;
            return Ok(());
        }

        // a release can be created only from commits of dev since its last
        // release merge
        let reflog = self.git.output(&["reflog", "show", &dev, "--format=%h:%gs"])?;
        let marker = format!(":merge {release}:");
        let mut last_merge = String::new();

        for line in reflog.text.lines() {
            if line.contains(&marker) {
                last_merge = line.split(':').next().unwrap_or("").to_owned();
                break;
            }
        }

        let hashes = self.git.output(&["reflog", "show", &dev, "--format=%H"])?;
        let head = self.rev_parse("HEAD", false)?;
        let mut head_valid = false;

        for line in hashes.text.lines() {
            if !last_merge.is_empty() && line.contains(&last_merge) {
                break;
            }

            if line.contains(&head) {
                head_valid = true;
                break;
            }
        }

        let mut confirmed = false;

        if !head_valid {
            let msg = format!(
                "* Unable to create '{release}' from current commit, create '{release}' from '{dev}'?"
            );

            if !self.confirm_checkout(&dev, Some(&msg))? {
                return Ok(());
            }

            confirmed = true;
        }

        let diff = self.git.output(&["diff", "HEAD", &main])?;

        if diff.trimmed().is_empty() {
            return Err(Error::failed(format!(
                "Current HEAD is same as branch '{main}', nothing to do"
            )));
        }

        let question = format!("* Create branch '{release}' from current HEAD?");

        // the question was already asked when switching to the dev branch
        let question = if confirmed { None } else { Some(question.as_str()) };

        let Some(major) = self.ask_release_kind(question)? else {
            return Ok(());
        };

        self.checkout_new_branch(&release)?;

        if major {
            self.ver.major += 1;
            self.ver.minor = 0;
        } else {
            self.ver.minor += 1;
        }

        self.ver.patch = 0;

        self.commit_version()?;
        self.load_version()?;
        self.update_changelog_header()
    }

    /// Whether the release is a major one, `None` when the user declines.
    /// Without a terminal `--major` decides.
    fn ask_release_kind(&mut self, question: Option<&str>) -> Result<Option<bool>> {
        let major = self.s.opts.major;

        if !self.ui.interactive() || self.ui.assume_yes() {
            let Some(question) = question else {
                return Ok(Some(major));
            };

            if self.confirm_action(question)? {
                return Ok(Some(major));
            }

            return Ok(None);
        }

        let v = self.ver;
        let next_minor = format!("{}.{}.0", v.major, v.minor + 1);
        let next_major = format!("{}.0.0", v.major + 1);

        let mut choices = vec![
            Choice::new("Minor release", Some(false)).detail(format!("{v} → {next_minor}")),
            Choice::new("Major release", Some(true)).detail(format!("{v} → {next_major}")),
        ];

        let title = match question {
            Some(question) => {
                choices.push(Choice::new("Cancel", None));
                question.strip_prefix("* ").unwrap_or(question).to_owned()
            }

            None => "Which release is it?".to_owned(),
        };

        // index into [minor, major]
        let default = usize::from(major);

        self.ui.ask(Select::new(&title, choices).default_index(default))
    }

    fn feature(&mut self, name: &str) -> Result<()> {
        if self.branch_exists(name)? {
            self.confirm_checkout(name, None)?;
            return Ok(());
        }

        let msg = format!("* Create branch '{name}' from branch '{}'?", self.s.dev_branch);

        if !self.confirm_action(&msg)? {
            return Ok(());
        }

        self.checkout_new_branch(name)
    }

    /// Whether HEAD is the current stable tag.
    fn hotfixable(&self) -> bool {
        match self.commits_differ(&self.stable_tag(), "HEAD", true) {
            Ok(differ) => !differ,
            Err(_) => false,
        }
    }

    /// Without `name`, `first` is the hotfix branch name. With `name`, `first` is
    /// the hotfix prefix and `name` either a stable version (`vX.Y`) to hotfix or
    /// a branch name.
    fn hotfix(&mut self, first: &str, name: Option<&str>) -> Result<()> {
        let hotfix_name = match name {
            None => first.to_owned(),

            Some(name) => {
                let pattern = format!(r"^{}[0-9]+\.[0-9]+$", regex::escape(&self.s.prefix));

                let is_version = match Regex::new(&pattern) {
                    Ok(re) => re.is_match(name),
                    Err(_) => false,
                };

                if is_version {
                    self.stable = name.to_owned();
                    self.user_hotfix_branch()?
                } else {
                    format!("{first}-{name}")
                }
            }
        };

        // hotfix starts from the latest tag of the stable version
        let stable_dot = format!("{}.", self.stable);
        let tags = self.tags()?;
        let stable_tags = tags.iter().map(String::as_str).filter(|t| t.starts_with(&stable_dot));

        let to = match version::version_max(stable_tags) {
            Some(tag) => tag.to_owned(),
            None => self.s.main_branch.clone(),
        };

        if self.branch_exists(&hotfix_name)? {
            self.confirm_checkout(&hotfix_name, None)?;
            return Ok(());
        }

        if !self.confirm_action(&format!("* Create hotfix '{hotfix_name}' from '{to}'?"))? {
            return Ok(());
        }

        self.checkout_branch(&to)?;
        self.load_version()?;

        if !eq_nc(&self.branch, &self.s.main_branch) {
            self.create_stable_branch()?;
        }

        self.checkout_new_branch(&hotfix_name)
    }

    /// Checks out the main or the stable branch when HEAD is on it, otherwise
    /// creates the stable branch.
    fn create_stable_branch(&mut self) -> Result<()> {
        let main = self.s.main_branch.clone();
        let stable = self.stable.clone();
        let branch = self.branch.clone();

        if !self.commits_differ(&branch, &main, false)? {
            return self.checkout(&[&main]);
        }

        if self.branch_exists(&stable)? && !self.commits_differ(&branch, &stable, false)? {
            return self.checkout(&[&stable]);
        }

        self.checkout_new_branch(&stable)
    }

    fn merge_release(&mut self) -> Result<()> {
        let msg =
            format!("* Merge '{}' branch into '{}'?", self.s.release_branch, self.s.dev_branch);

        if !self.confirm_action(&msg)? {
            return Ok(());
        }

        let branch = self.branch.clone();
        let dev = self.s.dev_branch.clone();

        self.merge_branches(&branch, &dev, false)
    }

    fn pr_suffix(&self) -> &'static str {
        if self.s.opts.request { PR_SUFFIX } else { "" }
    }

    /// Finishes the release: merges it into dev and main and tags main.
    fn release_release(&mut self) -> Result<()> {
        let msg = format!("* Create stable branch from release{}?", self.pr_suffix());

        if !self.confirm_action(&msg)? {
            return Ok(());
        }

        let branch = self.branch.clone();
        let main = self.s.main_branch.clone();
        let dev = self.s.dev_branch.clone();

        self.merge_branches(&main, &branch, false)?;

        if self.s.opts.request {
            return self.request(&main);
        }

        self.checkout(&[&main])?;
        self.merge_branches(&branch, &dev, false)?;
        self.merge_branches(&branch, &main, false)?;
        self.tag(&format!("{}.0", self.stable))?;
        self.delete_branch()?;
        self.checkout(&[&dev])
    }

    /// Asks which service hosts the origin remote when it is not recognized, so
    /// compare and pull request links can be written. The answer is saved in
    /// the user's config; omgf's config is never changed.
    fn ensure_provider(&mut self) -> Result<()> {
        if self.provider_asked || self.compat() || !self.ui.interactive() || self.ui.assume_yes() {
            return Ok(());
        }

        self.provider_asked = true;

        let remote = self.remote_url(&self.s.origin)?;

        if remote.is_empty() || url::is_known(&remote, &self.s.instances) {
            return Ok(());
        }

        let host = url::host(&remote).to_owned();

        let choices = vec![
            Choice::new("GitHub", "github"),
            Choice::new("GitLab", "gitlab"),
            Choice::new("Bitbucket", "bitbucket"),
            Choice::new("None of them", "none").detail("write plain ranges like main..dev"),
        ];

        let question = format!("Which service hosts {host}? It decides the style of compare links");

        let Some(provider) = self.ui.ask_optional(Select::new(&question, choices))? else {
            return Ok(());
        };

        let path = config_file::remember_instance(&host, provider)?;

        self.ui.sayln(&format!("  saved in {}", path.display()));
        self.s.instances.push(Instance { uri: host, provider: provider.to_owned() });

        Ok(())
    }

    fn update_changelog_header(&mut self) -> Result<()> {
        self.ensure_provider()?;
        self.ui.msg_start("Updating version history header");

        let v = self.ver;
        let header = format!("## [{v}] - {}", chrono::Local::now().format("%Y-%m-%d"));

        let tags = self.tags()?;

        let prev_tag = match version::version_max(tags.iter().map(String::as_str)) {
            Some(tag) => tag.to_owned(),
            None => String::new(),
        };

        let new_tag = self.stable_tag();
        let remote = self.remote_url(&self.s.origin)?;
        let url = url::compare_url(&remote, &self.s.instances, &prev_tag, &new_tag);

        let compare = if url.is_empty() {
            format!("[{v}]: {prev_tag}..{new_tag}")
        } else {
            format!("[{v}]: {url}")
        };

        let path = self.s.changelog_file.clone();
        let content = Self::read_file(&path)?;

        Self::write_file(&path, &changelog::update_header(&content, &header, &compare))?;
        self.commit_all(&format!("Update {path} header"))?;

        self.ui.msg_end(Status::Done);

        Ok(())
    }

    fn write_changelog_line(&self, keyword: usize, message: &str) -> Result<()> {
        let main = &self.s.main_branch;
        let dev = &self.s.dev_branch;

        let remote = self.remote_url(&self.s.origin)?;
        let url = url::compare_url(&remote, &self.s.instances, main, dev);

        let compare = if url.is_empty() {
            format!("[Unreleased]: {main}..{dev}")
        } else {
            format!("[Unreleased]: {url}")
        };

        let path = &self.s.changelog_file;
        let content = Self::read_file(path)?;

        let updated = changelog::write_line(&content, keyword, message, &compare);

        Self::write_file(path, &updated)
    }

    /// Asks the user for changelog entries and commits them.
    /// Asked before anything is merged, so cancelling the form leaves the
    /// repository untouched.
    fn changelog_entries(&mut self, default: usize) -> Result<Vec<(usize, String)>> {
        if self.ui.interactive() {
            self.ensure_provider()?;
            self.ask_changelog_entries(default)
        } else {
            self.read_changelog_entries(default)
        }
    }

    fn update_changelog(&mut self, entries: Vec<(usize, String)>) -> Result<()> {
        for (keyword, message) in entries {
            self.write_changelog_line(keyword, &message)?;
        }

        self.ui.msg_start("Updating version history");

        if self.status_empty(true)? {
            self.ui.msg_end(Status::Skip);
            return Ok(());
        }

        self.commit_all(&format!("Update {}", self.s.changelog_file))?;
        self.ui.msg_end(Status::Done);

        Ok(())
    }

    fn ask_changelog_entries(&mut self, default: usize) -> Result<Vec<(usize, String)>> {
        let branch = self.branch.clone();
        let range = format!("{}..{branch}", self.s.dev_branch);
        let log = self.git.quiet(&["log", &range, "--pretty=format:%h %s"])?;

        let commits = log.text.lines().map(str::to_owned).collect();
        let question = format!("Changelog entries for '{branch}' ({})", self.s.changelog_file);

        self.ui.ask(ChangelogForm::new(&question, commits, default))
    }

    /// omgf's way: `Keyword: Message` lines until an empty line.
    fn read_changelog_entries(&mut self, default: usize) -> Result<Vec<(usize, String)>> {
        let branch = self.branch.clone();
        let range = format!("{}..{branch}", self.s.dev_branch);
        let commits = self.git.output(&["log", &range, "--pretty=format:*   %h %s"])?;

        self.ui.sayln("");
        self.ui.sayln("***");
        self.ui.sayln(&format!(
            "* Please enter the {branch} description for {}.",
            self.s.changelog_file
        ));
        self.ui.sayln("*");
        self.ui.sayln("* Keywords:");
        self.ui.sayln(&format!("*   {}", changelog::keywords_hint(default)));
        self.ui.sayln("*");
        self.ui.sayln(&format!("* Commits of '{branch}':"));
        self.ui.sayln(commits.trimmed());
        self.ui.sayln("*");

        if self.ui.stdin_is_tty() {
            self.ui.sayln("Type \"Keyword: Message\", empty line to end:");
        }

        let mut entries = Vec::new();

        while let Some(line) = self.ui.read_line()? {
            // shell `read` strips surrounding whitespace
            let line = line.trim_matches([' ', '\t']);

            if line.is_empty() {
                break;
            }

            match changelog::parse_entry(line, default) {
                Entry::InvalidKeyword(k) => self.ui.sayln(&format!("'{k}' is not a valid keyword")),
                Entry::Line(keyword, msg) => entries.push((keyword, msg)),
            }
        }

        Ok(entries)
    }

    fn merge_feature(&mut self) -> Result<()> {
        let branch = self.branch.clone();
        let dev = self.s.dev_branch.clone();

        if !self.has_additional_commits(&dev, &branch)? {
            return Err(Error::failed(format!(
                "Nothing to merge - feature branch '{branch}' is empty"
            )));
        }

        let msg = format!("* Merge feature '{branch}' into '{dev}'{}?", self.pr_suffix());

        if !self.confirm_action(&msg)? {
            return Ok(());
        }

        let entries = self.changelog_entries(changelog::FEATURE_KEYWORD)?;

        self.merge_branches(&dev, &branch, false)?;
        self.update_changelog(entries)?;

        if self.s.opts.request {
            return self.request(&dev);
        }

        self.merge_branches(&branch, &dev, false)?;
        self.checkout(&[&dev])?;
        self.delete_branch()
    }

    /// Takes over the version of `from` and merges `from` into the current branch.
    fn prepare_to_merge(&mut self, from: &str) -> Result<()> {
        let ver = self.source.read_at(&self.git, from)?;

        self.ui.msg_start(&format!("Updating version number from '{from}'"));

        if ver == self.ver.to_string() {
            self.ui.msg_end(Status::Skip);
        } else {
            self.source.write(&ver)?;
            self.commit_all(&format!("Update {} from '{from}'", self.version_label()))?;
            self.ui.msg_end(Status::Done);
        }

        self.load_version()?;

        let branch = self.branch.clone();

        self.merge_branches(from, &branch, false)
    }

    fn commit_version(&mut self) -> Result<()> {
        let v = self.ver.to_string();

        self.ui.msg_start(&format!("Increment version number to '{v}'"));
        self.source.write(&v)?;
        self.commit_all("Increment version number")?;
        self.ui.msg_end(Status::Done);

        Ok(())
    }

    /// Merges the hotfix into main (bumping the patch version and tagging) and
    /// into dev, and into release when it exists.
    fn merge_hotfix(&mut self) -> Result<()> {
        let into = self.s.main_branch.clone();
        let dev = self.s.dev_branch.clone();
        let branch = self.branch.clone();

        let msg = format!("* Merge hotfix into {into} and '{dev}'{}?", self.pr_suffix());

        if !self.confirm_action(&msg)? {
            return Ok(());
        }

        if self.has_additional_commits(&into, &branch)? {
            let entries = self.changelog_entries(changelog::HOTFIX_KEYWORD)?;

            self.prepare_to_merge(&into)?;

            self.ver.patch += 1;

            self.commit_version()?;
            self.update_changelog(entries)?;
            self.update_changelog_header()?;

            if self.s.opts.request {
                return self.request(&into);
            }

            self.merge_branches(&branch, &into, false)?;
            self.checkout(&[&into])?;
            self.tag(&self.stable_tag())?;
        }

        if self.s.opts.request {
            return self.request(&into);
        }

        let release = self.s.release_branch.clone();

        if self.branch_exists(&release)? {
            self.version_ignore_merge(&dev)?;
            self.version_ignore_merge(&release)?;
        } else {
            self.merge_branches(&branch, &dev, false)?;
        }

        self.delete_branch()
    }

    /// Merges the hotfix into `target`. On a conflict the version file is reset
    /// to the target's, but the conflict is still reported.
    fn version_ignore_merge(&mut self, target: &str) -> Result<()> {
        let branch = self.branch.clone();

        if !self.has_additional_commits(target, &branch)? {
            return Ok(());
        }

        match self.merge_branches(&branch, target, true) {
            Ok(()) => {
                self.commit_all(&format!("Merge branch '{branch}' into {target}"))?;
                self.checkout(&[&branch])
            }

            Err(Error::Conflict(out)) => {
                // files managed by a version script are unknown, so only the
                // version file can be reset
                if let Some(version_file) = self.source.file().map(str::to_owned) {
                    self.git.run(&["reset", &version_file])?;
                    self.checkout(&[&version_file])?;
                }

                Err(Error::Conflict(out))
            }

            Err(e) => Err(e),
        }
    }

    fn pull_branch(&mut self, branch: &str) -> Result<()> {
        if !self.remote_branch_exists(branch)? {
            return Ok(());
        }

        let origin = self.s.origin.clone();
        let refspec = format!("{branch}:{branch}");

        self.fetch(&[&origin, &refspec])
    }

    /// Stable branches (`vX.Y`) on the remote.
    fn remote_stable_branches(&self) -> Result<Vec<String>> {
        let out = self.git.output(&["branch", "-r"])?;
        let mut branches = Vec::new();

        let remote_prefix = format!("{}/", self.s.origin);

        for line in out.text.lines() {
            let Some(name) = line.trim().strip_prefix(&remote_prefix) else {
                continue;
            };

            if self.is_stable_name(name) {
                branches.push(name.to_owned());
            }
        }

        Ok(branches)
    }

    fn pull(&mut self) -> Result<()> {
        self.remote_exists()?;
        self.fetch(&["--tags"])?;

        let branches =
            [self.s.dev_branch.clone(), self.s.main_branch.clone(), self.s.release_branch.clone()];

        for branch in branches {
            self.pull_branch(&branch)?;
        }

        for stable in self.remote_stable_branches()? {
            self.pull_branch(&stable)?;
        }

        Ok(())
    }

    fn push_all(&mut self) -> Result<()> {
        let origin = self.s.origin.clone();
        let dev = self.s.dev_branch.clone();
        let main = self.s.main_branch.clone();
        let release = self.s.release_branch.clone();

        self.remote_exists()?;

        self.push(&[&origin, "--tags"])?;

        self.push(&[&origin, &dev])?;
        self.push(&[&origin, &main])?;

        if self.local_branch_exists(&release)? {
            self.push(&[&origin, &release])?;
        }

        for stable in self.remote_stable_branches()? {
            if self.local_branch_exists(&stable)? {
                self.push(&[&origin, &stable])?;
            }
        }

        Ok(())
    }

    /// Pushes the current branch and prints a pull request URL.
    fn request(&mut self, into: &str) -> Result<()> {
        let origin = self.s.origin.clone();
        let upstream = self.s.upstream.clone();
        let branch = self.branch.clone();

        self.remote_exists()?;

        if origin == upstream {
            self.push(&[&origin, into])?;
        }

        self.push(&[&origin, &branch])?;

        self.ensure_provider()?;

        let url = self.remote_url(&origin)?;
        let upstream_url = self.remote_url(&upstream)?;

        self.ui.say("Pull request URL: ");

        match url::request_url(&url, &upstream_url, &self.s.instances, into, &branch) {
            Some(request_url) => {
                self.ui.sayln(&request_url);
                Ok(())
            }

            None => Err(Error::failed("unknown - remote server name not recognized")),
        }
    }

    /// Describes the current branch and what to do next (`--what-now`).
    pub fn what_now(&mut self) -> Result<()> {
        if !self.s.opts.what_now {
            return Ok(());
        }

        self.ui.sayln("***");

        if !self.repo_exists() {
            self.ui.sayln("* Not a git repository");
            self.ui.sayln(&format!("* - Run '{} --init' to initialize", self.s.opts.prog_name));
            self.ui.sayln("***");
            return Ok(());
        }

        // with --dry-run the version is not loaded yet
        if self.branch.is_empty() {
            self.try_load_version_quietly();
        }

        let current = self.current_branch()?;
        let s = self.s.opts.prog_name.clone();
        let dev = self.s.dev_branch.clone();

        let is_hotfix_branch = self.classify(&current) == BranchKind::Hotfix;
        let release_name = self.s.release_branch.clone();

        let on_stable = eq_nc(&current, "HEAD")
            || eq_nc(&current, &self.s.main_branch)
            || self.is_stable_name(&current);

        let (kind, mut hints) = if on_stable {
            if self.hotfixable() {
                let hints = vec![format!("* - Run '{s}' to create hotfix or leave :)")];

                ("hotfixable stable branch", hints)
            } else if current == "HEAD" {
                let mut hints = Vec::new();

                if self.status_empty(true)? {
                    hints.push("* - Checkout to existing branch".to_owned());
                }

                ("unknown", hints)
            } else {
                let hints =
                    vec![format!("* - Run '{s}' to finish current hotfix or create new one.")];

                ("stable branch (being) hotfixed", hints)
            }
        } else if eq_nc(&current, &dev) {
            let hints = vec![
                "* - Do some bugfixes...".to_owned(),
                format!("* - Run '{s} MYFEATURE' to create new feature."),
                format!("* - Run '{s} release' to create release branch."),
            ];

            ("developing branch", hints)
        } else if eq_nc(&current, &release_name) {
            let hints = vec![
                "* - Do some bugfixes...".to_owned(),
                format!("* - Run '{s}' to merge only into '{dev}'."),
                format!("* - Run '{s} release' to create stable branch."),
            ];

            ("release branch", hints)
        } else if is_hotfix_branch {
            let hints = vec![
                "* - Do some hotfixes...".to_owned(),
                format!("* - Run '{s}' to merge hotfix into stable branch."),
            ];

            ("hotfix branch", hints)
        } else {
            let hints = vec![
                "* - Develop current feature...".to_owned(),
                format!("* - Run '{s}' to merge it into '{dev}'."),
            ];

            ("feature branch", hints)
        };

        if !self.status_empty(true)? {
            hints.push("*".to_owned());
            hints.push("* - Local changes detected; see 'git status' for more info".to_owned());
        }

        self.ui.sayln(&format!("* Current branch '{current}' is considered as {kind}."));

        for hint in hints {
            self.ui.sayln(&hint);
        }

        self.ui.sayln("***");

        Ok(())
    }

    fn try_load_version_quietly(&mut self) {
        let Ok(Some(content)) = self.source.read() else {
            return;
        };

        let Ok(v) = version::parse_version_file(&content) else {
            return;
        };

        self.ver = v;
        self.stable = format!("{}{}.{}", self.s.prefix, v.major, v.minor);
    }
}
