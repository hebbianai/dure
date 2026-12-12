#!/bin/sh
# #1402: cargo's target runner for the ignored team e2e tests in
# src-tauri/src/team/e2e_tests.rs. Every run gets its own disposable root;
# HOME, DURE_HOME and HMUX_DISCOVERY_ROOT point into it, and the backend the
# tests start takes test keys (DURE_TEAM_QA_KEYS=1) as a host started for a
# test does. Linux, where the debug backend and Hmux run:
#
#   cargo build -p dure-control-plane            # from crates/dure-app
#   cargo --config 'target.x86_64-unknown-linux-gnu.runner=["<repo>/scripts/qa/team-device-e2e-runner.sh"]' \
#     test -p dure --lib -- team::e2e_tests::<scenario> --exact --ignored --nocapture   # from src-tauri
#
# One scenario to an invocation: each needs a root of its own, and a second
# one in the same root stops at once. The scenarios are
# two_devices_create_invite_join_admit_and_chat_through_the_real_host and
# two_devices_go_on_through_host_restarts.
#
# DURE_QA_CONTROL_PLANE defaults to the debug backend in CARGO_TARGET_DIR.
# DURE_QA_HMUX and DURE_QA_HMUX_RUNTIME default to dist/qa-hmux/, where the
# hmux and hmux-runtime of a release package of the same Hmux can be put
# (`dpkg-deb -x Dure_<version>_amd64.deb <dir>`, then usr/bin/).
# A run that passes leaves nothing; one that fails keeps its root, test keys
# and backend logs included, and names it.
set -eu
repo=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
root=$(mktemp -d "${TMPDIR:-/tmp}/qa-team-e2e.XXXXXX")
mkdir -m 700 -p "$root/home/.dure" "$root/home/hmux-discovery"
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
  rm -rf -- "$root" || echo "could not remove this run's root: $root" >&2
else
  echo "kept this run's root: $root" >&2
fi
exit "$status"
