#!/bin/sh
# The part of the Hmux and desktop checks that needs no Mac: formatting and
# lints. The public workflow's job "Rust lints on Linux" runs this script, and
# `pnpm verify:push:rust-linux` runs it in a checkout, so the two can't drift.
#
# Run it from the repository root on Linux. It needs the repository's pinned
# Rust (rustup installs it from rust-toolchain.toml) and the libraries the
# desktop app builds against (`pnpm app:linux:doctor` names the missing ones).
# The Windows and iOS lints need the x86_64-pc-windows-msvc and
# aarch64-apple-ios targets, which that toolchain file lists; without one, its
# lints are skipped with a note.
set -eu

run() {
  printf '\n$ %s\n' "$*"
  "$@"
}

# tauri-build only copies the staged page and programs; nothing here runs the
# app. Stand in for the ones that are missing, and remove those stand-ins
# again when the script ends.
stand_ins=""
remove_stand_ins() {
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
for program in $(node -e 'for (const path of require("./src-tauri/tauri.conf.json").bundle.externalBin) console.log(path)'); do
  stand_in "src-tauri/$program-$host" 755
done

# A lint links nothing, so it needs no proof of the Ghostty core. One that is
# set is for a single target, and the lints below are for two.
unset HMUX_GHOSTTY_VT_PROOF_PREFIX

run cargo fmt --manifest-path hmux/Cargo.toml --all --check
# `pnpm hmux:clippy`.
run cargo clippy --locked --manifest-path hmux/Cargo.toml -p hmux-host -- -D warnings
run cargo clippy --locked --manifest-path hmux/Cargo.toml --workspace --all-targets -- -D warnings

windows=x86_64-pc-windows-msvc
if [ -d "$(rustc --print target-libdir --target "$windows")" ]; then
  # `pnpm hmux:windows`: the Windows Hmux runtime, which no macOS or Linux build
  # compiles.
  run cargo clippy --locked --manifest-path hmux/Cargo.toml -p hmux-runtime --target x86_64-pc-windows-msvc -- -D warnings
  # `pnpm desktop:windows`: the Windows desktop app saves dropped and pasted
  # files with it.
  run cargo clippy --locked --manifest-path src-tauri/Cargo.toml -p dure-private-files --target x86_64-pc-windows-msvc -- -D warnings
else
  printf '\nSkipped the Windows lints: the %s target is not installed (rustup target add %s).\n' "$windows" "$windows"
fi

ios=aarch64-apple-ios
if [ -d "$(rustc --print target-libdir --target "$ios")" ]; then
  # `pnpm hmux:mobile`: the phone's no-default-features build of hmux-client.
  # Clippy links nothing and hmux-client's dependencies compile no C, so this
  # runs on Linux without an iOS SDK or a Mac runner.
  run cargo clippy --locked --manifest-path hmux/Cargo.toml -p hmux-client --no-default-features --target aarch64-apple-ios --all-targets -- -D warnings
else
  printf '\nSkipped the iOS lint: the %s target is not installed (rustup target add %s).\n' "$ios" "$ios"
fi

# Code that only macOS uses says so where it stands, with
# #[cfg_attr(not(target_os = "macos"), allow(dead_code))].
run cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets --package dure --package tauri-runtime -- -D warnings
