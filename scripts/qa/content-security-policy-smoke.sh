#!/bin/sh
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
export DURE_QA_CONTENT_SECURITY_POLICY_PROOF=$(uuidgen | tr '[:upper:]' '[:lower:]')
export DURE_QA_CLIENT="scripts/qa/content-security-policy-client.mjs"
export DURE_QA_HOME_SETUP="scripts/qa/content-security-policy-home-setup.mjs"
export DURE_QA_NAME="Desktop Content Security Policy walk-through in WKWebView"
export DURE_QA_ARTIFACT_NAME="content-security-policy"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
export DURE_QA_WINDOW_URL="index.html?qaContentSecurityPolicy=$DURE_QA_CONTENT_SECURITY_POLICY_PROOF"
# The source control window is a secondary window under the same policy; the
# client captures the larger main window.
export DURE_QA_WINDOW_PLAN_JSON="[{\"label\":\"main\",\"title\":\"Dure CSP QA\",\"url\":\"$DURE_QA_WINDOW_URL\",\"width\":1440,\"height\":900,\"x\":-4000,\"y\":-2000,\"visible\":true,\"focus\":false,\"focusable\":false},{\"label\":\"win-source-control\",\"title\":\"Dure CSP QA source control\",\"url\":\"index.html?panel=source-control\",\"width\":980,\"height\":720,\"x\":-4000,\"y\":-1000,\"visible\":true,\"focus\":false,\"focusable\":false}]"
exec node "$repo_root/scripts/run-with-build-storage.mjs" qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
