# rgf

rgf is a git flow tool with a terminal UI, a Rust reimplementation of
[omgf](https://github.com/kukenc/omgf) (Oh My Git Flow). It keeps the branches,
the version and the changelog of a repository in order, and omgf does not need
to be installed.

## Installation

```sh
cargo install --path .
```

## New to rgf

rgf works with these branches:

- `main` holds released versions, each tagged (`v1.2.3`),
- `dev` collects finished work for the next release,
- `feature-NAME` branches hold work in progress and are merged into dev,
- `release` prepares a release from dev and is merged into main,
- `hotfix-NAME` branches fix a released version and are merged into main and dev.

When a feature or hotfix is finished, rgf asks for its changelog entries and
writes them to `CHANGELOG.md`; a release bumps the version and turns them into
a changelog section.

```sh
rgf -i            # set up the repository (asks for its settings)
rgf               # show what the current branch allows: start, finish, merge…
rgf feature NAME  # start a feature (on dev, plain `rgf NAME` does the same)
rgf release       # create a release, run again on it to finish (-m: major)
rgf hotfix        # start a hotfix
rgf pull / push   # sync the flow branches and tags with the remote
rgf config        # edit the settings
```

See `rgf --help` for all switches, and the [documentation](#documentation).

## Coming from omgf

rgf uses omgf's branching model, commands, switches and changelog format, but
it is **not** a silent drop-in replacement:

- **it uses `main` instead of `master` and its own settings**, unless run with
  `--omgf-compatible`; in an omgf repository, **`rgf -c` would create a `main`
  branch**, and so would `rgf -i` unless you choose `master` in its questions,
- **it fixes omgf's bugs**, in every mode, so results can differ,
- **it asks its questions differently** (menus, forms) in a terminal.

To use rgf in an existing omgf repository, either:

- run it as `rgf --omgf-compatible`, which reads omgf's settings, or
- switch the repository to rgf's settings: on the dev branch, run `rgf -i` in a
  terminal and choose `master` as the main branch. rgf commits the settings as
  `.rgf.toml`.

Read [rgf for omgf users](docs/omgf.md) first. It explains both ways and lists
every difference.

## Documentation

- [rgf for omgf users](docs/omgf.md): compatibility mode and every difference
  from omgf
- [Terminal UI](docs/tui.md): keys and non-interactive use
- [Settings](docs/settings.md): configuration files and keys
- [Version scripts](docs/version-scripts.md): keeping the version in
  `Cargo.toml`, `CMakeLists.txt` or elsewhere

## License

GNU General Public License version 3, see [LICENSE](LICENSE). The same license
as omgf.
