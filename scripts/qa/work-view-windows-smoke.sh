#!/bin/sh
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
# `before` runs the same windows on a base frontend, for comparison.
stage=${DURE_QA_WORK_VIEW_WINDOWS_STAGE:-after}
export DURE_QA_WORK_VIEW_WINDOWS_STAGE="$stage"
export DURE_QA_WORK_VIEW_WINDOWS_PROOF=$(uuidgen | tr '[:upper:]' '[:lower:]')
export DURE_QA_CLIENT="scripts/qa/work-view-windows-client.mjs"
export DURE_QA_HOME_SETUP="scripts/qa/work-view-windows-home-setup.mjs"
export DURE_QA_NAME="Work view in a desktop window in WKWebView"
export DURE_QA_ARTIFACT_NAME="work-view-windows"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
query="qaWorkViewWindows=$DURE_QA_WORK_VIEW_WINDOWS_PROOF&stage=$stage"
export DURE_QA_WINDOW_URL="index.html?$query"
# The main window observes the Host; the larger desktop window, the one the
# client captures, shows the Work view.
export DURE_QA_WINDOW_PLAN_JSON="[{\"label\":\"main\",\"title\":\"Dure Work Windows QA\",\"url\":\"$DURE_QA_WINDOW_URL\",\"width\":960,\"height\":640,\"x\":-4000,\"y\":-2000,\"visible\":true,\"focus\":false,\"focusable\":false},{\"label\":\"win-1-1\",\"title\":\"Dure Work Windows QA Desktop\",\"url\":\"index.html?desktop=qa-work-windows&$query\",\"width\":1280,\"height\":820,\"x\":-6000,\"y\":-2000,\"visible\":true,\"focus\":false,\"focusable\":false}]"
exec node "$repo_root/scripts/run-with-build-storage.mjs" qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
