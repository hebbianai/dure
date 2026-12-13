#!/bin/bash
# Scratch probe for #1799 slice 3a, at the pull request's head, on a hosted
# macOS runner: run the consent tests on macOS (none shows a prompt), then
# the one that shows the backend's real prompt, and take a screenshot of it.
# Nobody answers it: after the backend's wait it closes as declined, and the
# next request is paused without a prompt.
set -u
out="$PWD/out"
mkdir -p "$out"
cd crates/dure-app || exit 1
{ sw_vers; who; id -un; } > "$out/context.txt" 2>&1
cargo test --locked -p dure-control-plane --lib client_link > "$out/consent-tests.txt" 2>&1
echo "exit $?" >> "$out/consent-tests.txt"
cargo test --locked -p dure-presence > "$out/presence-tests.txt" 2>&1
echo "exit $?" >> "$out/presence-tests.txt"
cargo build --locked -p dure-control-plane --bin dure-control-plane > "$out/build.txt" 2>&1
echo "exit $?" >> "$out/build.txt"
{
  otool -s __TEXT __info_plist target/debug/dure-control-plane | head -3
  echo "== the package's other program"
  otool -s __TEXT __info_plist target/debug/dure-claude-process-relay | head -3
} > "$out/binary.txt" 2>&1
DURE_SHOW_THE_REAL_PROMPT=1 cargo test --locked -p dure-control-plane --lib the_real_prompt \
  -- --ignored --nocapture > "$out/real-prompt.txt" 2>&1 &
test_pid=$!
sleep 20
screencapture -x "$out/prompt.png" 2>> "$out/context.txt"
ps -A -o pid,ppid,command | grep -E "coreautha|coreauthd|dure_control_plane" | grep -v grep > "$out/processes.txt"
wait "$test_pid"
echo "exit $?" >> "$out/real-prompt.txt"
screencapture -x "$out/after.png" 2>> "$out/context.txt"
