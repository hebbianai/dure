#!/bin/sh
# Stands in for Codex 0.128 on a host that can't start its sandbox.
[ "$*" = "sandbox linux -- true" ] || exit 2
[ "$CODEX_HOME" = "/login" ] || exit 3
echo "bwrap: No permissions to create a new namespace" >&2
exit 1
