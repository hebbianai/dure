#!/bin/sh
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
# `before` labels a run on a base frontend; every stage measures the same way.
stage=${DURE_QA_CONVERSATION_RHYTHM_STAGE:-after}
export DURE_QA_CONVERSATION_RHYTHM_STAGE="$stage"
export DURE_QA_CONVERSATION_RHYTHM_PROOF=$(uuidgen | tr '[:upper:]' '[:lower:]')
export DURE_QA_CLIENT="scripts/qa/conversation-rhythm-client.mjs"
export DURE_QA_HOME_SETUP="scripts/qa/conversation-rhythm-home-setup.mjs"
export DURE_QA_NAME="Conversation rhythm in WKWebView"
export DURE_QA_ARTIFACT_NAME="conversation-rhythm"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
export DURE_QA_WINDOW_URL="index.html?qaConversationRhythm=$DURE_QA_CONVERSATION_RHYTHM_PROOF"
export DURE_QA_WINDOW_PLAN_JSON="[{\"label\":\"main\",\"title\":\"Dure Conversation Rhythm QA\",\"url\":\"$DURE_QA_WINDOW_URL\",\"width\":1280,\"height\":820,\"x\":-4000,\"y\":-2000,\"visible\":true,\"focus\":false,\"focusable\":false}]"
exec node "$repo_root/scripts/run-with-build-storage.mjs" qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
