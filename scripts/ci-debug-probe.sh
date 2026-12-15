#!/bin/bash
# Experiment branch only, never for main (#1598): on one runner, times the
# desktop app's test build as it is, with debug line tables only for the dure
# crate, and with no debug info for it; then runs the tests of the
# line-tables build, so a test that needs full debug info shows up.
set -euo pipefail
node scripts/stage-mobile-runtime.mjs
pnpm hmux:runtime:stage:dev:runtime-only
base=(cargo test --locked --manifest-path src-tauri/Cargo.toml --all-targets --package dure --package tauri-runtime)
lines=(--config 'profile.dev.package.dure.debug="line-tables-only"' --config 'profile.test.package.dure.debug="line-tables-only"')
none=(--config 'profile.dev.package.dure.debug=false' --config 'profile.test.package.dure.debug=false')
timed() {
  local name=$1 start
  shift
  start=$(date +%s)
  "$@"
  echo "PROBE $name $(( $(date +%s) - start ))s"
}
size() { du -sk src-tauri/target/debug/deps | awk -v n="$1" '{print "PROBE size-" n " " $1 " KiB"}'; ls -l src-tauri/target/debug/deps/agent_ide_lib-* 2>/dev/null | awk -v n="$1" '!/\.d$/{print "PROBE bin-" n " " $5 " " $9}'; }
timed full-build "${base[@]}" --no-run --timings
size full
timed lines-build "${base[@]}" "${lines[@]}" --no-run --timings
size lines
timed lines-tests "${base[@]}" "${lines[@]}"
timed none-build "${base[@]}" "${none[@]}" --no-run --timings
size none
