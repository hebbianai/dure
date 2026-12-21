#!/bin/sh
set -eu

repo_root=$(
  CDPATH= cd -- "$(dirname "$0")/../.." && pwd
)
cd "$repo_root"
: "${DURE_HMUX_TEST_STATE_ROOT:?run through pnpm test:hmux-client-environment}"

host_triple=$(rustc -vV | sed -n 's/^host: //p')
target_triple=${CARGO_BUILD_TARGET:-$host_triple}
case "$host_triple:$target_triple" in
  *-apple-darwin:"$host_triple") ;;
  x86_64-unknown-linux-*:x86_64-unknown-linux-musl) ;;
  x86_64-unknown-linux-*:*)
    # The test runner and cargo both read the target from the environment.
    echo "on Linux, run it with CARGO_BUILD_TARGET=x86_64-unknown-linux-musl: a Linux host builds the terminal core only for that target" >&2
    exit 1
    ;;
  *) echo "client environment smoke requires the native target on macOS, or Linux x86_64" >&2; exit 1 ;;
esac

# The test runner reaps what the sessions leave with the hmux CLI. Both runs
# name the same packages, so the second reuses the first's build.
packages="-p hmux-cli -p hmux-runtime -p hmux-runtime-contract"
sh scripts/build-hmux-product-runtime.sh "$target_triple" -- cargo build --locked --manifest-path hmux/Cargo.toml \
  $packages --features hmux-runtime/terminal-state-stream
sh scripts/build-hmux-product-runtime.sh "$target_triple" -- cargo test --locked --manifest-path hmux/Cargo.toml \
  $packages --features hmux-runtime/terminal-state-stream \
  --test launching_client_environment --no-fail-fast -- --nocapture
