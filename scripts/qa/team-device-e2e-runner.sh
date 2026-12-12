#!/bin/sh
# #1402: cargo's target runner for the ignored team e2e tests in
# src-tauri/src/team/e2e_tests.rs. Each scenario runs alone, in a process and
# a disposable root of its own; HOME, DURE_HOME and HMUX_DISCOVERY_ROOT point
# into it, and the backend the scenario starts takes test keys
# (DURE_TEAM_QA_KEYS=1) as a host started for a test does. Linux, where the
# debug backend and Hmux run:
#
#   cargo build -p dure-control-plane            # from crates/dure-app
#   cargo --config 'target.x86_64-unknown-linux-gnu.runner=["<repo>/scripts/qa/team-device-e2e-runner.sh"]' \
#     test -p dure --lib -- team::e2e_tests --ignored --nocapture   # from src-tauri
#
# A filter that names one scenario runs that one. Anything else it selects is
# refused: those tests need no root, and each would be given one.
#
# DURE_QA_CONTROL_PLANE defaults to the debug backend in CARGO_TARGET_DIR.
# DURE_QA_HMUX and DURE_QA_HMUX_RUNTIME default to dist/qa-hmux/, where the
# hmux and hmux-runtime of a release package of the same Hmux can be put
# (`dpkg-deb -x Dure_<version>_amd64.deb <dir>`, then usr/bin/).
# A scenario that passes leaves nothing; one that fails keeps its root, test
# keys and backend logs included, and names it. The others still run, and the
# first failure is this run's.
set -eu
repo=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)

# Whether the caller gave --exact, which libtest takes only once.
exact=--exact
for argument in "$@"; do
  case $argument in
    --exact) exact= ;;
    --list) exec "$@" ;;
  esac
done

# Runs "$@" in a new disposable root. Its caller asks for its status, where
# `set -e` does not hold: without a root nothing runs.
in_a_root() {
  root=$(mktemp -d "${TMPDIR:-/tmp}/qa-team-e2e.XXXXXX") && [ -n "$root" ] || return 1
  mkdir -m 700 -p "$root/home/.dure" "$root/home/hmux-discovery" || return 1
  status=0
  env \
    DURE_QA_TEAM_E2E_ROOT="$root" \
    DURE_TEAM_QA_KEYS=1 \
    HOME="$root/home" \
    DURE_HOME="$root/home/.dure" \
    HMUX_DISCOVERY_ROOT="$root/home/hmux-discovery" \
    DURE_QA_CONTROL_PLANE="${DURE_QA_CONTROL_PLANE:-${CARGO_TARGET_DIR:-$repo/crates/dure-app/target}/debug/dure-control-plane}" \
    DURE_QA_HMUX="${DURE_QA_HMUX:-$repo/dist/qa-hmux/hmux}" \
    DURE_QA_HMUX_RUNTIME="${DURE_QA_HMUX_RUNTIME:-$repo/dist/qa-hmux/hmux-runtime}" \
    "$@" || status=$?
  if [ "$status" -eq 0 ]; then
    rm -rf -- "${root:?}" || echo "could not remove this run's root: $root" >&2
  else
    echo "kept this run's root: $root" >&2
  fi
  return "$status"
}

listed=$("$@" --list --format terse)
scenarios=$(printf '%s\n' "$listed" | sed -n 's/: test$//p')
if [ -z "$scenarios" ]; then
  echo "no scenario is selected; they are ignored tests, so pass --ignored" >&2
  exit 2
fi
for scenario in $scenarios; do
  case $scenario in
    team::e2e_tests::*) ;;
    *) echo "not a team e2e scenario: $scenario; filter by team::e2e_tests" >&2; exit 2 ;;
  esac
done
failed=0
for scenario in $scenarios; do
  # By its whole name, without the others, which the caller may have named too.
  others=
  for other in $scenarios; do
    [ "$other" = "$scenario" ] || others="$others --skip $other"
  done
  # shellcheck disable=SC2086 # a test's name holds no space
  in_a_root "$@" "$scenario" $exact $others || { code=$?; [ "$failed" -ne 0 ] || failed=$code; }
done
exit "$failed"
