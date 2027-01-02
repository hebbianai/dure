#!/bin/bash
# nodeswap.sh OLD_BUNDLE NEW_BUNDLE: an older release's backend is killed; does the new command line start it again? Throwaway (#1954).
set -u
old=$1/current/bin; new=$2/current/bin
export HOME; HOME=$(mktemp -d); chmod 700 "$HOME"; export HMUX_DISCOVERY_ROOT=$HOME/hmux DURE_HOME=$HOME/.dure SHELL=/bin/bash; mkdir -m 700 "$HMUX_DISCOVERY_ROOT" "$DURE_HOME"; unset NODE_OPTIONS
o() { "$old/node" "$old/dure.mjs" "$@"; }; n() { "$new/node" "$new/dure.mjs" "$@"; }
echo "## old node $("$old/node" --version), new node $("$new/node" --version)"
o backend reconcile --json > "$HOME/first.json" 2>&1; echo "## old reconcile ended $?"
served() { pgrep -u "$(id -u)" -f "serve --home $DURE_HOME" | head -1; }
pid=$(served); echo "## old backend $pid: $(tr '\0' ' ' < /proc/$pid/cmdline | grep -oE -- '--claude-node-bin [^ ]*')"
[ "${pid:-0}" -gt 1 ] || { cat "$HOME/first.json"; exit 1; }
kill -9 "$pid"; sleep 1; echo "## after the kill: '$(served)'"
n backend reconcile --json > "$HOME/second.json" 2> "$HOME/second.err"; code=$?
echo "## new reconcile ended $code: $(cat "$HOME/second.json" "$HOME/second.err" | tr '\n' ' ' | cut -c1-600)"
pid=$(served); [ "${pid:-0}" -gt 1 ] && { echo "## backend now $pid: $(tr '\0' ' ' < /proc/$pid/cmdline | cut -c1-120) $(tr '\0' ' ' < /proc/$pid/cmdline | grep -oE -- '--claude-node-bin [^ ]*')"; kill "$pid"; }
exit $code
