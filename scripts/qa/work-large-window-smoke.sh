#!/bin/sh
# One lead started with `dure run` into a Space other than the one shown, in
# the real app (WKWebView, debug build) with disposable HOME, DURE_HOME and
# discovery root. Opening and closing its large window from the Work view,
# or from the Spaces deck, must leave the main window where it was (#1197).
# The fake provider stands in for Claude Code; no provider account is used.
# Every window stays off-screen and unfocusable.
#
# DURE_QA_WORK_LARGE_WINDOW_STAGE=before expects the old behaviour instead
# (closing switched to the lead's Space), for before/after evidence. Add
# DURE_QA_WORK_LARGE_WINDOW_AFTER_SOURCES=<absolute directory laid out like
# the repository> to run the after stage on those files in the same app run.
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
provider="$repo_root/scripts/qa/fake-provider"
export PATH="$provider:$PATH"
export DURE_QA_PROVIDER_BIN="$provider"
export HEBBIAN_QA_PROVIDER_BIN="$provider"
export DURE_QA_WORK_LARGE_WINDOW_PROOF=$(uuidgen | tr '[:upper:]' '[:lower:]')
export DURE_QA_WORK_LARGE_WINDOW_STAGE="${DURE_QA_WORK_LARGE_WINDOW_STAGE:-after}"
export DURE_QA_CLIENT="scripts/qa/work-large-window-client.mjs"
export DURE_QA_NAME="Work view large window keeps the main window in WKWebView"
export DURE_QA_ARTIFACT_NAME="work-large-window"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
export DURE_QA_WINDOW_URL="index.html?qaWorkLargeWindow=$DURE_QA_WORK_LARGE_WINDOW_PROOF"
export DURE_QA_WINDOW_PLAN_JSON="[{\"label\":\"main\",\"title\":\"Dure Work Large Window QA\",\"url\":\"$DURE_QA_WINDOW_URL\",\"width\":1280,\"height\":820,\"x\":-4000,\"y\":-2000,\"visible\":true,\"focus\":false,\"focusable\":false}]"
exec node "$repo_root/scripts/run-with-build-storage.mjs" qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
