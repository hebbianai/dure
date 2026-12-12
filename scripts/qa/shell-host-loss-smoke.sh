#!/bin/sh
# #1334, #1340: a managed or standalone shell whose Host dies while the app is
# open restarts in its pane by itself. macOS builds and opens the app itself.
# Linux takes the installed executable, on a display with a window manager:
#   shell-host-loss-smoke.sh <installed dure-desktop executable>
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
cd "$repo_root"
export DURE_QA_CLIENT="$repo_root/scripts/qa/shell-host-loss-client.mjs"
[ "$(uname -s)" != Linux ] || exec sh "$repo_root/scripts/qa/linux-package-smoke.sh" "$@"
export DURE_QA_NAME="Shell restart after its Host dies"
export DURE_QA_ARTIFACT_NAME="shell-host-loss"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
export DURE_QA_WINDOW_PLAN_JSON='[{"label":"main","title":"Dure shell Host loss QA","url":"index.html","width":1280,"height":820,"x":-4000,"y":-2000,"visible":true,"focus":false,"focusable":false}]'
exec node "$repo_root/scripts/run-with-build-storage.mjs" qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
