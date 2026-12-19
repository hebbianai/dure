#!/bin/bash
# On the build VM: rehearses drive.mjs with the published Linux app.
#   rehearse.sh up            one container with the app and the emulated Host
#   rehearse.sh run <name> [parts] [app]   one pass of the driver in it, in the background
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd -P)
base=$HOME/dure-linux/qa-2149
container=dure-qa-2149-host
case ${1:-} in
  up)
    mkdir -p "$base/cache" "$base/work"
    echo "${QA_ORIGIN:?the worktree this belongs to}" >"$base/.origin"
    image=$(docker images --format '{{.Repository}}:{{.Tag}}' | grep '^dure-vm-cargo:' | head -1)
    docker build -q -t dure-qa-2149 --build-arg "BASE=$image" - <"$here/Dockerfile"
    docker run -d --init --name "$container" --label dure-qa=2149 -u "$(id -u):$(id -g)" \
      --cpus 6 --memory 8g --shm-size=1g --add-host dure-relay.fly.dev:127.0.0.1 \
      -v "$here:/qa:ro" -v "$base/work:/work" -v "$base/cache:/cache" \
      -e QA_CACHE=/cache -e HOME=/tmp/outer -e USER=qa -e XDG_RUNTIME_DIR=/tmp/runtime dure-qa-2149 bash -c '
        mkdir -p /tmp/outer && mkdir -m 700 /tmp/runtime
        bash /qa/setup.sh v0.2.147 /work >/work/setup.log 2>&1; echo "setup exited $?" >>/work/setup.log
        exec sleep infinity' >/dev/null
    ;;
  run)
    name=${2:?run name}
    docker exec "$container" sh -c 'mkdir -p "/work/$1/shots" && ln -sfn "/work/$2" "/work/$1/app" && ln -sfn /work/host "/work/$1/host" && install -m 755 /qa/gui-linux.py "/work/$1/gui"' sh "$name" "${4:-app}"
    docker exec -d -e RUN="/work/$name" -e PARTS="${3:-}" "$container" bash -c '
      dbus-run-session -- xvfb-run -a -s "-screen 0 1600x1000x24" bash -c "openbox >/dev/null 2>&1 & sleep 3; exec node /qa/drive.mjs $RUN $PARTS" >"$RUN/run.log" 2>&1
      echo "driver exited $?" >>"$RUN/run.log"'
    ;;
  *) echo "usage: rehearse.sh up | run <name>" >&2; exit 2 ;;
esac
