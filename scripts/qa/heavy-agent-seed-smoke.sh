#!/bin/sh
# A heavy user's app, reproduced in a disposable QA environment: hundreds of
# agents, most of them stopped and tens of them working, over several
# projects, Spaces and panes, all started with `dure run` and the QA stand-in
# for Claude (scripts/qa/fake-provider/claude), so no provider account is
# used. The client confirms what the app shows, then leaves it idle and
# records its process family's CPU and wakeups and `dure perf report --json`
# under artifacts/qa/heavy-agent-seed-<proof>/. The window stays off-screen
# and unfocusable. Design reviews can keep the app up afterwards with
# DURE_QA_SEED_HOLD_SECONDS.
#
# Settings (defaults in scripts/qa/lib/heavy-agent-seed-plan.mjs):
#   DURE_QA_SEED_AGENTS (300), DURE_QA_SEED_WORKING (20), DURE_QA_SEED_WAITING (20),
#   DURE_QA_SEED_STOPPED_PANES (12), DURE_QA_SEED_PROJECTS (4), DURE_QA_SEED_SPACES (6),
#   DURE_QA_SEED_CONCURRENCY (4), DURE_QA_SEED_TOOL_SECONDS (20),
#   DURE_QA_SEED_IDLE_WINDOWS (3), DURE_QA_SEED_IDLE_SECONDS (30),
#   DURE_QA_SEED_IDLE_VIEW (spaces|work), DURE_QA_SEED_HOLD_SECONDS (0),
#   DURE_QA_SEED_MAX_FAILED_LAUNCHES (10), DURE_QA_SEED_DEADLINE_MINUTES (60)
# Seeding stops at that many failed launches or at the deadline and reports
# what it seeded and which agents did not register.
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
cd "$repo_root"
# A setting the app cannot hold fails here, before the build.
node --input-type=module -e '
  const { seedConfig } = await import("./scripts/qa/lib/heavy-agent-seed-plan.mjs");
  seedConfig();
'
DURE_QA_SEED_SMOKE_STARTED_AT_MS=$(node -e 'process.stdout.write(String(Date.now()))')
export DURE_QA_SEED_SMOKE_STARTED_AT_MS
DURE_QA_HEAVY_AGENT_SEED_PROOF=$(uuidgen | tr '[:upper:]' '[:lower:]')
export DURE_QA_HEAVY_AGENT_SEED_PROOF
export DURE_QA_CLIENT="scripts/qa/heavy-agent-seed-client.mjs"
export DURE_QA_HOME_SETUP="scripts/qa/heavy-agent-seed-home-setup.mjs"
export DURE_QA_NAME="Heavy agent seed in WKWebView"
export DURE_QA_ARTIFACT_NAME="heavy-agent-seed"
export DURE_QA_UNIQUE_APP_CHANNEL=1
export DURE_QA_LAYER="background"
export SHELL=/bin/zsh
export DURE_QA_WINDOW_URL="index.html?qaHeavyAgentSeed=$DURE_QA_HEAVY_AGENT_SEED_PROOF"
export DURE_QA_WINDOW_PLAN_JSON="[{\"label\":\"main\",\"title\":\"Dure heavy agent seed QA\",\"url\":\"$DURE_QA_WINDOW_URL\",\"width\":1440,\"height\":900,\"x\":-4000,\"y\":-2000,\"visible\":true,\"focus\":false,\"focusable\":false}]"
exec node "$repo_root/scripts/run-with-build-storage.mjs" qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
