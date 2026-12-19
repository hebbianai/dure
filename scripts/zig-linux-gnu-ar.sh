#!/bin/sh
# Zig's archiver beside zig-linux-gnu-cc.sh.
set -eu

exec "${DURE_ZIG:?}" ar "$@"
