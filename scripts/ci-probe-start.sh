#!/bin/sh
# Experiment branch only, never for main (#1598): adds --timings to every cargo
# build, test, check and clippy of this job, and samples CPU use every 5 s.
set -eu
probe="$RUNNER_TEMP/probe"
mkdir -p "$probe/bin"
real="$(command -v cargo)"
cat > "$probe/bin/cargo" <<SHIM
#!/bin/sh
case "\${1:-}" in
  build|test|check|clippy) sub="\$1"; shift; exec "$real" "\$sub" --timings "\$@" ;;
esac
exec "$real" "\$@"
SHIM
chmod 755 "$probe/bin/cargo"
echo "$probe/bin" >> "$GITHUB_PATH"
{ sysctl -n hw.ncpu hw.memsize machdep.cpu.brand_string 2>/dev/null || nproc; } > "$probe/machine.txt"
nohup sh -c 'while :; do printf "%s " "$(date -u +%H:%M:%S)"; top -l 2 -s 1 -n 0 | grep "CPU usage" | tail -1; sleep 4; done' > "$probe/cpu.log" 2>&1 &
echo "$!" > "$probe/sampler.pid"
