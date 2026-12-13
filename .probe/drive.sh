#!/bin/bash
# Scratch probe for #1799: on a hosted macOS runner, start the probe the ways
# the Dure backend can be started and see whether the system's
# LocalAuthentication prompt appears. Each prompt is cancelled by the probe.
set -u
out="$PWD/out"
mkdir -p "$out"
uid=$(id -u)
# The same program three times: as it is, and with an Info.plist embedded in
# its __TEXT,__info_plist section that names it "Dure" (once with only the
# names, once also with a bundle identifier, in case the system needs one).
plist() { # file, extra keys
  cat > "$1" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Dure</string>
  <key>CFBundleDisplayName</key><string>Dure</string>$2
</dict></plist>
PLIST
}
mkdir -p "$out/plain" "$out/named" "$out/named-id"
plist "$out/named.plist" ""
plist "$out/named-id.plist" "
  <key>CFBundleIdentifier</key><string>dure-control-plane</string>"
swiftc -O .probe/la-probe.swift -o "$out/plain/dure-control-plane"
for variant in named named-id; do
  swiftc -O .probe/la-probe.swift -o "$out/$variant/dure-control-plane" \
    -Xlinker -sectcreate -Xlinker __TEXT -Xlinker __info_plist -Xlinker "$out/$variant.plist"
done
for variant in plain named named-id; do
  {
    echo "== $variant"
    otool -s __TEXT __info_plist "$out/$variant/dure-control-plane" | head -3
    codesign -dv "$out/$variant/dure-control-plane" 2>&1 | grep -E "Identifier|Info.plist"
  } >> "$out/binaries.txt" 2>&1
done
reason="allow messages from agents on build.example.test (port 22, user dure_runner) to reach agents on this Mac"

{
  sw_vers
  echo "job shell pid $$"
  launchctl print "pid/$$" | grep -E "asid"
  launchctl print "gui/$uid" | grep -E "session =|asid" | head -3
  who
} > "$out/context.txt" 2>&1

# Waits until the probe logged its exit, up to 60 seconds.
finished() {
  for _ in $(seq 60); do
    grep -q "exit$" "$1" 2>/dev/null && return 0
    sleep 1
  done
  echo "the probe did not finish" >> "$1"
}

# The prompt's window, and which system processes are up, while it waits.
capture() {
  sleep 6
  screencapture -x "$out/$1.png" 2>> "$out/context.txt"
  ps -A -o pid,ppid,command | grep -E "coreautha|coreauthd|SecurityAgent" | grep -v grep > "$out/$1-processes.txt"
}

agent() { # label domain session-type
  cat > "$HOME/Library/LaunchAgents/dev.probe.la-1799-$1.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>dev.probe.la-1799-$1</string>
  <key>ProgramArguments</key><array>
    <string>$out/plain/dure-control-plane</string><string>$1</string><string>interactive</string>
    <string>20</string><string>$reason</string>
  </array>
  <key>EnvironmentVariables</key><dict><key>PROBE_LOG</key><string>$out/$1.txt</string></dict>
  <key>LimitLoadToSessionType</key><string>$3</string>
  <key>RunAtLoad</key><true/>
</dict></plist>
PLIST
  launchctl bootstrap "$2" "$HOME/Library/LaunchAgents/dev.probe.la-1799-$1.plist" >> "$out/$1.txt" 2>&1 \
    || echo "bootstrap into $2 failed" >> "$out/$1.txt"
  capture "$1"
  finished "$out/$1.txt"
  launchctl bootout "$2/dev.probe.la-1799-$1" >> "$out/$1.txt" 2>&1 || true
}

# Started as the Dure CLI starts the backend: spawned detached, then let go.
detached() { # label, variant
  PROBE_LOG="$out/$1.txt" node -e '
const { spawn } = require("node:child_process");
const child = spawn(process.argv[1], process.argv.slice(2), { detached: true, stdio: "ignore" });
child.unref();' "$out/$2/dure-control-plane" "$1" interactive 20 "$reason"
  capture "$1"
  finished "$out/$1.txt"
}

# 1. Control: with interaction not allowed, nothing is shown.
PROBE_LOG="$out/silent.txt" "$out/plain/dure-control-plane" silent silent 5 "$reason"

# 2. Detached, as it is, and with each embedded Info.plist.
detached detached plain
detached detached-named named
detached detached-named-id named-id

# 3. A LaunchAgent in the person's GUI (Aqua) session.
agent launchagent "gui/$uid" Aqua

# 4. For contrast, a LaunchAgent in the background session, with no GUI.
agent background "user/$uid" Background

cat "$out"/*.txt
