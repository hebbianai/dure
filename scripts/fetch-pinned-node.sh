#!/usr/bin/env bash
# Puts the Node version of .node-version into the CI runner's tool cache, where
# actions/setup-node looks first. The runner images don't have that version, and
# when setup-node's own download stalls, it waits six minutes and then often
# never ends, although its second download worked (#2602).
#
# This download is bounded instead: a stalled one ends after 30 seconds and is
# tried once more. It never fails the job: without the copy, setup-node
# downloads Node itself, as before.
set -Eeuo pipefail

dist=${NODE_DIST_URL:-https://nodejs.org/dist}
attempt_seconds=${NODE_FETCH_SECONDS:-30}

unavailable() {
  echo "::warning::Node was not fetched ahead of setup-node: $1"
  exit 0
}
trap 'unavailable "line $LINENO failed"' ERR

version=$(tr -d '[:space:]' < .node-version)
case "$RUNNER_ARCH" in
  X64) arch=x64 ;;
  ARM64) arch=arm64 ;;
  *) unavailable "no build for $RUNNER_ARCH" ;;
esac
case "$RUNNER_OS" in
  Linux) archive=node-v$version-linux-$arch.tar.gz ;;
  macOS) archive=node-v$version-darwin-$arch.tar.gz ;;
  Windows) archive=node-v$version-win-$arch.zip ;;
  *) unavailable "no build for $RUNNER_OS" ;;
esac

tools=$RUNNER_TOOL_CACHE
temporary=$RUNNER_TEMP
tar=tar
if [ "$RUNNER_OS" = Windows ]; then
  tools=$(cygpath -u "$tools")
  temporary=$(cygpath -u "$temporary")
  # Git's tar reads no zip files; the one in Windows does.
  tar=$(cygpath -u "$SYSTEMROOT")/System32/tar.exe
fi
installed=$tools/node/$version/$arch
if [ -e "$installed.complete" ]; then
  echo "Node $version is already in the tool cache."
  exit 0
fi

work=$(mktemp -d "$temporary/pinned-node.XXXXXX")
trap 'rm -rf -- "${work:?}"' EXIT
cd "$work"
fetch() {
  curl -fsSL --connect-timeout 10 --max-time "$attempt_seconds" --retry 1 --retry-delay 2 --retry-all-errors -o "$2" "$dist/v$version/$1"
}
fetch SHASUMS256.txt sums || unavailable "the checksums could not be downloaded"
fetch "$archive" "$archive" || unavailable "$archive could not be downloaded"
expected=$(awk -v name="$archive" '$2 == name { print $1 }' sums)
actual=$( (sha256sum "$archive" 2> /dev/null || shasum -a 256 "$archive") | awk '{ print $1 }')
[ -n "$expected" ] && [ "$actual" = "$expected" ] || unavailable "$archive does not match its checksum"

mkdir node
"$tar" -xf "$archive" -C node --strip-components 1 || unavailable "$archive could not be unpacked"
mkdir -p "$(dirname "$installed")"
rm -rf -- "${installed:?}"
mv node "$installed"
# setup-node takes a version only with this marker.
touch "$installed.complete"
echo "Node $version is in the tool cache."
