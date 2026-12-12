#!/bin/sh
# #1246: the phone connection of an app moves to the backend, with a phone
# paired by an earlier version, and goes on while the app is closed. The app,
# its backend, Hmux and the relay are real; the phone is the phone app's own
# transport with a script (scripts/qa/lib/phone-hub-harness.mjs):
#   cargo build --manifest-path mobile/src-tauri/Cargo.toml --example phone_script
#   cargo build --manifest-path crates/dure-relay/Cargo.toml
# macOS builds and opens the app itself, off screen:
#   phone-hub-backend-smoke.sh <phone_script> <dure-relay>
# Linux takes the installed executable, on an X display with a window manager,
# and the QA fake provider (scripts/qa/fake-provider/claude) as `claude` on the
# login shell's PATH. It keeps its evidence in DURE_LINUX_SMOKE_EVIDENCE when
# that is set (scripts/qa/linux-package-smoke.sh):
#   phone-hub-backend-smoke.sh <phone_script> <dure-relay> <installed dure-desktop executable>
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
cd "$repo_root"
usage="usage: $0 <phone_script> <dure-relay> [installed dure-desktop executable]"
DURE_QA_PHONE=${1:?$usage}
relay=${2:?$usage}
export DURE_QA_PHONE
if [ "$(uname -s)" = Darwin ]; then
  provider="$repo_root/scripts/qa/fake-provider"
  export PATH="$provider:$PATH" DURE_QA_PROVIDER_BIN="$provider"
fi
case "$(claude --version 2>/dev/null || true)" in
  *-dure-qa) ;;
  *)
    echo "the phone hub QA needs the QA fake provider as claude on PATH" >&2
    exit 2
    ;;
esac

# The relay outlives every app and backend of the run.
relay_output=$(mktemp "${TMPDIR:-/tmp}/dure-qa-relay.XXXXXX")
node "$repo_root/scripts/qa/phone-hub-harness.mjs" relay --relay-bin "$relay" >"$relay_output" &
relay_pid=$!
trap 'kill "$relay_pid" 2>/dev/null || true; rm -f "$relay_output"' EXIT
trap 'exit 1' HUP INT TERM
until [ -s "$relay_output" ]; do
  kill -0 "$relay_pid" 2>/dev/null || { echo "the QA relay did not start" >&2; exit 1; }
  sleep 0.1
done
DURE_QA_PHONE_RELAY=$(node -p 'JSON.parse(require("node:fs").readFileSync(process.argv[1], "utf8")).endpoint' "$relay_output")
export DURE_QA_PHONE_RELAY

if [ "$(uname -s)" = Linux ]; then
  export DURE_QA_CLIENT="$repo_root/scripts/qa/phone-hub-backend-client.mjs"
  sh "$repo_root/scripts/qa/linux-package-smoke.sh" "$3"
  exit
fi
export DURE_QA_CLIENT="scripts/qa/phone-hub-backend-client.mjs"
export DURE_QA_HOME_SETUP="scripts/qa/phone-hub-backend-home-setup.mjs"
export DURE_QA_NAME="phone connection in the backend"
export DURE_QA_ARTIFACT_NAME="phone-hub-backend"
# Only the released app's channel hands its phones over. The run's HOME,
# DURE_HOME and discovery root are its own.
export DURE_QA_APP_CHANNEL="stable"
export DURE_QA_LAYER="background"
export DURE_QA_WINDOW_PLAN_JSON='[{"label":"main","title":"Dure phone hub QA","url":"index.html","width":1280,"height":820,"x":-4000,"y":-2000,"visible":true,"focus":false,"focusable":false}]'
node "$repo_root/scripts/run-with-build-storage.mjs" --wait-minutes 60 qa -- sh "$repo_root/scripts/qa/lib/tauri-app-runner.sh"
