#!/bin/sh
# Runs public CI script tests as a dedicated user, so host system services stay
# outside the tests' process census.
#
#   prepare                  create the user and give it a repository copy, the
#                            repository-pinned Rust and the pnpm dependencies
#   run COMMAND [ARGUMENT...]  run COMMAND as that user in its repository copy
#
# Every download and copy happens in `prepare`, so a step that only runs a test
# measures that test and none of the setup before it.
set -eu

user=dure-source-checks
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
  sudo --user="$user" --set-home env PATH="$PATH" CI=true sh "$self" "$@"
}

# The user's own Rust homes, from its repository copy.
enter_test_user() {
  [ "$(id -un)" = "$user" ] || fail "$1 runs only as $user"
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
    sudo useradd --create-home --shell /bin/bash "$user"
    sudo cp -a "${GITHUB_WORKSPACE:?}" "$repository"
    sudo chown -R "$user:$user" "$repository"
    sudo install --owner="$user" --group="$user" --mode=0755 \
      "$(command -v rustup)" "/home/$user/rustup-init"
    as_test_user provision-as-user
    ;;
  run)
    require_github_actions run
    [ "$#" -gt 0 ] || fail "run needs a command"
    as_test_user run-as-user "$@"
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
  *)
    fail "usage: ci-script-test-user.sh prepare | run COMMAND [ARGUMENT...]"
    ;;
esac
