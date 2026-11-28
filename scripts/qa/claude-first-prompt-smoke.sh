#!/bin/sh
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
# A real Claude Code agent starts with a brief against a local stand-in for
# the Messages API; its key reaches nothing else. The brief carries a marker
# no other process line holds, so `pgrep -f` finds it only on a command line
# that carries the brief (#865).
port=$(node -e 'const s=require("node:net").createServer();s.listen(0,"127.0.0.1",()=>{process.stdout.write(String(s.address().port));s.close()})')
unset CLAUDE_CODE_OAUTH_TOKEN ANTHROPIC_AUTH_TOKEN CLAUDE_CODE_USE_BEDROCK CLAUDE_CODE_USE_VERTEX
export ANTHROPIC_BASE_URL="http://127.0.0.1:$port"
export ANTHROPIC_API_KEY="qa-no-real-provider-access"
export CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1
export DISABLE_AUTOUPDATER=1
export DURE_QA_CLAUDE_FIRST_PROMPT_API_PORT="$port"
export DURE_QA_CLAUDE_FIRST_PROMPT_PROOF=$(uuidgen | tr '[:upper:]' '[:lower:]')
export DURE_QA_CLAUDE_FIRST_PROMPT_MARKER=$(uuidgen | tr '[:upper:]' '[:lower:]')
export DURE_QA_CLIENT="scripts/qa/claude-first-prompt-client.mjs"
export DURE_QA_HOME_SETUP="scripts/qa/claude-first-prompt-home-setup.mjs"
export DURE_QA_NAME="A Claude agent's brief stays off its command line"
export DURE_QA_ARTIFACT_NAME="claude-first-prompt"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
export DURE_QA_WINDOW_URL="index.html?qaClaudeFirstPrompt=$DURE_QA_CLAUDE_FIRST_PROMPT_PROOF"
export DURE_QA_WINDOW_PLAN_JSON="[{\"label\":\"main\",\"title\":\"Dure Claude First Prompt QA\",\"url\":\"$DURE_QA_WINDOW_URL\",\"width\":1280,\"height\":820,\"x\":-4000,\"y\":-2000,\"visible\":true,\"focus\":false,\"focusable\":false}]"
exec node "$repo_root/scripts/run-with-build-storage.mjs" qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
