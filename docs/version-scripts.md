# Version scripts

omgf keeps the version in a `VERSION` file. rgf can instead read and write it
where the project already keeps it, through a version script, so there is a
single source of truth. Bundled scripts (in `scripts/version/`):

- `cargo`: `version` in `Cargo.toml` (`[package]` or `[workspace.package]`);
  `Cargo.lock` is updated too (`cargo update --workspace --offline`),
- `cmake`: `VERSION` of the first `project()` in `CMakeLists.txt`.

Install them with:

```sh
mkdir -p ~/.config/rgf/version
cp scripts/version/* ~/.config/rgf/version/
```

Select one by name (`version-script = "cargo"`, or `--version-script cargo`);
rgf looks for it in `~/.config/rgf/version/` and `/etc/rgf/version/`. A value
containing `/` is a path; in `.rgf.toml` it is relative to the repository root,
which allows project-specific scripts.

A script is called from the repository root as:

```sh
SCRIPT get          # print the version (X.Y.Z) of the working tree
SCRIPT get REF      # print the version at a git revision
SCRIPT set X.Y.Z    # write the version
```

Files the script changes are committed together with the version bump.

> **Switching an existing repository to a script:** first make sure the
> script's file holds the same version as `VERSION`. rgf takes the version from
> the script from then on; if it differs, rgf looks for the wrong tag.

## Trust

Because `.rgf.toml` comes with the repository, rgf asks before it runs a script
that `.rgf.toml` points to by path, and asks again whenever that script changes.
`-y` does not answer this question. Approved scripts are remembered in
`~/.config/rgf/trusted-scripts`.

With `--omgf-compatible`, a version script is used only when given with
`--version-script`.
