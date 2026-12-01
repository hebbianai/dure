#!/bin/sh
# Two leads started with `dure run --name` and one Run without a name in one
# project of the real app (WKWebView, debug build) with disposable HOME,
# DURE_HOME and discovery root. The fake provider stands in for Claude Code;
# no provider account is used. Every window stays off-screen and unfocusable.
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
provider="$repo_root/scripts/qa/fake-provider"
export PATH="$provider:$PATH"
export DURE_QA_PROVIDER_BIN="$provider"
export HEBBIAN_QA_PROVIDER_BIN="$provider"
export DURE_QA_RUN_NAME_TITLES_PROOF=$(uuidgen | tr '[:upper:]' '[:lower:]')
export DURE_QA_CLIENT="scripts/qa/run-name-titles-client.mjs"
export DURE_QA_NAME="Run name titles in WKWebView"
export DURE_QA_ARTIFACT_NAME="run-name-titles"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
export DURE_QA_WINDOW_URL="index.html?qaRunNameTitles=$DURE_QA_RUN_NAME_TITLES_PROOF"
export DURE_QA_WINDOW_PLAN_JSON="[{\"label\":\"main\",\"title\":\"Dure Run Name QA\",\"url\":\"$DURE_QA_WINDOW_URL\",\"width\":1280,\"height\":820,\"x\":-4000,\"y\":-2000,\"visible\":true,\"focus\":false,\"focusable\":false}]"
exec node "$repo_root/scripts/run-with-build-storage.mjs" qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
