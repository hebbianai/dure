#!/bin/sh
# #1588: two Claude agents lose their Hosts while the app is open, as in a
# reboot, one in a pane that shows its terminal and one in a pane so small it
# shows its status card. Both come back by themselves, and neither pane goes on
# saying Recovering. `claude` on PATH must be the QA stand-in
# (scripts/qa/fake-provider/claude). macOS builds and opens the app itself.
# Linux takes the installed executable, on a display with a window manager:
#   agent-host-loss-smoke.sh <installed dure-desktop executable>
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
cd "$repo_root"
# Never start a real provider with whatever account the caller has.
case "$(claude --version 2>/dev/null || true)" in
  *-dure-qa) ;;
  *) echo "this smoke needs the QA stand-in as claude on PATH" >&2; exit 2 ;;
esac
export DURE_QA_CLIENT="$repo_root/scripts/qa/agent-host-loss-client.mjs"
[ "$(uname -s)" != Linux ] || exec sh "$repo_root/scripts/qa/linux-package-smoke.sh" "$@"
export DURE_QA_NAME="Agent restart after its Host dies"
export DURE_QA_ARTIFACT_NAME="agent-host-loss"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
export DURE_QA_WINDOW_PLAN_JSON='[{"label":"main","title":"Dure agent Host loss QA","url":"index.html","width":1440,"height":900,"x":-4000,"y":-2000,"visible":true,"focus":false,"focusable":false}]'
exec node "$repo_root/scripts/run-with-build-storage.mjs" qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
