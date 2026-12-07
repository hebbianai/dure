#!/bin/sh
# #1246: the phone connection of an installed Linux app moves to the backend,
# with a phone paired by an earlier version, and goes on while the app is
# closed. On an X display with a window manager and the QA fake provider
# (scripts/qa/fake-provider/claude) as `claude` on PATH:
#   phone-hub-backend-smoke.sh <installed dure-desktop executable> <qa-phone>
# qa-phone is the example of crates/dure-app/phone-hub:
#   cargo build -p dure-phone-hub --example qa-phone --features test-support
set -eu
repo_root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
case "$(claude --version 2>/dev/null || true)" in
  *-dure-qa) ;;
  *)
    echo "the phone hub QA needs the QA fake provider as claude on PATH" >&2
    exit 2
    ;;
esac
DURE_QA_PHONE=${2:?usage: $0 <installed dure-desktop executable> <qa-phone>}
export DURE_QA_PHONE
export DURE_QA_CLIENT="$repo_root/scripts/qa/phone-hub-backend-client.mjs"
exec sh "$repo_root/scripts/qa/linux-package-smoke.sh" "$1"
