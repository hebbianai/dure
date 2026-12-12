#!/bin/sh
set -eu
# A real Claude Code agent at its idle prompt takes a screenshot pasted and a
# log dropped into the Work detail's composer, sent with a line of text: the
# files are saved where its session reads them and its next request names
# them (#1198).
export DURE_QA_WORK_COMPOSER_QUEUE_SCENARIO="attachments"
export DURE_QA_NAME="A terminal agent's Work composer sends pasted and dropped files in WKWebView"
exec sh "$(CDPATH= cd -- "$(dirname "$0")" && pwd)/work-composer-queue-smoke.sh"
