# rgf for omgf users

rgf reimplements [omgf](https://github.com/kukenc/omgf). It uses omgf's
branching model, commands, switches and changelog format, but it is **not** a
silent drop-in replacement: it fixes omgf's bugs, asks its questions through a
terminal UI and, unless told otherwise, uses its own settings.

## Using rgf in an omgf repository

> **Important:** rgf uses `main` as the main branch where omgf uses `master`,
> and it does not read omgf's configuration. In an existing omgf repository,
> plain `rgf` stops with "Missing branch 'main'", and **`rgf -c` or `rgf -i`
> would create a `main` branch**.

There are two ways.

**Compatibility mode** keeps omgf's settings:

```sh
rgf --omgf-compatible            # or: export RGF_OMGF_COMPATIBLE=1
alias omgf='rgf --omgf-compatible'
```

In this mode rgf reads omgf's configuration (`/etc/omgf`, `~/.config/omgf`,
`OMGF_*` variables), uses `master` as the main branch and ignores rgf's own
settings. The repository ends up as omgf would leave it, **except where rgf
fixes omgf's bugs** and where you answer rgf's additional questions
differently from their defaults (both listed below).

**rgf's own settings** are saved in `.rgf.toml` in the repository, so everyone
working on the repository gets them:

1. On the dev branch, run `rgf -i` in a terminal. It asks for the repository's
   settings and offers the existing branches; choose `master` as the main
   branch. The other answers default to omgf's values.
2. rgf commits `.rgf.toml` to dev (`Add .rgf.toml`). Nothing else changes in an
   already initialized repository.
3. If you had `OMGF_*` settings that `rgf -i` does not ask about (changelog
   file and header, version file, upstream), add them with `rgf config` (choose
   *This repository*) and commit the change on dev, see
   [Settings](settings.md#omgf-settings).

Branches that do not have `.rgf.toml` yet (`master` until the next release,
feature branches started before) use the copy committed on dev.

If all your repositories use `master`, you can instead set `main = "master"`
once in your user settings (`rgf config`, choose *Your settings*); then plain `rgf`
works in them without any `.rgf.toml`.

omgf2 users (omgf with `main` instead of `master`) only need to move their
`OMGF_*` settings, if they have any.

## Differences from omgf

### In every mode, including `--omgf-compatible`

**omgf bugs are fixed, so results can differ:**

- **A failed branch creation stops rgf.** omgf ignored the failure and carried on.
- **A failed checkout of the new release branch stops rgf.** omgf carried on and
  committed the version bump to the branch it was on.
- **The dev branch is created with its configured name** (`OMGF_DEV`). omgf
  always created `dev`.
- **"Is dev merged into main" compares exact branch names.** omgf accepted any
  branch whose name contained the dev branch's name.
- **Tags are pushed to the configured remote** (`OMGF_ORIGIN`). omgf pushed them
  to git's default remote.
- **Remote stable branches are found for any remote name and with no-prefix.**
  omgf only found them on `origin` with the `v` prefix.
- **`pull` works when there is no remote release branch.** omgf failed.
- **rgf works from a subdirectory of the repository.** omgf only worked from the
  root; with `-c`/`-i` in a subdirectory it created a nested repository.
- **`--init` in a new repository starts on the configured main branch.** omgf
  started on git's default initial branch, so with `init.defaultBranch = main`
  its first run created no `master` branch.
- **The changelog keeps a blank line before its link definitions, and new
  sections are added above them.** omgf wrote the `[Unreleased]: …` link right
  after the last entry (Markdown then shows it as text) and, before the first
  release, appended new sections below the links.
- **`-w` recognizes a stable branch that can be hotfixed.** omgf's check never
  succeeded.

**Questions are asked differently in a terminal** (when both stdin and stdout
are terminals; otherwise rgf reads answers from stdin like omgf), see
[Terminal UI](tui.md):

- **Plain `rgf` first shows a menu** of what the current branch allows. The
  action omgf would take is preselected, and choosing it does not ask omgf's
  confirmation again. On a branch omgf does not recognize, rgf offers to switch
  to the dev or main branch instead of failing.
- **Starting a feature or hotfix without a name asks for the name** (your user
  name is prefilled, as omgf used it) and, if such branches exist, offers to
  continue one of them. omgf created `feature-<user>` after a confirmation.
- **Creating a release asks for a minor or major release** instead of a yes/no
  confirmation. `-m` preselects major.
- **Changelog entries are entered in a form.** Enter on an empty line finishes
  as in omgf; **Esc cancels the whole operation**.
- **When finishing a feature or hotfix, the changelog entries are asked before
  anything is merged.** omgf asked after merging dev (or main) into the branch.
  If that merge conflicts, the entries you typed are lost and asked again on the
  next run.
- **Cancelling a question (Esc, Ctrl-C) exits with code 1.** With `-f`, the
  stashed changes are restored first.

`-y` answers yes to confirmations and takes the preselected item of menus,
which is what omgf did with `-y`. As in omgf, changelog entries are still asked
for. The approval of a version script from `.rgf.toml` is never answered by `-y`.

**Output differs:**

- **Git commands are not printed** unless you pass `--trace`. omgf printed every
  command (`+ git …`) to stderr, and a `validate_master_tag: …` line to stdout
  on every run.
- Errors start with `rgf[error]:`, and some errors omgf did not explain are now
  reported. `-V` prints rgf's version.

### Only without `--omgf-compatible`

- **The main branch is `main`** by default (omgf: `master`).
- **omgf's configuration is not read**: `/etc/omgf`, `~/.config/omgf` and
  `OMGF_*` variables are ignored. rgf reads [its own settings](settings.md),
  including `.rgf.toml` in the repository.
- **`rgf -i` in a terminal asks for the repository's settings and commits them
  as `.rgf.toml` on the dev branch** (only when they differ from the defaults).
  This is a commit omgf does not make.
- **Compare and pull request links may ask which service hosts the remote**
  (GitHub, GitLab, Bitbucket or none) when rgf does not recognize the host. The
  answer is **written to your user settings** (`~/.config/rgf/config.toml`).
  omgf wrote plain ranges such as `master..dev` instead, and `-r` failed.
- **`rgf config` opens the settings editor.** In omgf, `config` was a branch
  name (`omgf config` on dev started `feature-config`); in rgf use
  `rgf feature config` for that.
- **Declining "Branch … already exists, checkout?" exits successfully.** omgf
  exited with an error (and so does rgf with `--omgf-compatible`).
- **A version script may manage the version** instead of the `VERSION` file,
  if the settings say so, see [Version scripts](version-scripts.md).

## Exit codes

Same as omgf: 1 generic error, 2 usage, 3 repository not conform to the model
(see `-c`), 4 uncommitted changes (see `-f`), 5 merge conflict. Cancelling a
question exits with 1.
