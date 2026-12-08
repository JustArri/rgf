use crate::{
    config::{self, CONFIG_FILE, REPO_CONFIG_FILE, Settings},
    config_file,
    error::{Error, Result},
    git::Git,
    tui::{Choice, Input, Select},
    ui::Ui,
};
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Branch,

    /// Branches are classified by the part of their name before the first '-'.
    Prefix,

    Text,

    /// `no-prefix`
    TagPrefix,

    Script,
}

struct Field {
    key: &'static str,
    label: &'static str,
    default: &'static str,
    kind: Kind,
}

const FIELDS: [Field; 11] = [
    Field { key: "main", label: "Main branch", default: "main", kind: Kind::Branch },
    Field { key: "dev", label: "Development branch", default: "dev", kind: Kind::Branch },
    Field { key: "release", label: "Release branch", default: "release", kind: Kind::Branch },
    Field {
        key: "feature-prefix",
        label: "Feature branch prefix",
        default: "feature",
        kind: Kind::Prefix,
    },
    Field {
        key: "hotfix-prefix",
        label: "Hotfix branch prefix",
        default: "hotfix",
        kind: Kind::Prefix,
    },
    Field { key: "remote", label: "Remote", default: "origin", kind: Kind::Text },
    Field {
        key: "upstream",
        label: "Upstream remote (pull requests)",
        default: "same as remote",
        kind: Kind::Text,
    },
    Field { key: "changelog", label: "Changelog file", default: "CHANGELOG.md", kind: Kind::Text },
    Field { key: "version-file", label: "Version file", default: "VERSION", kind: Kind::Text },
    Field {
        key: "version-script",
        label: "Version script",
        default: "none, the version file is used",
        kind: Kind::Script,
    },
    Field {
        key: "no-prefix",
        label: "Tag and stable branch names",
        default: "v1.2, v1.2.3",
        kind: Kind::TagPrefix,
    },
];

/// Fields the init wizard asks for.
const INIT_FIELDS: [&str; 8] = [
    "main",
    "dev",
    "release",
    "feature-prefix",
    "hotfix-prefix",
    "remote",
    "no-prefix",
    "version-script",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Text(String),
    Flag(bool),
}

fn field(key: &str) -> &'static Field {
    match FIELDS.iter().find(|f| f.key == key) {
        Some(field) => field,
        None => unreachable!("unknown config field '{key}'"),
    }
}

fn get(doc: &DocumentMut, key: &str) -> Option<Value> {
    let item = doc.get(key)?;

    if let Some(flag) = item.as_bool() {
        return Some(Value::Flag(flag));
    }

    item.as_str().map(|text| Value::Text(text.to_owned()))
}

/// What the user did with a value.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    /// Went back with Esc.
    Keep,

    Unset,
    Set(Value),
}

fn apply(doc: &mut DocumentMut, key: &str, change: Change) {
    match change {
        Change::Keep => {}
        Change::Set(Value::Text(text)) => doc[key] = value(text),
        Change::Set(Value::Flag(flag)) => doc[key] = value(flag),

        Change::Unset => {
            doc.remove(key);
        }
    }
}

fn tag_example(no_prefix: bool) -> &'static str {
    if no_prefix { "1.2, 1.2.3" } else { "v1.2, v1.2.3" }
}

fn describe(doc: &DocumentMut, field: &Field) -> String {
    match get(doc, field.key) {
        Some(Value::Text(text)) => text,
        Some(Value::Flag(no_prefix)) => tag_example(no_prefix).to_owned(),
        None => format!("default: {}", field.default),
    }
}

fn check(kind: Kind, text: &str) -> std::result::Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }

    match kind {
        Kind::Prefix if text.contains('-') => Err("A prefix must not contain '-'".to_owned()),

        Kind::Branch | Kind::Prefix => {
            let valid = match Git::new(false).quiet(&["check-ref-format", "--branch", text]) {
                Ok(out) => out.success,
                Err(_) => false,
            };

            if valid { Ok(()) } else { Err(format!("'{text}' is not a valid branch name")) }
        }

        _ => Ok(()),
    }
}

/// A script path is relative to `base`, the directory of the file.
fn ask_value(ui: &Ui, field: &Field, current: Option<Value>, base: &Path) -> Result<Change> {
    match field.kind {
        Kind::TagPrefix => {
            let choices = vec![
                Choice::new(tag_example(false), Change::Set(Value::Flag(false))),
                Choice::new(tag_example(true), Change::Set(Value::Flag(true)))
                    .detail("no 'v' prefix"),
                Choice::new("Not set", Change::Unset).detail(format!("default: {}", field.default)),
            ];

            let default = match current {
                Some(Value::Flag(true)) => 1,
                Some(_) => 0,
                None => 2,
            };

            let select = Select::new(field.label, choices).default_index(default);

            Ok(ui.ask_optional(select)?.unwrap_or(Change::Keep))
        }

        Kind::Script => ask_script(ui, field, current, base),
        Kind::Branch => ask_branch(ui, field, current),
        Kind::Prefix | Kind::Text => ask_text(ui, field, current),
    }
}

fn ask_text(ui: &Ui, field: &Field, current: Option<Value>) -> Result<Change> {
    let initial = match &current {
        Some(Value::Text(text)) => text.clone(),
        _ => String::new(),
    };

    let kind = field.kind;
    let hint = format!("empty for the default ({})", field.default);

    let input =
        Input::new(field.label, &initial).hint(&hint).validate(move |text| check(kind, text));

    match ui.ask_optional(input)? {
        None => Ok(Change::Keep),
        Some(text) if text.is_empty() => Ok(Change::Unset),
        Some(text) => Ok(Change::Set(Value::Text(text))),
    }
}

/// Includes the checked-out branch of a repository without commits, which git
/// does not list yet. Outside a repository there are none.
fn local_branches() -> Vec<String> {
    let git = Git::new(false);

    let mut branches: Vec<String> =
        match git.quiet(&["for-each-ref", "--format=%(refname:short)", "refs/heads"]) {
            Ok(out) if out.success => out.text.lines().map(str::to_owned).collect(),
            _ => Vec::new(),
        };

    if let Ok(out) = git.quiet(&["symbolic-ref", "--short", "--quiet", "HEAD"])
        && out.success
    {
        let head = out.trimmed().to_owned();

        if !head.is_empty() && !branches.contains(&head) {
            branches.push(head);
        }
    }

    branches
}

/// Names commonly used for the branch, preferred when the current value is not
/// an existing branch (e.g. `master` in a repository without `main`).
fn usual_names(key: &str) -> &'static [&'static str] {
    match key {
        "main" => &["main", "master", "trunk"],
        "dev" => &["dev", "develop", "development"],
        "release" => &["release"],
        _ => &[],
    }
}

#[derive(Clone)]
enum BranchPick {
    Branch(String),
    Other,
    Default,
}

/// Lists the repository's branches; a new name can still be typed.
fn ask_branch(ui: &Ui, field: &Field, current: Option<Value>) -> Result<Change> {
    let branches = local_branches();

    if branches.is_empty() {
        return ask_text(ui, field, current);
    }

    let current = match current {
        Some(Value::Text(text)) => Some(text),
        _ => None,
    };

    let existing = |name: &str| branches.iter().position(|b| b == name);

    let preferred = match &current {
        Some(name) if branches.contains(name) => existing(name),
        _ => usual_names(field.key).iter().find_map(|name| existing(name)),
    };

    loop {
        let mut choices: Vec<Choice<BranchPick>> = branches
            .iter()
            .map(|b| Choice::new(b.clone(), BranchPick::Branch(b.clone())))
            .collect();

        if let Some(name) = &current
            && !branches.contains(name)
        {
            let choice = Choice::new(name.clone(), BranchPick::Branch(name.clone()));
            choices.push(choice.detail("does not exist yet"));
        }

        choices.push(Choice::new("Other name…", BranchPick::Other));
        choices.push(Choice::new("Default", BranchPick::Default).detail(field.default));

        let default = match (preferred, &current) {
            (Some(index), _) => index,

            // the current value, listed after the branches
            (None, Some(_)) => branches.len(),

            (None, None) => choices.len() - 1,
        };

        let select = Select::new(field.label, choices).default_index(default);

        let name = match ui.ask_optional(select)? {
            None => return Ok(Change::Keep),
            Some(BranchPick::Branch(name)) => return Ok(Change::Set(Value::Text(name))),
            Some(BranchPick::Default) => return Ok(Change::Unset),
            Some(BranchPick::Other) => ask_new_branch(ui, field)?,
        };

        // Esc in the name field goes back to the list
        if let Some(name) = name {
            return Ok(Change::Set(Value::Text(name)));
        }
    }
}

fn ask_new_branch(ui: &Ui, field: &Field) -> Result<Option<String>> {
    let question = format!("New name for the {}", field.label.to_lowercase());

    let input =
        Input::new(&question, "").hint("created when needed").esc_goes_back().validate(|name| {
            if name.is_empty() {
                return Err("Type a name, or press Esc to go back".to_owned());
            }

            check(Kind::Branch, name)
        });

    ui.ask_optional(input)
}

#[derive(Clone)]
enum ScriptChoice {
    None,
    Installed(String),
    Path,
}

fn ask_script(ui: &Ui, field: &Field, current: Option<Value>, base: &Path) -> Result<Change> {
    let current = match current {
        Some(Value::Text(text)) => Some(text),
        _ => None,
    };

    let scripts = config::installed_scripts();

    loop {
        let mut choices =
            vec![Choice::new("Version file", ScriptChoice::None).detail("no script, a plain file")];

        for (name, path) in &scripts {
            let choice = Choice::new(name.clone(), ScriptChoice::Installed(name.clone()));
            choices.push(choice.detail(path.display().to_string()));
        }

        choices.push(Choice::new("Other script…", ScriptChoice::Path).detail("a path"));

        let default = match &current {
            None => 0,

            Some(name) => {
                let found = choices.iter().position(|c| match &c.value {
                    ScriptChoice::Installed(installed) => installed == name,
                    _ => false,
                });

                found.unwrap_or(choices.len() - 1)
            }
        };

        let select = Select::new(field.label, choices).default_index(default);

        let path = match ui.ask_optional(select)? {
            None => return Ok(Change::Keep),
            Some(ScriptChoice::None) => return Ok(Change::Unset),
            Some(ScriptChoice::Installed(name)) => return Ok(Change::Set(Value::Text(name))),
            Some(ScriptChoice::Path) => ask_script_path(ui, current.as_deref(), base)?,
        };

        // Esc in the path field goes back to the list
        if let Some(path) = path {
            return Ok(Change::Set(Value::Text(path)));
        }
    }
}

fn ask_script_path(ui: &Ui, current: Option<&str>, base: &Path) -> Result<Option<String>> {
    let initial = match current {
        Some(path) if config::is_path(path) => path,
        _ => "",
    };

    let base = base.to_owned();
    let hint = format!("relative to {}", base.display());

    let input = Input::new("Path of the version script", initial)
        .hint(&hint)
        .esc_goes_back()
        .validate(move |path| check_script_path(&base, path));

    ui.ask_optional(input)
}

fn check_script_path(base: &Path, path: &str) -> std::result::Result<(), String> {
    if !config::is_path(path) {
        return Err("A path must contain '/', e.g. ./version.sh".to_owned());
    }

    if base.join(path).is_file() { Ok(()) } else { Err(format!("'{path}' does not exist")) }
}

#[derive(Clone)]
enum Entry {
    Field(usize),
    Instances,
    Save,
    Quit,
}

fn ask_file(ui: &Ui) -> Result<Option<PathBuf>> {
    let dirs = config::config_dirs();

    let user = dirs[0].join(CONFIG_FILE);
    let system = dirs[1].join(CONFIG_FILE);

    let mut choices =
        vec![Choice::new("Your settings", user.clone()).detail(user.display().to_string())];

    if let Some(root) = config::repo_root() {
        let repo = root.join(REPO_CONFIG_FILE);
        let detail = format!("{}, shared with the repository", repo.display());

        choices.push(Choice::new("This repository", repo).detail(detail));
    }

    let detail = format!("{}, for all users", system.display());
    choices.push(Choice::new("System", system).detail(detail));

    ui.ask_optional(Select::new("Which settings do you want to edit?", choices))
}

/// `rgf config`: edits one config file, keeping its comments and formatting.
pub fn edit(ui: &mut Ui) -> Result<()> {
    let Some(path) = ask_file(ui)? else {
        return Ok(());
    };

    let base = match path.parent() {
        Some(dir) => dir.to_owned(),
        None => PathBuf::from("."),
    };

    let mut doc = config_file::read(&path)?;
    let mut changed = false;
    let mut last = 0;

    loop {
        let mut choices: Vec<Choice<Entry>> = FIELDS
            .iter()
            .enumerate()
            .map(|(i, f)| Choice::new(f.label, Entry::Field(i)).detail(describe(&doc, f)))
            .collect();

        let instances = match config_file::instances_mut(&mut doc) {
            Ok(tables) => tables.len(),
            Err(_) => 0,
        };

        choices.push(
            Choice::new("Hosting services", Entry::Instances)
                .detail(format!("{instances} configured, for compare links")),
        );

        choices.push(Choice::new("Save and quit", Entry::Save));
        choices.push(Choice::new("Quit without saving", Entry::Quit));

        let question = format!("Settings in {}", path.display());
        let select = Select::new(&question, choices).default_index(last);

        let entry = match ui.ask_optional(select)? {
            Some(entry) => entry,
            None => Entry::Quit,
        };

        match entry {
            Entry::Field(i) => {
                last = i;

                let field = &FIELDS[i];

                let change = ask_value(ui, field, get(&doc, field.key), &base)?;

                if change != Change::Keep {
                    apply(&mut doc, field.key, change);
                    changed = true;
                }
            }

            Entry::Instances => {
                last = FIELDS.len();
                changed |= edit_instances(ui, &mut doc)?;
            }

            Entry::Save => {
                if changed {
                    config_file::write(&path, &doc)?;
                    ui.sayln(&format!("  saved {}", path.display()));
                }

                return Ok(());
            }

            Entry::Quit => {
                if !changed || ui.confirm_strict("Discard your changes?")? {
                    return Ok(());
                }
            }
        }
    }
}

#[derive(Clone)]
enum InstanceEntry {
    Remove(usize),
    Add,
    Back,
}

const PROVIDERS: [(&str, &str); 4] =
    [("GitHub", "github"), ("GitLab", "gitlab"), ("Bitbucket", "bitbucket"), ("None", "none")];

/// Returns whether anything changed.
fn edit_instances(ui: &mut Ui, doc: &mut DocumentMut) -> Result<bool> {
    let mut changed = false;

    loop {
        let tables = config_file::instances_mut(doc)?;
        let mut choices = Vec::new();

        for (i, table) in tables.iter().enumerate() {
            let url = table.get("url").and_then(|v| v.as_str()).unwrap_or("?");
            let provider = table.get("provider").and_then(|v| v.as_str()).unwrap_or("?");

            choices.push(
                Choice::new(url, InstanceEntry::Remove(i)).detail(format!("{provider} · remove")),
            );
        }

        choices.push(Choice::new("Add a hosting service", InstanceEntry::Add));
        choices.push(Choice::new("Back", InstanceEntry::Back));

        let question = "Hosting services, matched as part of the remote URL";

        match ui.ask_optional(Select::new(question, choices))? {
            None | Some(InstanceEntry::Back) => return Ok(changed),

            Some(InstanceEntry::Remove(i)) => {
                if ui.confirm_strict("Remove this hosting service?")? {
                    config_file::instances_mut(doc)?.remove(i);
                    changed = true;
                }
            }

            Some(InstanceEntry::Add) => {
                let input = Input::new("Host, e.g. git.example.com", "").validate(|host| {
                    if host.trim().is_empty() { Err("Type a host".to_owned()) } else { Ok(()) }
                });

                let Some(host) = ui.ask_optional(input)? else {
                    continue;
                };

                let choices =
                    PROVIDERS.iter().map(|(label, name)| Choice::new(*label, *name)).collect();
                let question = format!("Which service runs on {host}?");

                let Some(provider) = ui.ask_optional(Select::new(&question, choices))? else {
                    continue;
                };

                let table = config_file::instance_table(host.trim(), provider);
                config_file::instances_mut(doc)?.push(table);

                changed = true;
            }
        }
    }
}

fn current_value(settings: &Settings, key: &str) -> Option<Value> {
    let text = |s: &str| Some(Value::Text(s.to_owned()));

    match key {
        "main" => text(&settings.main_branch),
        "dev" => text(&settings.dev_branch),
        "release" => text(&settings.release_branch),
        "feature-prefix" => text(&settings.feature_prefix),
        "hotfix-prefix" => text(&settings.hotfix_prefix),
        "remote" => text(&settings.origin),
        "no-prefix" => Some(Value::Flag(settings.prefix.is_empty())),
        _ => None,
    }
}

/// Whether the result is what rgf uses without the key.
fn is_default(field: &Field, change: &Change) -> bool {
    match change {
        Change::Keep => false,
        Change::Unset => true,
        Change::Set(Value::Text(text)) => text == field.default,
        Change::Set(Value::Flag(no_prefix)) => !no_prefix,
    }
}

/// `rgf --init`: asks for the repository's settings, starting from the current
/// ones, and returns the new content of `.rgf.toml` (based on `existing`). Keys
/// with default values are left out.
pub fn ask_init(
    ui: &Ui,
    settings: &Settings,
    root: &Path,
    existing: DocumentMut,
) -> Result<DocumentMut> {
    let mut doc = existing;

    for key in INIT_FIELDS {
        let field = field(key);

        let current = get(&doc, key).or_else(|| current_value(settings, key));
        let change = ask_value(ui, field, current, root)?;

        // Esc leaves the wizard
        if change == Change::Keep {
            return Err(Error::Cancelled);
        }

        // default values are left out, an emptied text field included
        if is_default(field, &change) {
            apply(&mut doc, key, Change::Unset);
        } else {
            apply(&mut doc, key, change);
        }
    }

    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_config_keys() {
        let mut doc = DocumentMut::new();

        for field in &FIELDS {
            match field.kind {
                Kind::TagPrefix => apply(&mut doc, field.key, Change::Set(Value::Flag(true))),
                _ => apply(&mut doc, field.key, Change::Set(Value::Text("x".to_owned()))),
            }
        }

        assert_eq!(config::check(&doc.to_string()), Ok(()));
    }

    #[test]
    fn keeps_comments() {
        let mut doc: DocumentMut = "# mine\ndev = \"d\"\nmain = \"master\"\n".parse().unwrap();

        apply(&mut doc, "main", Change::Unset);
        apply(&mut doc, "release", Change::Set(Value::Text("rc".to_owned())));

        assert_eq!(doc.to_string(), "# mine\ndev = \"d\"\nrelease = \"rc\"\n");
    }
}
