#!/bin/sh
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
export DURE_QA_LAUNCH_FEATURES_PROOF=$(uuidgen | tr '[:upper:]' '[:lower:]')
export DURE_QA_PROVIDER_BIN="$repo_root/scripts/qa/fake-provider"
export HEBBIAN_QA_PROVIDER_BIN="$DURE_QA_PROVIDER_BIN"
export PATH="$DURE_QA_PROVIDER_BIN:$PATH"
export DURE_QA_CLIENT="scripts/qa/launch-features-settings-client.mjs"
export DURE_QA_NAME="Settings Code Mode switch and Claude launches in WKWebView"
export DURE_QA_ARTIFACT_NAME="launch-features"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
export DURE_QA_WINDOW_URL="index.html?qaLaunchFeatureSettings=$DURE_QA_LAUNCH_FEATURES_PROOF"
export DURE_QA_WINDOW_PLAN_JSON="[{\"label\":\"main\",\"title\":\"Dure Launch Features QA\",\"url\":\"$DURE_QA_WINDOW_URL\",\"width\":1280,\"height\":860,\"x\":-4000,\"y\":-2000,\"visible\":true,\"focus\":false,\"focusable\":false}]"
exec node "$repo_root/scripts/run-with-build-storage.mjs" qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
