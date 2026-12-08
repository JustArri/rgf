use anyhow::Context;
use clap::{ArgAction, Parser, ValueEnum};
use rgf::{App, ColorMode, Error, Options, Settings};
use std::process::ExitCode;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Color {
    Always,
    Never,
    Auto,
}

/// Git flow helper implementing the OMGF (Oh My Git Flow) workflow.
///
/// Without arguments the action depends on the current branch: on the main
/// (or a stable) branch a hotfix branch is created, on dev a feature branch,
/// and on a feature/release/hotfix branch the branch is merged.
#[derive(Parser, Debug)]
#[command(
    name = "rgf",
    disable_help_flag = true,
    disable_version_flag = true,
    infer_long_args = true
)]
struct Cli {
    /// Repair (initialize) project to be conform with the OMGF model and proceed
    #[arg(short = 'c', long)]
    conform: bool,

    /// Use markers to highlight command status [default: auto]
    #[arg(
        long,
        alias = "colour",
        value_name = "WHEN",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "always"
    )]
    color: Option<Color>,

    /// Move (stash and pop) uncommitted changes
    #[arg(short = 'f', long)]
    force: bool,

    /// Print help
    #[arg(short = 'h', short_alias = '?', long, action = ArgAction::Help)]
    help: Option<bool>,

    /// Same as --conform, but do not proceed
    #[arg(short = 'i', long)]
    init: bool,

    /// With 'release' keyword, create release branch with next major version (x.0.0)
    #[arg(short = 'm', long)]
    major: bool,

    /// Do not run commands; only parse user options
    #[arg(short = 'n', long)]
    dry_run: bool,

    /// Instead of merging, push current branch and print pull request URL
    #[arg(short = 'r', long)]
    request: bool,

    /// Verbose mode
    #[arg(short = 'v', long)]
    verbose: bool,

    /// Print version number
    #[arg(short = 'V', long)]
    version: bool,

    /// Display what to do on current branch
    #[arg(short = 'w', long)]
    what_now: bool,

    /// Assume yes for all questions
    #[arg(short = 'y', long)]
    yes: bool,

    /// Behave exactly like the omgf script: main branch 'master', OMGF_* variables
    /// and omgf config files (/etc/omgf, ~/.config/omgf)
    #[arg(long, env = "RGF_OMGF_COMPATIBLE")]
    omgf_compatible: bool,

    /// Print executed git commands to stderr (always on with --omgf-compatible)
    #[arg(long, env = "RGF_TRACE")]
    trace: bool,

    /// Main branch name [default: main, or master with --omgf-compatible]
    #[arg(long = "main", visible_alias = "main-branch", value_name = "NAME", env = "RGF_MAIN")]
    main_branch: Option<String>,

    /// Development branch name [default: dev]
    #[arg(long = "dev", value_name = "NAME", env = "RGF_DEV")]
    dev_branch: Option<String>,

    /// Release branch name
    #[arg(long = "release", value_name = "NAME", env = "RGF_RELEASE")]
    release_branch: Option<String>,

    /// Feature branch name prefix (without '-') [default: feature]
    #[arg(long, value_name = "PREFIX", env = "RGF_FEATURE_PREFIX")]
    feature_prefix: Option<String>,

    /// Hotfix branch name prefix (without '-') [default: hotfix]
    #[arg(long, value_name = "PREFIX", env = "RGF_HOTFIX_PREFIX")]
    hotfix_prefix: Option<String>,

    /// Remote name [default: origin]
    #[arg(long, value_name = "NAME", env = "RGF_REMOTE")]
    remote: Option<String>,

    /// Upstream remote for pull requests [default: the remote]
    #[arg(long, value_name = "NAME", env = "RGF_UPSTREAM")]
    upstream: Option<String>,

    /// Changelog file [default: CHANGELOG.md]
    #[arg(long, value_name = "FILE", env = "RGF_CHANGELOG")]
    changelog: Option<String>,

    /// Version file [default: VERSION]
    #[arg(long, value_name = "FILE", env = "RGF_VERSION_FILE")]
    version_file: Option<String>,

    /// Do not use 'v' prefix in stable branch and tag names
    #[arg(long, env = "RGF_NO_PREFIX")]
    no_prefix: bool,

    /// Command generating the version file content, run as CMD [ARGS...] MAJOR MINOR PATCH
    /// whenever the version changes; files it modifies are committed with it
    #[arg(long, value_name = "CMD", id = "vfgcmd", env = "RGF_VERSION_FILE_GEN_CMD")]
    version_file_gen_cmd: Option<String>,

    /// Additional argument for the version file gen command (repeatable)
    #[arg(long = "arg", value_name = "ARG", action = ArgAction::Append)]
    version_file_gen_args: Vec<String>,

    /// KEYWORD (feature, hotfix, pull, push, release) and/or branch NAME
    #[arg(value_name = "KEYWORD|NAME", num_args = 0..)]
    args: Vec<String>,
}

fn options(cli: Cli) -> Options {
    let compat = cli.omgf_compatible;

    let prog_name = if compat { "omgf" } else { "rgf" };

    let color = match cli.color {
        Some(Color::Always) => ColorMode::Always,
        Some(Color::Never) => ColorMode::Never,
        Some(Color::Auto) | None => ColorMode::Auto,
    };

    Options {
        compat,
        prog_name: prog_name.to_owned(),
        conform: cli.conform || cli.init,
        color,
        force: cli.force,
        init: cli.init,
        major: cli.major,
        dry_run: cli.dry_run,
        request: cli.request,
        verbose: cli.verbose,
        what_now: cli.what_now,
        yes: cli.yes,
        trace: cli.trace,
        main_branch: cli.main_branch,
        dev_branch: cli.dev_branch,
        release_branch: cli.release_branch,
        feature_prefix: cli.feature_prefix,
        hotfix_prefix: cli.hotfix_prefix,
        remote: cli.remote,
        upstream: cli.upstream,
        changelog_file: cli.changelog,
        version_file: cli.version_file,
        no_prefix: cli.no_prefix,
        version_file_gen_cmd: cli.version_file_gen_cmd,
        version_file_gen_args: cli.version_file_gen_args,
        args: cli.args,
    }
}

/// `$OMGF_VERNUM` overrides it, as in omgf.
const OMGF_VERSION: &str = "2.5.4";

fn print_version(compat: bool) {
    if compat {
        let version = match std::env::var("OMGF_VERNUM") {
            Ok(v) => v,
            Err(_) => OMGF_VERSION.to_owned(),
        };

        println!("omgf {version}");
    } else {
        println!("rgf {}", env!("CARGO_PKG_VERSION"));
    }
}

fn run() -> anyhow::Result<ExitCode> {
    let cli = Cli::parse();

    if cli.version {
        print_version(cli.omgf_compatible);
        return Ok(ExitCode::SUCCESS);
    }

    let settings = Settings::resolve(options(cli)).context("invalid configuration")?;
    let mut app = App::new(settings);

    match app.run() {
        Ok(()) => Ok(ExitCode::SUCCESS),

        Err(err) => {
            app.print_error(&err);

            // omgf shows the state of the repository after a conflict
            if let Error::Conflict(_) = err {
                let _ = app.what_now();
            }

            Ok(ExitCode::from(err.exit_code()))
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,

        Err(err) => {
            eprintln!("rgf[error]: {err:#}");

            match err.downcast_ref::<Error>() {
                Some(e) => ExitCode::from(e.exit_code()),
                None => ExitCode::FAILURE,
            }
        }
    }
}
