#!/bin/sh
# Zig as the C compiler and linker of scripts/build-linux-backend.mjs, for the
# glibc that DURE_ZIG_TARGET names (such as x86_64-linux-gnu.2.28).
set -eu

if [ ! -x "${DURE_ZIG:-}" ] || [ -z "${DURE_ZIG_TARGET:-}" ]; then
  echo "DURE_ZIG and DURE_ZIG_TARGET must name the pinned Zig and its target" >&2
  exit 2
fi
for argument do
  shift
  case "$argument" in
    # What rustc and the cc crate say to the system's gcc: the target in
    # Rust's spelling, the word size, which linker gcc should start, and an
    # optimization level that Zig's linker warns about.
    --target=* | -m64 | -fuse-ld=* | -B*/gcc-ld | -march=armv8-a | -Wl,-O1) ;;
    *) set -- "$@" "$argument" ;;
  esac
done
exec "$DURE_ZIG" cc -target "$DURE_ZIG_TARGET" "$@"
