#!/bin/sh
# Runs public CI script tests as a dedicated user, so host system services stay
# outside the tests' process census.
#
#   prepare                  create the user and give it a repository copy, the
#                            repository-pinned Rust and the pnpm dependencies
#   run COMMAND [ARGUMENT...]  run COMMAND as that user in its repository copy
#   run-fresh COMMAND [ARGUMENT...]  the same with an empty home and an empty
#                            folder for temporary files
#   settle                   end what the user still runs, and name it
#
# Tests that measure deadlines or own processes run one after the other in one job.
# `run-fresh` and `settle` keep them apart: no process of the test before is left, and
# neither its home nor its temporary files are in the way. The repository copy and the
# installed tools are shared.
#
# Every download and copy happens in `prepare`, so a step that only runs a test
# measures that test and none of the setup before it.
set -eu

user=${DURE_CI_TEST_USER:-dure-source-checks}
case "$user" in
  dure-source-checks) ;;
  queue-test-[1-9]*)
    case "${user#queue-test-}" in
      *[!0-9]*) echo "ci script test user: invalid isolated user" >&2; exit 1 ;;
    esac
    ;;
  *) echo "ci script test user: invalid isolated user" >&2; exit 1 ;;
esac
repository=/home/$user/source
self=$repository/scripts/ci-script-test-user.sh

fail() {
  echo "ci script test user: $*" >&2
  exit 1
}

require_github_actions() {
  [ "${GITHUB_ACTIONS:-}" = "true" ] ||
    fail "$1 may run only inside GitHub Actions"
}

# Re-enters the user's copy of this script as the user. sudo resets the
# environment; the runner's PATH keeps its pinned Node.
as_test_user() {
  sudo --user="$user" --set-home env PATH="$PATH" CI=true DURE_CI_TEST_USER="$user" sh "$self" "$@"
}

# The user's own Rust homes, from its repository copy. sudo reads the runner
# image's /etc/environment, whose XDG_CONFIG_HOME is in the runner's home, where
# this user can't read: git only warns, Cargo stops. Without it, tools read
# $HOME/.config, which follows a fresh home too.
enter_test_user() {
  [ "$(id -un)" = "$user" ] || fail "$1 runs only as $user"
  unset XDG_CONFIG_HOME
  cd "$repository"
  export CARGO_HOME="$HOME/.cargo"
  export RUSTUP_HOME="$HOME/.rustup"
  export PATH="$CARGO_HOME/bin:$PATH"
}

# Fixtures run in disposable homes and directories, so the environment, not the
# working directory, selects the repository-pinned toolchain.
pin_rust_toolchain() {
  toolchain=$(rustup show active-toolchain)
  RUSTUP_TOOLCHAIN=${toolchain%% *}
  export RUSTUP_TOOLCHAIN
}

action=${1:-}
[ "$#" -eq 0 ] || shift
case $action in
  prepare)
    require_github_actions prepare
    [ "$#" -eq 0 ] || fail "prepare takes no arguments"
    if [ "$user" = dure-source-checks ]; then
      sudo useradd --create-home --shell /bin/bash "$user"
      sudo cp -a "${GITHUB_WORKSPACE:?}" "$repository"
      sudo chown -R "$user:$user" "$repository"
      sudo install --owner="$user" --group="$user" --mode=0755 \
        "$(command -v rustup)" "/home/$user/rustup-init"
    else
      # The machine administrator pre-creates this runner's paired user. The
      # runner can sudo only to that user, never to root. Stream the checkout so
      # the test user need not read the runner's home or registration files.
      sudo --user="$user" mkdir -p "$repository"
      tar -C "${GITHUB_WORKSPACE:?}" --exclude=node_modules --exclude=target -cf - . |
        sudo --user="$user" tar -xf - -C "$repository"
      sudo --user="$user" git -C "$repository" clean -ffdx -e node_modules -e target
      sudo --user="$user" install --mode=0755 /usr/local/bin/rustup "/home/$user/rustup-init"
    fi
    as_test_user provision-as-user
    ;;
  run | run-fresh)
    require_github_actions "$action"
    [ "$#" -gt 0 ] || fail "$action needs a command"
    as_test_user "$action-as-user" "$@"
    ;;
  settle)
    require_github_actions settle
    [ "$#" -eq 0 ] || fail "settle takes no arguments"
    # Nobody else runs as this user, so whatever is left belongs to the test. `ps`
    # fails when it finds nothing.
    left=$(ps -o pid= -o args= -u "$user") || exit 0
    echo "Ended what the test left running:"
    echo "$left"
    for attempt in 1 2 3 4 5 6 7 8 9 10; do
      sudo --user="$user" pkill -KILL -u "$user" || true
      ps -o pid= -u "$user" >/dev/null || exit 0
      sleep 0.5
    done
    fail "could not end it"
    ;;
  provision-as-user)
    enter_test_user provision-as-user
    "$HOME/rustup-init" -y --no-modify-path --default-toolchain none
    rustup install --no-self-update
    pin_rust_toolchain
    rustc -vV
    node scripts/ci-prepare-pnpm.mjs
    pnpm install --frozen-lockfile
    ;;
  run-as-user)
    enter_test_user run-as-user
    pin_rust_toolchain
    exec "$@"
    ;;
  run-fresh-as-user)
    enter_test_user run-fresh-as-user
    pin_rust_toolchain
    # The pinned package manager stays where `prepare` downloaded it. A short path
    # for temporary files, because sockets below it have at most 107 characters.
    COREPACK_HOME=${COREPACK_HOME:-$HOME/.cache/node/corepack}
    HOME=$(mktemp -d "$HOME/home.XXXXXX")
    TMPDIR=$(mktemp -d /tmp/t.XXXXXX)
    export COREPACK_HOME HOME TMPDIR
    exec "$@"
    ;;
  *)
    fail "usage: ci-script-test-user.sh prepare | run COMMAND [ARGUMENT...] | run-fresh COMMAND [ARGUMENT...] | settle"
    ;;
esac
