#!/bin/sh
# Installs the pinned sccache release into <directory> on an Apple silicon CI
# runner, after checking the archive against its pinned SHA-256. sccache is a
# content-addressed compiler cache: a compilation is reused only for exactly
# the same compiler, arguments, environment and inputs (#836).
set -eu

SCCACHE_VERSION=v0.19.0
SCCACHE_TARGET=aarch64-apple-darwin
SCCACHE_SHA256=a35a0b7d622618774bc1bb8102d72562dfb21e619f88b153b370d7f89bc286af

[ "$#" -eq 1 ] || { echo "usage: $0 <new-directory>" >&2; exit 2; }
directory=$1
[ "$(uname -s)-$(uname -m)" = "Darwin-arm64" ] || { echo "sccache is pinned for $SCCACHE_TARGET only" >&2; exit 1; }
[ ! -e "$directory" ] || { echo "$directory already exists" >&2; exit 1; }

name="sccache-$SCCACHE_VERSION-$SCCACHE_TARGET"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl --fail --silent --show-error --location --retry 3 --max-time 120 \
  --output "$work/$name.tar.gz" \
  "https://github.com/mozilla/sccache/releases/download/$SCCACHE_VERSION/$name.tar.gz"
echo "$SCCACHE_SHA256  $work/$name.tar.gz" | shasum -a 256 -c - >/dev/null
tar -xzf "$work/$name.tar.gz" -C "$work"
mkdir -p "$directory"
install -m 0755 "$work/$name/sccache" "$directory/sccache"
"$directory/sccache" --version
