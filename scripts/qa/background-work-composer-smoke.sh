#!/bin/sh
set -eu
# A real Claude Code agent ends its turn with a command it started still
# running in the background, then ends a later turn while it still runs and
# reports itself done. The Work detail's composer stays open both times, and
# each message the person sends from it goes in as a new prompt (#1203).
export DURE_QA_WORK_COMPOSER_QUEUE_SCENARIO="background-work"
export DURE_QA_NAME="A Claude Code agent with only background work left takes messages from the Work detail in WKWebView"
exec sh "$(CDPATH= cd -- "$(dirname "$0")" && pwd)/work-composer-queue-smoke.sh"
