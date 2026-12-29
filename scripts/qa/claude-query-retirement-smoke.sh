#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
cd "$repo_root"

expected_node_version=$(tr -d '[:space:]' < .node-version)
node_bin=$(node -p 'process.execPath')
if [ "$("$node_bin" -p 'process.versions.node')" != "$expected_node_version" ]; then
  echo "Claude Query retirement smoke requires Node $expected_node_version" >&2
  exit 1
fi
corepack pnpm --dir crates/dure-app/control-plane/provider-drivers/claude install \
  --frozen-lockfile --ignore-scripts

app_target_root=${CARGO_TARGET_DIR:-"$repo_root/crates/dure-app/target"}
hmux_target_root=${CARGO_TARGET_DIR:-"$repo_root/hmux/target"}
if [ -n "${CARGO_BUILD_TARGET:-}" ]; then
  app_target_root="$app_target_root/$CARGO_BUILD_TARGET"
  hmux_target_root="$hmux_target_root/$CARGO_BUILD_TARGET"
fi
target_triple=${CARGO_BUILD_TARGET:-$(rustc -vV | sed -n 's/^host: //p')}
sh scripts/build-hmux-product-runtime.sh "$target_triple" -- cargo build --locked --manifest-path hmux/Cargo.toml --package hmux-runtime
cargo build --locked --manifest-path crates/dure-app/Cargo.toml \
  --package dure-control-plane --bin dure-claude-process-relay

for test in \
  recovery_tests::query_retirement_is_durable_before_an_exact_hmux_stop_refusal \
  recovery_tests::dead_attached_query_retires_by_absence_proof \
  recovery_tests::failed_published_target_parks_until_the_next_explicit_open \
  recovery_tests::failed_published_target_parks_until_the_next_resume \
  recovery_tests::predecessor_retirement::a_stop_after_two_failed_launches_releases_the_first_retirement \
  recovery_tests::predecessor_retirement::a_stop_after_a_failed_resume_leaves_no_retirement_in_the_host \
  recovery_tests::predecessor_retirement::a_resume_releases_the_retirement_its_runtime_can_t_hand_on \
  provider_move_tests::a_codex_chat_goes_on_in_claudes_chat_after_a_failed_start
do
  DURE_NODE_BIN="$node_bin" \
  DURE_HMUX_RUNTIME_BIN="$hmux_target_root/debug/hmux-runtime" \
  DURE_CLAUDE_PROCESS_RELAY_BIN="$app_target_root/debug/dure-claude-process-relay" \
    cargo test --locked --manifest-path crates/dure-app/Cargo.toml \
      --package dure-provider-runtime --lib \
      "claude_structured_runtime::$test" -- --ignored --exact --nocapture
done
