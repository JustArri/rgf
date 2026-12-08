#!/usr/bin/env bash
# End-to-end check of rgf against omgf.
#
# Runs the same workflow with omgf and with rgf in throwaway repositories and
# compares the results: branches, tags, commit messages, files and the remote.
# Commit hashes and the tools' screen output are not compared.
#
#   tests/e2e.sh OUTPUT_DIR
#
# Every run creates OUTPUT_DIR/<timestamp>/ and keeps all repositories there:
#   <scenario>-<tool>/work         the repository
#   <scenario>-<tool>/origin.git   its remote
#   <scenario>-<tool>/log          every command with its output and exit code
#   <scenario>-<tool>/state        the compared state
#   <scenario>.diff                differences between the two tools
#
# Differences that come from omgf bugs rgf fixes are listed in
# tests/e2e-expected/<scenario>.diff (the diff without its file names).
#
# Needs git, the omgf and omgf2 scripts (OMGF, OMGF2) and a built rgf (RGF).
set -u

ROOT=$(cd "$(dirname "$0")/.." && pwd)

RGF=${RGF:-$ROOT/target/debug/rgf}
OMGF=${OMGF:-/usr/local/bin/omgf}
OMGF2=${OMGF2:-/usr/local/bin/omgf2}

OUT=${1:?usage: tests/e2e.sh OUTPUT_DIR}
mkdir -p "$OUT"
RUN="$(cd "$OUT" && pwd)/$(date +%Y%m%d-%H%M%S)"
mkdir -p "$RUN"

# isolate from the user's git, omgf and rgf configuration
export HOME="$RUN/home"
export XDG_CONFIG_HOME="$HOME/.config"
mkdir -p "$HOME"

unset RGF_USER_DIR RGF_SYSTEM_DIR RGF_MAIN RGF_DEV RGF_VERSION_SCRIPT RGF_OMGF_COMPATIBLE
unset OMGF_DEV OMGF_ORIGIN OMGF_UPSTREAM OMGF_CHANGELOG OMGF_VERSION OMGF_NOPREFIX

export RGF_SYSTEM_DIR="$RUN/etc-rgf"
export TERM=dumb COLUMNS=80 LINES=24
export GIT_AUTHOR_DATE="2026-01-01T12:00:00+00:00"
export GIT_COMMITTER_DATE="$GIT_AUTHOR_DATE"

git config --global user.name "E2E"
git config --global user.email "e2e@example.com"
git config --global commit.gpgsign false
git config --global advice.detachedHead false

FAILED=0

# --- tools -------------------------------------------------------------------

tool_cmd() {
    case "$1" in
        omgf) echo "$OMGF" ;;
        omgf2) echo "$OMGF2" ;;
        rgf-compat) echo "$RGF --omgf-compatible" ;;
        rgf) echo "$RGF" ;;
    esac
}

# step INPUT ARGS...: runs the tool in the current repository with INPUT on stdin
step() {
    local input=$1
    shift

    {
        echo "\$ $(basename "${TOOL_CMD%% *}") $* <<< $(printf '%q' "$input")"
        printf '%b' "$input" | $TOOL_CMD "$@" > "$LOG.step" 2>&1
        local code=$?

        # a prompt answered from stdin leaves the line unfinished
        cat "$LOG.step"
        [[ -s $LOG.step && $(tail -c 1 "$LOG.step") != "" ]] && echo
        rm "$LOG.step"

        echo "[exit $code]"
        echo
    } >> "$LOG"
}

# commit FILE MESSAGE: a commit made by the user between tool runs
commit() {
    echo "$2" >> "$1"
    git add "$1"
    git commit -q -m "$2"
    echo "\$ git commit $1 '$2'" >> "$LOG"
    echo >> "$LOG"
}

checkout() {
    git checkout -q "$1"
    echo "\$ git checkout $1" >> "$LOG"
    echo >> "$LOG"
}

# --- state -------------------------------------------------------------------

dump_state() {
    local repo=$1

    echo "## exit codes"
    grep '^\[exit' "$LOG"

    echo "## current branch"
    git -C "$repo" rev-parse --abbrev-ref HEAD

    echo "## status"
    git -C "$repo" status --porcelain

    echo "## stash"
    git -C "$repo" stash list --format=%s

    echo "## refs"
    git -C "$repo" for-each-ref --format='%(refname)' | grep -v '^refs/remotes/'

    local ref
    for ref in $(git -C "$repo" for-each-ref --format='%(refname)' refs/heads refs/tags); do
        echo "## $ref log"
        git -C "$repo" log --format='%s' --topo-order "$ref"

        echo "## $ref files"
        git -C "$repo" ls-tree -r --name-only "$ref"

        local file
        for file in VERSION CHANGELOG.md Cargo.toml; do
            if git -C "$repo" cat-file -e "$ref:$file" 2>/dev/null; then
                echo "## $ref:$file"
                git -C "$repo" show "$ref:$file"
            fi
        done
    done

    echo "## remote refs"
    git -C "$repo/../origin.git" for-each-ref --format='%(refname)'

    for ref in $(git -C "$repo/../origin.git" for-each-ref --format='%(refname)'); do
        echo "## remote $ref log"
        git -C "$repo/../origin.git" log --format='%s' --topo-order "$ref"
    done
}

# --- scenarios ---------------------------------------------------------------

# new_repo DIR MAIN: a repository with one commit and a bare remote. The remote
# URL looks like GitHub (for compare links) but points to the local bare repo.
new_repo() {
    local dir=$1
    local main=$2
    local url="git@github.com:e2e/repo.git"

    mkdir -p "$dir"
    git init -q --bare "$dir/origin.git"
    git init -q -b "$main" "$dir/work"

    cd "$dir/work" || exit 1

    git remote add origin "$url"
    git config "url.$dir/origin.git.insteadOf" "$url"

    echo "hello" > README
    git add README
    git commit -q -m "Initial commit"
}

# The whole workflow: init, feature, release, release fix, finishing the
# release, hotfix, push, pull, pull request URL and --what-now.
scenario_flow() {
    local main=$1

    step "" -i -y

    step "" -y first
    commit first.txt "Work on first feature"
    step "Added first thing\nfix: first bug\n\n" -y

    step "" -y release
    commit release.txt "Release fix"
    step "" -y
    step "" -y release

    step "" -y push

    checkout "$main"
    step "" -y
    commit hotfix.txt "Hot fix"
    step "Fixed hot thing\n\n" -y
    step "" -y push

    checkout dev
    step "" -y second
    commit second.txt "Work on second feature"
    step "Changed second thing\n\n" -y -r

    checkout dev
    step "" -y pull
    step "" -w
}

# Declining questions and answering through stdin instead of -y.
scenario_answers() {
    step "" -i -y

    step "n\n" third
    step "y\n" fourth
    commit fourth.txt "Work on fourth feature"
    step "n\n"
    step "y\nRemoved old thing\nbad: keyword\n\n"
}

# new_cargo_repo DIR SCRIPT: like new_repo, with Cargo.toml at 0.0.0 and a
# committed .rgf.toml selecting the version script SCRIPT. A path is copied
# into the repository.
new_cargo_repo() {
    new_repo "$1" main

    printf '[package]\nname = "e2e"\nversion = "0.0.0"\n' > Cargo.toml

    if [[ $2 == */* ]]; then
        mkdir -p "$(dirname "$2")"
        cp "$ROOT/scripts/version/cargo" "$2"
    fi

    echo "version-script = \"$2\"" > .rgf.toml
    git add -A
    git commit -q -m "Cargo project"
}

scenario_cargo() {
    step "" -y first
    commit first.txt "Work on first feature"
    step "Added first thing\n\n" -y

    step "" -y release
    step "" -y release

    checkout main
    step "" -y
    commit hotfix.txt "Hot fix"
    step "Fixed hot thing\n\n" -y

    checkout dev
}

# expect DESCRIPTION COMMAND...: records whether COMMAND succeeds
expect() {
    local what=$1
    shift

    if "$@" > /dev/null 2>&1; then
        echo "ok     $what"
    else
        echo "FAIL   $what"
        FAILED=1
    fi
}

last_exit() {
    [[ $(grep '^\[exit' "$LOG" | tail -n 1) == "[exit $1]" ]]
}

version_at() {
    [[ $(git show "$1:Cargo.toml" | grep '^version') == "version = \"$2\"" ]]
}

no_version_file() {
    ! git cat-file -e "$1:VERSION"
}

check_cargo() {
    expect "$1: every command succeeded" bash -c "! grep -v '^\[exit 0\]' <(grep '^\[exit' '$LOG')"
    expect "$1: tags v0.0.0 v0.1.0 v0.1.1" test "$(git tag | tr '\n' ' ')" = "v0.0.0 v0.1.0 v0.1.1 "
    expect "$1: Cargo.toml 0.1.0 at v0.1.0" version_at v0.1.0 0.1.0
    expect "$1: Cargo.toml 0.1.1 on main" version_at main 0.1.1
    expect "$1: Cargo.toml 0.1.1 on dev" version_at dev 0.1.1
    expect "$1: no VERSION file" no_version_file main
    expect "$1: .rgf.toml unchanged" test "$(git show dev:.rgf.toml)" = "version-script = \"$2\""
    expect "$1: clean working tree" test -z "$(git status --porcelain)"
}

# The version script is selected by name and installed in the user config: no
# approval is needed.
run_cargo_named() {
    local dir="$RUN/cargo-named-rgf"

    TOOL_CMD=$RGF
    LOG="$dir/log"

    mkdir -p "$XDG_CONFIG_HOME/rgf/version"
    cp "$ROOT/scripts/version/cargo" "$XDG_CONFIG_HOME/rgf/version/"

    new_cargo_repo "$dir" cargo
    : > "$LOG"

    step "" -i -y
    scenario_cargo
    check_cargo cargo-named cargo
    dump_state "$dir/work" > "$dir/state"
}

# The version script is a path in .rgf.toml: rgf asks before running it, -y
# does not answer that, and a changed script is asked about again.
run_cargo_path() {
    local dir="$RUN/cargo-path-rgf"
    local script=scripts/version/cargo

    TOOL_CMD=$RGF
    LOG="$dir/log"

    new_cargo_repo "$dir" "$script"
    : > "$LOG"

    step "" -y
    expect "cargo-path: unapproved script stops rgf" last_exit 1
    expect "cargo-path: nothing was initialized" test -z "$(git tag)"

    step "n\n" -i -y
    expect "cargo-path: declined script stops rgf" last_exit 1

    step "y\n" -i -y
    expect "cargo-path: approved script runs" last_exit 0
    expect "cargo-path: approval is remembered" grep -q "$dir/work/$script" "$XDG_CONFIG_HOME/rgf/trusted-scripts"

    mv "$LOG" "$dir/log.approval"
    scenario_cargo
    check_cargo cargo-path "$script"

    echo "# changed" >> "$script"
    git commit -q -am "Change version script"

    step "" -y
    expect "cargo-path: changed script is asked about again" last_exit 1

    dump_state "$dir/work" > "$dir/state"
}

run_pair() {
    local name=$1
    local scenario=$2
    local main=$3
    local a=$4
    local b=$5

    local tool
    for tool in "$a" "$b"; do
        local dir="$RUN/$name-$tool"

        TOOL_CMD=$(tool_cmd "$tool")
        LOG="$dir/log"

        new_repo "$dir" "$main"
        : > "$LOG"

        "$scenario" "$main"

        dump_state "$dir/work" > "$dir/state"
    done

    local expected="$ROOT/tests/e2e-expected/$name.diff"

    if diff -u "$RUN/$name-$a/state" "$RUN/$name-$b/state" > "$RUN/$name.diff"; then
        echo "same   $name: $a = $b"
        rm "$RUN/$name.diff"
    elif [[ -f $expected ]] && tail -n +3 "$RUN/$name.diff" | cmp -s - "$expected"; then
        echo "ok     $name: $a vs $b differ only as expected ($expected)"
    else
        echo "DIFF   $name: $a vs $b, see $RUN/$name.diff"
        FAILED=1
    fi
}

run_pair flow-master scenario_flow master omgf rgf-compat
run_pair flow-main scenario_flow main omgf2 rgf
run_pair answers-master scenario_answers master omgf rgf-compat
run_pair answers-main scenario_answers main omgf2 rgf
run_cargo_named
run_cargo_path

echo
echo "repositories kept in $RUN"

exit $FAILED
