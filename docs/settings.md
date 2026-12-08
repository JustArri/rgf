# Settings

Without `--omgf-compatible`, rgf reads, from lowest to highest priority:

1. defaults,
2. `/etc/rgf/config.toml` (all users; `$RGF_SYSTEM_DIR` overrides the directory),
3. `~/.config/rgf/config.toml` (`$XDG_CONFIG_HOME/rgf`; `$RGF_USER_DIR` overrides it),
4. `.rgf.toml` in the repository root (on a branch that does not have it yet,
   the copy committed on the dev branch),
5. command-line options and their `RGF_*` environment variables.

With `--omgf-compatible`, rgf reads omgf's configuration instead
(`/etc/omgf`, `~/.config/omgf`, `OMGF_*` variables).

Edit the settings with `rgf config`, or by hand:

```toml
main = "master"
dev = "dev"
release = "release"
feature-prefix = "feature"
hotfix-prefix = "hotfix"
remote = "origin"
upstream = "origin"
changelog = "CHANGELOG.md"
version-file = "VERSION"
version-script = "cargo"
no-prefix = false
changelog-header = """# Change Log
All notable changes to this project will be documented in this file."""

# self-hosted services, matched as part of the remote URL
[[instances]]
url = "git.example.com"
provider = "gitlab"     # github, gitlab, bitbucket or none
```

Every key is optional. `version-script` is described in
[Version scripts](version-scripts.md).

## omgf settings

omgf's settings map to rgf's like this:

| omgf                    | rgf                | rgf default    |
|-------------------------|--------------------|----------------|
| *(hardcoded `master`)*  | `main`             | `main`         |
| `OMGF_DEV`              | `dev`              | `dev`          |
| *(hardcoded `release`)* | `release`          | `release`      |
| *(hardcoded `feature`)* | `feature-prefix`   | `feature`      |
| *(hardcoded `hotfix`)*  | `hotfix-prefix`    | `hotfix`       |
| `OMGF_ORIGIN`           | `remote`           | `origin`       |
| `OMGF_UPSTREAM`         | `upstream`         | the remote     |
| `OMGF_CHANGELOG`        | `changelog`        | `CHANGELOG.md` |
| `OMGF_CHANGELOG_HEADER` | `changelog-header` | omgf's header  |
| `OMGF_VERSION`          | `version-file`     | `VERSION`      |
| `OMGF_NOPREFIX`         | `no-prefix`        | `false`        |
| `SELF_RUNNED_INSTANCES` | `[[instances]]`    | none           |
