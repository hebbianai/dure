#!/bin/bash
# package.sh FOLDER: the folder holds an unpacked Dure package. Starts a Claude Chat from the dure inside it.
set -euo pipefail; umask 022
Q=$RUNNER_TEMP/qa; mkdir -p "$Q/pack" "$Q/providers"
C=$(find "$1" -type d -name dure-cli -path '*esources*' | head -1); echo "## the package's command line: $C"; ls -la "$C" "$C/current/" | head -20
cp -a "$C" "$Q/pack/dure-cli"; chmod -R go-w "$Q/pack"; B=$(cd "$Q/pack/dure-cli/current/bin" && pwd -P)
echo "## its Node: $("$B/node" --version), libuv $("$B/node" -p process.versions.uv)"; if [ "$(uname)" = Darwin ]; then codesign -dv "$B/node" 2>&1 | grep -E "Authority|flags|Signature" || true; fi
npm install --no-audit --no-fund --loglevel=error --prefix "$Q/providers" @anthropic-ai/claude-code; "$Q/providers/node_modules/.bin/claude" --version
mkdir -m 700 "$Q/runtime"; DURE_HOME=$Q/runtime "$B/node" "$B/dure.mjs" --version; DURE_HOME=$Q/runtime "$B/node" "$B/dure.mjs" backend prepare | tail -2
PACKAGE_ONLY=1 DURE_QA_CLAUDE_BIN=$Q/providers/node_modules/.bin/claude DURE_QA_CLAUDE_CHAT_RUNTIME=$Q/runtime DURE_QA_OUT=$Q/out node probe/answers.mjs "$Q/pack" | cut -c1-260
