#!/usr/bin/env bash
# The account-switch acceptance run (#2675) as its release check runs it, in
# disposable containers: network only while Claude Code, Codex and the Claude
# Chat runtime are installed, none while the cases run.
#
# Usage: scripts/qa/account-switch-acceptance-container.sh <Dure_backend_*_linux_x86_64.tar.gz> <work folder> [case...]
#   The work folder must not exist yet. It ends up holding the unpacked bundle,
#   the providers, the runtime and runs/: installed.json (the versions npm
#   installed), results.json and each case's records.
# Reads DURE_QA_CLAUDE_VERSION and DURE_QA_CODEX_VERSION (npm versions or tags,
# default latest) and DURE_QA_IMAGE (default the pinned Node image below).
# DURE_QA_RUN names another run of scripts/qa on the same bundle, such as
# chat-restart-smoke.mjs or lost-connection-smoke.mjs (default
# account-switch-acceptance.mjs).
# Needs Docker. Exits as the run does: 0 only when every case passed.
set -euo pipefail
umask 022

bundle=$(realpath "${1:?usage: account-switch-acceptance-container.sh <backend bundle> <work folder> [case...]}")
work=${2:?usage: account-switch-acceptance-container.sh <backend bundle> <work folder> [case...]}
shift 2
repo=$(cd "$(dirname "$0")/../.." && pwd)
# The repository's Node version (.node-version), on Debian with git and openssl.
image=${DURE_QA_IMAGE:-node:24.24.0-bookworm@sha256:94e2ee3f505eff24c7ce2b866a6df9285f9652c42c9beefd1070ec3effc13e1f}

mkdir "$work"
work=$(realpath "$work")
mkdir "$work/bundle" "$work/runs"
# The Dure home that keeps the runtime, as Dure makes one: only its user reads it.
mkdir -m 700 "$work/claude-runtime"
tar -xzf "$bundle" -C "$work/bundle"
chmod -R go-w "$work/bundle"

# Every container runs as this user, named qa with home /tmp, whatever its
# uid: tools that look the user up find it on a runner as on a workstation.
uid=$(id -u)
docker run --rm "$image" cat /etc/passwd | awk -F: -v uid="$uid" '$3 != uid' > "$work/passwd"
echo "qa:x:$uid:$(id -g):QA:/tmp:/bin/bash" >> "$work/passwd"

container() {
  docker run --rm --init --user "$uid:$(id -g)" -e HOME=/tmp -v "$work/passwd:/etc/passwd:ro" -v "$work:/work" "$@"
}

echo "Installing Claude Code and Codex from npm" >&2
container -e NPM_CONFIG_UPDATE_NOTIFIER=false "$image" npm install --no-audit --no-fund --loglevel=error --prefix /work/providers \
  "@anthropic-ai/claude-code@${DURE_QA_CLAUDE_VERSION:-latest}" "@openai/codex@${DURE_QA_CODEX_VERSION:-latest}" >&2
container "$image" node -e '
  const fs = require("node:fs");
  const version = (name) => JSON.parse(fs.readFileSync(`/work/providers/node_modules/${name}/package.json`, "utf8")).version;
  fs.writeFileSync("/work/runs/installed.json", JSON.stringify({ claude: version("@anthropic-ai/claude-code"), codex: version("@openai/codex") }));
'
echo "Installing the Claude Chat runtime the bundle pins" >&2
container -e DURE_HOME=/work/claude-runtime "$image" \
  /work/bundle/dure-cli/current/bin/node /work/bundle/dure-cli/current/bin/dure.mjs backend prepare >&2

container --network none -v "$repo:/src:ro" -w /src \
  -e DURE_QA_CLAUDE_BIN=/work/providers/node_modules/.bin/claude \
  -e DURE_QA_CODEX_BIN=/work/providers/node_modules/.bin/codex \
  -e DURE_QA_CLAUDE_CHAT_RUNTIME=/work/claude-runtime -e DURE_QA_OUT=/work/runs \
  "$image" node "scripts/qa/${DURE_QA_RUN:-account-switch-acceptance.mjs}" /work/bundle "$@"
