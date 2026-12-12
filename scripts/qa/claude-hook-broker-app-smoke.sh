#!/bin/sh
# #1277: with the app open, a real Claude Code that a person started in a
# managed shell, the managed shell upgrade and the shell-to-agent conversion;
# then the converted agent's hook events, through the Host broker. A local
# stand-in answers the Messages API, so the key reaches nothing else. Needs
# `claude` on PATH. macOS builds and opens the app itself. Linux takes the
# installed executable, on a display with a window manager, and also quits the
# app mid-session:
#   claude-hook-broker-app-smoke.sh <installed dure-desktop executable>
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
cd "$repo_root"
port=$(node -e 'const s=require("node:net").createServer();s.listen(0,"127.0.0.1",()=>{process.stdout.write(String(s.address().port));s.close()})')
unset CLAUDE_CODE_OAUTH_TOKEN ANTHROPIC_AUTH_TOKEN CLAUDE_CODE_USE_BEDROCK CLAUDE_CODE_USE_VERTEX
export ANTHROPIC_BASE_URL="http://127.0.0.1:$port"
export ANTHROPIC_API_KEY="qa-no-real-provider-access"
export CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1
export DISABLE_AUTOUPDATER=1
export DURE_QA_HOOK_API_PORT="$port"
HEBBIAN_QA_CLAUDE_BIN=$(command -v claude)
export HEBBIAN_QA_CLAUDE_BIN
export DURE_QA_CLIENT="$repo_root/scripts/qa/claude-hook-broker-app-client.mjs"
export DURE_QA_HOME_SETUP="$repo_root/scripts/qa/claude-hook-broker-app-home-setup.mjs"
[ "$(uname -s)" != Linux ] || exec sh "$repo_root/scripts/qa/linux-package-smoke.sh" "$@"
export DURE_QA_NAME="Claude hook through the Host broker with the app open"
export DURE_QA_ARTIFACT_NAME="claude-hook-broker-app"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
export DURE_QA_WINDOW_PLAN_JSON='[{"label":"main","title":"Dure Claude hook broker QA","url":"index.html","width":1280,"height":820,"x":-4000,"y":-2000,"visible":true,"focus":false,"focusable":false}]'
exec node "$repo_root/scripts/run-with-build-storage.mjs" --wait-minutes 60 qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
