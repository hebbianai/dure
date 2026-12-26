#!/bin/sh
# The part of the Hmux and desktop checks that needs no Mac: formatting and
# lints. The public workflow's job "Rust lints on Linux" runs this script, and
# `pnpm verify:push:rust-linux` runs it in a checkout, so the two can't drift.
#
# Run it from the repository root on Linux. It needs the repository's pinned
# Rust (rustup installs it from rust-toolchain.toml) and the libraries the
# desktop app builds against (`pnpm app:linux:doctor` names the missing ones).
# The Windows lints need the x86_64-pc-windows-msvc target and the iOS lint
# aarch64-apple-ios, which that toolchain file lists, and the macOS lint needs
# aarch64-apple-darwin, which the job adds; without its target a lint is skipped
# with a note.
set -eu

run() {
  printf '\n$ %s\n' "$*"
  "$@"
}

# tauri-build only copies the staged page and programs; nothing here runs the
# app. Stand in for the ones that are missing, and remove those stand-ins
# again when the script ends.
stand_ins=""
macos_tools=""
remove_stand_ins() {
  [ -z "$macos_tools" ] || rm -rf -- "${macos_tools:?}"
  for stand_in in $stand_ins; do
    rm -f -- "${stand_in:?}"
  done
}
trap remove_stand_ins EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

stand_in() {
  [ -e "$1" ] && return 0
  mkdir -p "$(dirname "$1")"
  : >"$1"
  chmod "$2" "$1"
  stand_ins="$stand_ins $1"
}

host=$(rustc -vV | sed -n 's/^host: //p')
stand_in dist/index.html 644
macos=aarch64-apple-darwin
for program in $(node -e 'for (const path of require("./src-tauri/tauri.conf.json").bundle.externalBin) console.log(path)'); do
  stand_in "src-tauri/$program-$host" 755
  stand_in "src-tauri/$program-$macos" 755
done
for framework in $(node -e 'for (const path of require("./src-tauri/tauri.conf.json").bundle.macOS.frameworks) console.log(path)'); do
  stand_in "src-tauri/$framework" 644
done

# A lint links nothing, so it needs no proof of the Ghostty core. One that is
# set is for a single target, and the lints below are for several.
unset HMUX_GHOSTTY_VT_PROOF_PREFIX

run cargo fmt --manifest-path hmux/Cargo.toml --all --check
# `pnpm hmux:clippy`.
run cargo clippy --locked --manifest-path hmux/Cargo.toml -p hmux-host -- -D warnings
run cargo clippy --locked --manifest-path hmux/Cargo.toml --workspace --all-targets -- -D warnings
run cargo clippy --locked --manifest-path hmux/Cargo.toml -p hmux-runtime --features terminal-state-stream --all-targets -- -D warnings

windows=x86_64-pc-windows-msvc
if [ -d "$(rustc --print target-libdir --target "$windows")" ]; then
  # `pnpm hmux:windows`: the Windows Hmux runtime, which no macOS or Linux build
  # compiles.
  run cargo clippy --locked --manifest-path hmux/Cargo.toml -p hmux-runtime --features terminal-state-stream --target x86_64-pc-windows-msvc -- -D warnings
  # `pnpm desktop:windows`: the Windows desktop app saves dropped and pasted
  # files with it.
  run cargo clippy --locked --manifest-path src-tauri/Cargo.toml -p dure-private-files --target x86_64-pc-windows-msvc -- -D warnings
else
  printf '\nSkipped the Windows lints: the %s target is not installed (rustup target add %s).\n' "$windows" "$windows"
fi

ios=aarch64-apple-ios
if [ -d "$(rustc --print target-libdir --target "$ios")" ]; then
  # `pnpm hmux:mobile`: hmux-client as the phone builds it, without the
  # features of a computer, with its tests. No other job of the merge checks
  # compiles them so, and a test that uses what only a computer's build has
  # fails here (#3449). No dependency of this build compiles C, so it needs no
  # SDK of Apple's.
  run cargo clippy --locked --manifest-path hmux/Cargo.toml -p hmux-client --no-default-features --target aarch64-apple-ios --all-targets -- -D warnings
else
  printf '\nSkipped the iOS lint: the %s target is not installed (rustup target add %s).\n' "$ios" "$ios"
fi

# Code that only macOS uses says so where it stands, with
# #[cfg_attr(not(target_os = "macos"), allow(dead_code))].
run cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets --package dure --package tauri-runtime -- -D warnings

# The same lint for macOS: no other job compiles what the shipped app has there
# and its tests don't, or lints any of it. A lint links nothing, so the C that
# some dependencies compile for macOS, which needs Apple's SDK, is stood in for
# by a compiler and an archiver that only leave empty files, and by a CMake that
# does nothing (whisper.cpp, for dictation). Their path stays the
# same, because Cargo compiles those dependencies again when it changes.
if [ -d "$(rustc --print target-libdir --target "$macos")" ]; then
  macos_tools="$PWD/src-tauri/target/macos-lint-tools"
  mkdir -p "$macos_tools"
  cat >"$macos_tools/cc" <<'STAND_IN'
#!/bin/sh
output=""
for argument in "$@"; do
  [ "$output" != next ] || { : >"$argument"; output=""; }
  [ "$argument" != -o ] || output=next
done
STAND_IN
  cat >"$macos_tools/ar" <<'STAND_IN'
#!/bin/sh
for argument in "$@"; do
  case "$argument" in *.a) : >"$argument" ;; esac
done
STAND_IN
  printf '#!/bin/sh\n' >"$macos_tools/cmake"
  chmod 755 "$macos_tools/cc" "$macos_tools/ar" "$macos_tools/cmake"
  export CC_aarch64_apple_darwin="$macos_tools/cc" CXX_aarch64_apple_darwin="$macos_tools/cc"
  export AR_aarch64_apple_darwin="$macos_tools/ar" CMAKE_aarch64_apple_darwin="$macos_tools/cmake"
  export SDKROOT="$macos_tools"
  run cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets --package dure --package tauri-runtime --target aarch64-apple-darwin -- -D warnings
else
  printf '\nSkipped the macOS lint: the %s target is not installed (rustup target add %s).\n' "$macos" "$macos"
fi
