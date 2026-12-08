use crate::{
    changelog::{self, Entry},
    config::Settings,
    error::{Error, Result},
    git::{self, Git},
    ui::{Status, Ui},
    url,
    version::{self, RepoVersion},
};
use regex::Regex;
use std::{env, fs, path::Path, process::Command};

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

fn user_name() -> Result<String> {
    match whoami::username() {
        Ok(name) => Ok(name.to_lowercase()),
        Err(e) => Err(Error::failed(format!("Unable to get user name: {e}"))),
    }
}

/// Places where omgf behaves oddly are kept only in compat mode and are marked
/// `compat:`.
pub struct App {
    s: Settings,
    git: Git,
    ui: Ui,
    ver: RepoVersion,

    /// Stable branch of the current version (`vX.Y`), `$master` in omgf.
    stable: String,

    /// Current branch at the time the version was loaded, `$gf_branch` in omgf.
    branch: String,

    stashed: bool,

    /// Command-line keyword and its spelling as typed.
    par_kw: Option<(Keyword, String)>,

    par_name: Option<String>,

    /// Command name shown in the `--what-now` hints.
    script_name: String,
}

impl App {
    pub fn new(settings: Settings) -> Self {
        let opts = &settings.opts;

        let ui = Ui::new(opts.verbose, opts.yes, opts.color, &opts.prog_name);
        let git = Git::new(opts.compat || opts.trace);

        let script_name = if opts.compat { "omgf".to_owned() } else { opts.prog_name.clone() };

        let stable = format!("{}0.0", settings.prefix);

        Self {
            s: settings,
            git,
            ui,
            ver: RepoVersion::default(),
            stable,
            branch: String::new(),
            stashed: false,
            par_kw: None,
            par_name: None,
            script_name,
        }
    }

    fn compat(&self) -> bool {
        self.s.compat()
    }

    pub fn print_error(&self, err: &Error) {
        let silent = self.compat() && err.is_silent_in_compat();

        if !silent {
            self.ui.err(&err.to_string());
        }

        if let Some(summary) = err.kind().summary() {
            self.ui.err(summary);
        }
    }

    pub fn run(&mut self) -> Result<()> {
        if self.s.opts.dry_run {
            return self.what_now();
        }

        self.validate()?;
        self.process()?;
        self.stash_pop()?;
        self.what_now()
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

        // compat: the script ignores the failure
        if !out.success && !self.compat() {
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
        if !out.success && !self.compat() {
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
        // compat: only a `.git` directory in the current directory counts
        if self.compat() {
            return Path::new(".git").is_dir();
        }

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

    /// With a version file generator command configured, it is run as
    /// `CMD [ARGS...] MAJOR MINOR PATCH` and its output, when not empty, becomes
    /// the file content. Files the command changes are committed together with
    /// the version file, because commits use `-a`.
    fn write_version(&self, ver: &str) -> Result<()> {
        let mut content = format!("{ver}\n");

        let Some(cmd) = &self.s.opts.version_file_gen_cmd else {
            return Self::write_file(&self.s.version_file, &content);
        };

        // the command gets numbers, an unparsable version is written as it is
        let Ok(v) = version::parse_version_file(ver) else {
            return Self::write_file(&self.s.version_file, &content);
        };

        let result = Command::new(cmd)
            .args(&self.s.opts.version_file_gen_args)
            .args([v.major.to_string(), v.minor.to_string(), v.patch.to_string()])
            .output();

        let out = match result {
            Ok(out) => out,
            Err(e) => return Err(Error::CommandSpawn { cmd: cmd.clone(), source: e }),
        };

        eprint!("{}", String::from_utf8_lossy(&out.stderr));

        if !out.status.success() {
            return Err(Error::CommandFailed(cmd.clone()));
        }

        let text = String::from_utf8_lossy(&out.stdout);

        if !text.trim().is_empty() {
            content = format!("{}\n", text.trim());
        }

        Self::write_file(&self.s.version_file, &content)
    }

    fn load_version(&mut self) -> Result<()> {
        let path = self.s.version_file.clone();

        if !Path::new(&path).is_file() {
            return Err(Error::not_conform("Version file not found"));
        }

        let content = Self::read_file(&path)?;

        self.ver = match version::parse_version_file(&content) {
            Ok(v) => v,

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
        if !self.compat() {
            let out = self.git.quiet(&["rev-parse", "--show-toplevel"])?;

            if out.success {
                let root = out.trimmed().to_owned();

                if let Err(e) = env::set_current_dir(&root) {
                    return Err(Error::io(root, e));
                }
            }
        }

        if !self.repo_exists() {
            if !conform {
                return Err(Error::not_conform("Git repository does not exist"));
            }

            self.ui.msg_start("Initializing git repository");
            self.git.run(&["init"])?;

            // compat: the initial branch is whatever git defaults to
            if !self.compat() {
                let head = format!("{REFSHEADS}/{}", self.s.main_branch);
                self.git.run(&["symbolic-ref", "HEAD", &head])?;
            }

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
        let version_file = self.s.version_file.clone();

        if self.file_needs_init(&version_file, false)? {
            self.ui.msg_start(&format!("Initializing '{version_file}' file"));

            let written = self.write_version("0.0.0");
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
        // compat: debug output of the original script
        if self.compat() {
            self.ui.out(&format!(
                "validate_{}_tag: {} | {}\n",
                self.s.main_branch, self.stable, self.ver.patch
            ));
        }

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

            // compat: the script always creates a branch named 'dev'
            let name = if self.compat() { "dev".to_owned() } else { dev.clone() };

            self.create_branch(&name, &main)?;
        }

        let last_change = self.main_last_change()?;

        if last_change.is_empty() {
            return Ok(());
        }

        let out = self.git.output(&["branch", "--contains", &last_change])?;
        let mut merged = false;

        for line in out.text.lines() {
            // compat: any branch containing the name as a substring counts
            if self.compat() {
                if line.contains(&dev) {
                    merged = true;
                }
            } else {
                // lines are `* name` or `  name`
                let name = line.get(2..).unwrap_or("").trim();

                if name == dev {
                    merged = true;
                }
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

    fn user_feature_branch(&self) -> Result<String> {
        self.prefix_branch(&self.s.feature_prefix, &user_name()?)
    }

    fn process(&mut self) -> Result<()> {
        if self.s.opts.init {
            let dev = self.s.dev_branch.clone();
            return self.checkout(&[&dev]);
        }

        match (self.par_kw.clone(), self.par_name.clone()) {
            (None, None) => self.process_branch(),
            (Some((keyword, _)), None) => self.process_keyword(keyword),
            (keyword, Some(name)) => self.process_name(keyword, &name),
        }
    }

    /// No arguments: the action depends on the current branch.
    fn process_branch(&mut self) -> Result<()> {
        let branch = self.branch.clone();

        match self.classify(&branch) {
            BranchKind::Stable => {
                let name = self.user_hotfix_branch()?;
                self.hotfix(&name, None)
            }

            BranchKind::Dev => {
                let name = self.user_feature_branch()?;
                self.feature(&name)
            }

            BranchKind::Feature => self.merge_feature(),
            BranchKind::Release => self.merge_release(),
            BranchKind::Hotfix => self.merge_hotfix(),

            BranchKind::Unknown => {
                Err(Error::failed(format!("Current branch '{branch}' is not recognized")))
            }
        }
    }

    fn process_keyword(&mut self, keyword: Keyword) -> Result<()> {
        match keyword {
            Keyword::Hotfix => {
                let name = self.user_hotfix_branch()?;
                self.hotfix(&name, None)
            }

            Keyword::Feature => {
                let name = self.user_feature_branch()?;
                self.feature(&name)
            }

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
    fn process_name(&mut self, keyword: Option<(Keyword, String)>, name: &str) -> Result<()> {
        let keyword = match keyword {
            Some((keyword, _)) => keyword,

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
            // compat: the script fails with a generic error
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

        if !confirmed {
            let msg = format!("* Create branch '{release}' from current HEAD?");

            if !self.ui.confirm(&msg)? {
                return Ok(());
            }
        }

        let created = self.checkout_new_branch(&release);

        // compat: the script ignores the failure
        if !self.compat() {
            created?;
        }

        if self.s.opts.major {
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

    fn feature(&mut self, name: &str) -> Result<()> {
        if self.branch_exists(name)? {
            self.confirm_checkout(name, None)?;
            return Ok(());
        }

        let msg = format!("* Create branch '{name}' from branch '{}'?", self.s.dev_branch);

        if !self.ui.confirm(&msg)? {
            return Ok(());
        }

        self.checkout_new_branch(name)
    }

    /// Whether HEAD is the current stable tag.
    fn hotfixable(&self) -> bool {
        // compat: the script's check never succeeds
        if self.compat() {
            return false;
        }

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

        if !self.ui.confirm(&format!("* Create hotfix '{hotfix_name}' from '{to}'?"))? {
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

        if !self.ui.confirm(&msg)? {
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

        if !self.ui.confirm(&msg)? {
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

    fn update_changelog_header(&mut self) -> Result<()> {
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

        Self::write_file(path, &changelog::write_line(&content, keyword, message, &compare))
    }

    /// Asks the user for changelog entries and commits them.
    fn update_changelog(&mut self, default: usize) -> Result<()> {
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

        while let Some(line) = self.ui.read_line()? {
            // shell `read` strips surrounding whitespace
            let line = line.trim_matches([' ', '\t']);

            if line.is_empty() {
                break;
            }

            match changelog::parse_entry(line, default) {
                Entry::InvalidKeyword(k) => self.ui.sayln(&format!("'{k}' is not a valid keyword")),
                Entry::Line(keyword, msg) => self.write_changelog_line(keyword, &msg)?,
            }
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

    fn merge_feature(&mut self) -> Result<()> {
        let branch = self.branch.clone();
        let dev = self.s.dev_branch.clone();

        if !self.has_additional_commits(&dev, &branch)? {
            return Err(Error::failed(format!(
                "Nothing to merge - feature branch '{branch}' is empty"
            )));
        }

        let msg = format!("* Merge feature '{branch}' into '{dev}'{}?", self.pr_suffix());

        if !self.ui.confirm(&msg)? {
            return Ok(());
        }

        self.merge_branches(&dev, &branch, false)?;
        self.update_changelog(changelog::FEATURE_KEYWORD)?;

        if self.s.opts.request {
            return self.request(&dev);
        }

        self.merge_branches(&branch, &dev, false)?;
        self.checkout(&[&dev])?;
        self.delete_branch()
    }

    /// Takes over the version of `from` and merges `from` into the current branch.
    fn prepare_to_merge(&mut self, from: &str) -> Result<()> {
        let version_file = self.s.version_file.clone();
        let spec = format!("{from}:{version_file}");
        let ver = self.git.output(&["show", &spec])?.trimmed().to_owned();

        self.ui.msg_start(&format!("Updating version number from '{from}'"));

        if ver == self.ver.to_string() {
            self.ui.msg_end(Status::Skip);
        } else {
            self.write_version(&ver)?;
            self.commit_all(&format!("Update {version_file} from '{from}'"))?;
            self.ui.msg_end(Status::Done);
        }

        self.load_version()?;

        let branch = self.branch.clone();

        self.merge_branches(from, &branch, false)
    }

    fn commit_version(&mut self) -> Result<()> {
        let v = self.ver.to_string();

        self.ui.msg_start(&format!("Increment version number to '{v}'"));
        self.write_version(&v)?;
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

        if !self.ui.confirm(&msg)? {
            return Ok(());
        }

        if self.has_additional_commits(&into, &branch)? {
            self.prepare_to_merge(&into)?;

            self.ver.patch += 1;

            self.commit_version()?;
            self.update_changelog(changelog::HOTFIX_KEYWORD)?;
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
                let version_file = self.s.version_file.clone();

                self.git.run(&["reset", &version_file])?;
                self.checkout(&[&version_file])?;

                Err(Error::Conflict(out))
            }

            Err(e) => Err(e),
        }
    }

    fn pull_branch(&mut self, branch: &str) -> Result<()> {
        if !self.remote_branch_exists(branch)? {
            // compat: the script fails, so `pull` fails without a release branch
            if self.compat() {
                return Err(Error::GitFailed {
                    args: format!("ls-remote --heads {}", self.s.origin),
                });
            }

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

        // compat: hardcoded `origin` and `v`, every match on the line counts
        if self.compat() {
            let re = Regex::new(r"v[0-9]+\.[0-9]+").expect("valid regex");

            for line in out.text.lines() {
                if !line.contains("origin/") {
                    continue;
                }

                for m in re.find_iter(line) {
                    branches.push(m.as_str().to_owned());
                }
            }

            return Ok(branches);
        }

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

        // compat: tags are pushed to the default remote
        if self.compat() {
            self.push(&["--tags"])?;
        } else {
            self.push(&[&origin, "--tags"])?;
        }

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
            self.ui.sayln("* - Run 'gf --init' to initialize OMGF");
            self.ui.sayln("***");
            return Ok(());
        }

        // with --dry-run the version is not loaded yet
        if !self.compat() && self.branch.is_empty() {
            self.try_load_version_quietly();
        }

        let current = self.current_branch()?;
        let s = self.script_name.clone();
        let dev = self.s.dev_branch.clone();

        // compat: only `hotfix-X.Y.Z` is recognized as a hotfix branch
        let is_hotfix_branch = if self.compat() {
            match Regex::new(r"(?i)^hotfix-[0-9]+\.[0-9]+\.[0-9]+$") {
                Ok(re) => re.is_match(&current),
                Err(_) => false,
            }
        } else {
            self.classify(&current) == BranchKind::Hotfix
        };

        let release_name =
            if self.compat() { "release".to_owned() } else { self.s.release_branch.clone() };

        let on_stable = eq_nc(&current, "HEAD")
            || eq_nc(&current, &self.s.main_branch)
            || self.is_stable_name(&current);

        let mut text = format!("* Current branch '{current}' is considered as ");

        if on_stable {
            if self.hotfixable() {
                text += "hotfixable stable branch.\n";
                text += &format!("* - Run '{s}' to create hotfix or leave :)\n");
            } else if current == "HEAD" {
                text += "unknown.\n";

                if self.status_empty(true)? {
                    text += "* - Checkout to existing branch\n";
                }
            } else {
                text += "stable branch (being) hotfixed.\n";
                text += &format!("* - Run '{s}' to finish current hotfix or create new one.\n");
            }
        } else if eq_nc(&current, &dev) {
            text += "developing branch.\n";
            text += "* - Do some bugfixes...\n";
            text += &format!("* - Run '{s} MYFEATURE' to create new feature.\n");
            text += &format!("* - Run '{s} release' to create release branch.\n");
        } else if eq_nc(&current, &release_name) {
            text += "release branch.\n";
            text += "* - Do some bugfixes...\n";
            text += &format!("* - Run '{s}' to merge only into '{dev}'.\n");
            text += &format!("* - Run '{s} release' to create stable branch.\n");
        } else if is_hotfix_branch {
            text += "hotfix branch.\n";
            text += "* - Do some hotfixes...\n";
            text += &format!("* - Run '{s}' to merge hotfix into stable branch.\n");
        } else {
            text += "feature branch.\n";
            text += "* - Develop current feature...\n";
            text += &format!("* - Run '{s}' to merge it into '{dev}'.\n");
        }

        if !self.status_empty(true)? {
            text += "*\n";
            text += "* - Local changes detected; see 'git status' for more info\n";
        }

        text += "***\n";

        self.ui.say(&text);

        Ok(())
    }

    fn try_load_version_quietly(&mut self) {
        let Ok(content) = fs::read_to_string(&self.s.version_file) else {
            return;
        };

        let Ok(v) = version::parse_version_file(&content) else {
            return;
        };

        self.ver = v;
        self.stable = format!("{}{}.{}", self.s.prefix, v.major, v.minor);
    }
}
