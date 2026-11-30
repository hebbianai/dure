#!/bin/sh
# Two CLI rehosts of a lead Agent while the app window stays off-screen and
# unfocused (#1097), in the real app (WKWebView, debug build) with disposable
# HOME, DURE_HOME and discovery root. The fake provider stands in for Claude
# Code; no provider account is used.
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
provider="$repo_root/scripts/qa/fake-provider"
export PATH="$provider:$PATH"
export DURE_QA_PROVIDER_BIN="$provider"
export HEBBIAN_QA_PROVIDER_BIN="$provider"
export DURE_QA_CLI_REHOST_WINDOW_PROOF=$(uuidgen | tr '[:upper:]' '[:lower:]')
export DURE_QA_CLIENT="scripts/qa/cli-rehost-window-client.mjs"
export DURE_QA_NAME="CLI rehosts reach an unfocused window"
export DURE_QA_ARTIFACT_NAME="cli-rehost-window"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
export DURE_QA_WINDOW_URL="index.html?qaCliRehostWindow=$DURE_QA_CLI_REHOST_WINDOW_PROOF"
export DURE_QA_WINDOW_PLAN_JSON="[{\"label\":\"main\",\"title\":\"Dure CLI Rehost QA\",\"url\":\"$DURE_QA_WINDOW_URL\",\"width\":1280,\"height\":820,\"x\":-4000,\"y\":-2000,\"visible\":true,\"focus\":false,\"focusable\":false}]"
exec node "$repo_root/scripts/run-with-build-storage.mjs" qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
