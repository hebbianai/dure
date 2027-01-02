#!/bin/sh
# #1402: two Dure apps on one Linux computer, each in disposable roots, take
# the team space end to end through their own windows: both turn team chat on
# in Settings, Ada creates a workspace her app's backend hosts and invites
# Zoe, Zoe joins with the link, Ada admits her at the number both apps show,
# both chat, each turns team chat off and on again, Ada takes Zoe's message
# down, Ada removes Zoe,
# and Zoe's app is left with nothing of the workspace. The apps, their
# backends, Hmux and the relay are real; the relay is this run's own, on
# 127.0.0.1. Both apps are development builds started with
# DURE_QA_TEAM_LINK=1 and DURE_TEAM_QA_KEYS=1, so their keys are files in the
# run's roots and no system prompt is asked.
#
# With DURE_QA_ALERTS=1 it also checks Zoe's team chat alerts after the chat
# (#1631, scripts/qa/lib/team-two-app-alerts.mjs): her app's notifications,
# and their withdrawal (#1937), are logged on its session bus and drawn by
# dunst, which also needs dbus-monitor, dunst, xdotool and ImageMagick's
# import.
#
# With DURE_QA_TEAMMATE=1, run the private-channel invitation from Work
# instead. This needs git, ImageMagick's import and codex on the app's
# login PATH. A local model answers Codex in Ada's disposable home.
#
# Runs on Linux with Xvfb, openbox, dbus-run-session, WebKitWebDriver and
# tauri-driver on PATH (scripts/qa/lib/team-two-app-driver.mjs drives both
# windows over WebDriver):
#   team-two-app-smoke.sh <app tree: bin/dure-desktop, lib/Dure> <dure-relay> <evidence directory>
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
usage="usage: $0 <app tree> <dure-relay> <evidence directory>"
app_tree=${1:?$usage}
relay=${2:?$usage}
evidence=${3:?$usage}
if [ "$(uname -s)" != Linux ]; then
  echo "the two-app team QA runs on Linux only" >&2
  exit 2
fi
tools="tauri-driver WebKitWebDriver xvfb-run openbox dbus-run-session node"
screen=1440x900x24
[ "${DURE_QA_ALERTS:-}" = 1 ] && tools="$tools dbus-monitor dunst xdotool import"
if [ "${DURE_QA_TEAMMATE:-}" = 1 ]; then
  if [ "${DURE_QA_ALERTS:-}" = 1 ] || [ "${DURE_QA_LATENCY:-0}" != 0 ]; then
    echo "run the teammate check separately from the alerts and latency checks" >&2
    exit 2
  fi
  tools="$tools git codex import"
  # WebKit can defer a screenshot indefinitely behind the other app.
  screen=3100x1050x24
fi
for tool in $tools; do
  command -v "$tool" >/dev/null 2>&1 || { echo "missing $tool" >&2; exit 2; }
done
[ -x "$app_tree/bin/dure-desktop" ] || { echo "no app at $app_tree/bin/dure-desktop" >&2; exit 2; }
[ -x "$relay" ] || { echo "no relay at $relay" >&2; exit 2; }
mkdir -p "$evidence"
exec xvfb-run -a -s "-screen 0 $screen" sh -c '
  openbox >/dev/null 2>&1 &
  window_manager=$!
  trap "kill $window_manager 2>/dev/null || true" EXIT
  sleep 1
  node "$@"
' team-two-app "$repo_root/scripts/qa/lib/team-two-app-driver.mjs" "$app_tree" "$relay" "$evidence"
