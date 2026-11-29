#!/bin/sh
set -eu
# A real Claude Code agent opens a dialog only its own program status reports
# ("Auto mode can't check actions…" behind the stand-in API). The Work view
# shows it as the agent's wait for the person until it is answered (#882).
export DURE_QA_WORK_COMPOSER_QUEUE_SCENARIO="terminal-dialog"
export DURE_QA_NAME="A program-reported dialog reads as a person-wait in WKWebView"
exec sh "$(CDPATH= cd -- "$(dirname "$0")" && pwd)/work-composer-queue-smoke.sh"
