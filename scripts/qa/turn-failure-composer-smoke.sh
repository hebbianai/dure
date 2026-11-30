#!/bin/sh
set -eu
# A real Claude Code agent's turn ends on an API error: the stand-in API drops
# the connection, as when the network or DNS fails, and Claude Code retries
# nothing here. The Work detail's composer stays open, and the message the
# person sends from it continues the conversation (#1035).
export DURE_QA_WORK_COMPOSER_QUEUE_SCENARIO="turn-failure"
export CLAUDE_CODE_MAX_RETRIES=0
export DURE_QA_NAME="A turn that ended on an API error takes the next message from the Work detail in WKWebView"
exec sh "$(CDPATH= cd -- "$(dirname "$0")" && pwd)/work-composer-queue-smoke.sh"
