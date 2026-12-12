#!/bin/sh
# Before a macOS release is published, start its final signed and notarized
# app the two ways people get it, and require each to reach a running app
# (macos-package-smoke.sh). An app whose provisioning profile the system
# refuses is stopped at launch and can't update itself (#1441).
#   1. A fresh install from the DMG, in an empty home.
#   2. An update from the release people have now. That release starts first
#      in a home of its own. Its bundle is then exchanged for this release's
#      the way the updater does it: the archive unpacked beside the app, then
#      the two bundles swapped. This release then starts on the earlier one's
#      data, with that release's backend and Hmux processes still running.
#      The CLI install and backend it finds are the earlier release's, so here
#      its own window and the 20 s it stays up are what it must reach.
# The system checks the signature and the profile at every start. Gatekeeper's
# first-open confirmation of a quarantined download needs a click, so it stays
# in the operator's acceptance.
#
# usage: macos-release-launch-check.sh <assets directory> <previous archive URL>
#   The assets directory holds this release's Dure_*.dmg and Dure.app.tar.gz.
#   DURE_MACOS_SMOKE_EVIDENCE  directory for each scenario's evidence
set -eu

assets=${1:-}
previous=${2:-}
if [ ! -d "$assets" ] || [ -z "$previous" ]; then
  echo "usage: $0 <assets directory> <previous archive URL>" >&2
  exit 2
fi
here=$(cd "$(dirname "$0")" && pwd -P)
smoke="$here/macos-package-smoke.sh"
evidence=${DURE_MACOS_SMOKE_EVIDENCE:-}
# The work directory is named in no command line of this script, so stopping
# the processes that name it never reaches this script or its caller.
work=$(cd "$(mktemp -d "${TMPDIR:-/tmp}/dure-launch-check.XXXXXX")" && pwd -P)
mount="$work/mount"

cleanup() {
  hdiutil detach "$mount" -quiet 2>/dev/null || true
  [ ! -d "$work/update/roots" ] || sh "$smoke" --stop "$work/update/roots"
  rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

scenario_evidence() {
  [ -z "$evidence" ] || echo "$evidence/$1"
}

set -- "$assets"/Dure_*.dmg
[ "$#" -eq 1 ] && [ -f "$1" ] || { echo "expected one Dure_*.dmg in $assets" >&2; exit 1; }
dmg=$1
archive="$assets/Dure.app.tar.gz"
[ -f "$archive" ] || { echo "no Dure.app.tar.gz in $assets" >&2; exit 1; }

echo "== Fresh install from $(basename "$dmg")"
mkdir -p "$mount" "$work/fresh"
hdiutil attach -nobrowse -readonly -noautoopen -mountpoint "$mount" "$dmg" >/dev/null
ditto "$mount/Dure.app" "$work/fresh/Dure.app"
hdiutil detach "$mount" -quiet
DURE_MACOS_SMOKE_EVIDENCE=$(scenario_evidence fresh-dmg) sh "$smoke" "$work/fresh/Dure.app"
expected=$(plutil -extract CFBundleShortVersionString raw -o - "$work/fresh/Dure.app/Contents/Info.plist")

echo "== Update from the release people have now"
mkdir -p "$work/update/installed" "$work/update/staged"
curl -fsSL --retry 3 -o "$work/update/previous.tar.gz" "$previous"
tar -xzf "$work/update/previous.tar.gz" -C "$work/update/installed"
DURE_MACOS_SMOKE_ROOT="$work/update/roots" DURE_MACOS_SMOKE_EVIDENCE=$(scenario_evidence update-before) \
  sh "$smoke" "$work/update/installed/Dure.app"
tar -xzf "$archive" -C "$work/update/staged"
mv "$work/update/installed/Dure.app" "$work/update/staged/previous.app"
mv "$work/update/staged/Dure.app" "$work/update/installed/Dure.app"
updated=$(plutil -extract CFBundleShortVersionString raw -o - "$work/update/installed/Dure.app/Contents/Info.plist")
[ "$updated" = "$expected" ] || { echo "the update installed $updated, not $expected" >&2; exit 1; }
DURE_MACOS_SMOKE_ROOT="$work/update/roots" DURE_MACOS_SMOKE_EVIDENCE=$(scenario_evidence update-after) \
  sh "$smoke" "$work/update/installed/Dure.app"

echo "Dure $expected started from a fresh DMG install and as an update on macOS $(sw_vers -productVersion)."
