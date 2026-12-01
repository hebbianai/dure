#!/bin/sh
# A lead Agent's workers across three rehosts and a lost Run parent (#1054),
# in the real app (WKWebView, debug build) with disposable HOME, DURE_HOME
# and discovery root. The fake provider stands in for Claude Code; no
# provider account is used. The window stays off-screen and unfocusable.
# DURE_QA_AGENT_LEAD_STAGE=before runs the same steps and expects the workers
# to stay at the top level, for a checkout without the Run parent sync.
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
provider="$repo_root/scripts/qa/fake-provider"
export PATH="$provider:$PATH"
export DURE_QA_PROVIDER_BIN="$provider"
export HEBBIAN_QA_PROVIDER_BIN="$provider"
export DURE_QA_AGENT_LEAD_PROOF=$(uuidgen | tr '[:upper:]' '[:lower:]')
stage=${DURE_QA_AGENT_LEAD_STAGE:-after}
export DURE_QA_AGENT_LEAD_STAGE="$stage"
export DURE_QA_CLIENT="scripts/qa/agent-lead-client.mjs"
export DURE_QA_NAME="Agent lead nesting across rehosts in WKWebView"
export DURE_QA_ARTIFACT_NAME="agent-lead"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
export DURE_QA_WINDOW_URL="index.html?qaAgentLead=$DURE_QA_AGENT_LEAD_PROOF&stage=$stage"
export DURE_QA_WINDOW_PLAN_JSON="[{\"label\":\"main\",\"title\":\"Dure Agent Lead QA\",\"url\":\"$DURE_QA_WINDOW_URL\",\"width\":1280,\"height\":820,\"x\":-4000,\"y\":-2000,\"visible\":true,\"focus\":false,\"focusable\":false}]"
exec node "$repo_root/scripts/run-with-build-storage.mjs" qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
