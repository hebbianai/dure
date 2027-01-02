#!/bin/sh
# Start an installed macOS Dure.app in a disposable home and require it to
# become a running app: its process stays up, shows a window, installs the
# Dure CLI build it carries into the home and runs its backend from that build,
# also over a home an earlier release left, as after an update. The app runs with
# its own HOME, DURE_HOME and HMUX_DISCOVERY_ROOT, so it never sees or changes
# the caller's app, data or runtimes. It is started directly rather than
# through Launch Services, so no first-open confirmation waits for a click;
# the system still checks its signature and provisioning profile when it
# starts (#1441). Run it on a disposable machine such as a hosted runner: the
# app's window takes focus.
#
# Afterwards only processes started here are stopped: the app's process group,
# and processes whose command line or environment names this run's root.
#
# usage: macos-package-smoke.sh <Dure.app>
#        macos-package-smoke.sh --stop <root>
#   DURE_MACOS_SMOKE_ROOT      the run's roots. When set, the home and data stay
#                              after the app stops, and so do its backend and
#                              Hmux processes, as after an app update; stop them
#                              with --stop <root>. Default: a temporary directory
#                              that is removed afterwards.
#   DURE_MACOS_SMOKE_LAUNCH_SERVICES
#                              1 to launch the app through Launch Services
#                              (`open -n -F`) so macOS assigns the app bundle as
#                              its own responsible process (needed for session
#                              starter eligibility in release launch checks).
#                              Default: 0 (direct exec).
#   DURE_MACOS_SMOKE_EVIDENCE  directory for the log, screenshot and summary
#   DURE_MACOS_SMOKE_SECONDS   seconds to wait for each step (default 180)
set -eu

# Processes of this user whose command line or environment names the root,
# one "pid command" line each. The backend detaches from the app, so its
# process group says nothing. The listing is taken before it is filtered, so
# the filter's own arguments never match; this shell is left out.
owned_listing() {
  listing=$(ps -axwwE -o pid=,command=)
  printf '%s\n' "$listing" | grep -F -- "$1/" | awk -v self="$$" '$1 != self' || true
}

owned_processes() {
  owned_listing "$1" | awk '{ print $1 }'
}

stop_owned() {
  # Stop child processes (backend, Hmux hosts, agents) before their session
  # starter parents so starters exit and boot out their own launchd jobs
  # cleanly instead of leaving orphaned launchd entries behind.
  starters=$(owned_listing "$1" | grep -F 'session-starter/' | awk '{ printf "%s ", $1 }' || true)
  for pid in $(owned_processes "$1"); do
    case " $starters" in
      *" $pid "*) continue ;;
    esac
    kill -TERM "$pid" 2>/dev/null || true
  done
  sleep 2
  for pid in $(owned_processes "$1"); do
    kill -TERM "$pid" 2>/dev/null || true
  done
  sleep 2
  for pid in $(owned_processes "$1"); do
    kill -KILL "$pid" 2>/dev/null || true
  done
}

if [ "${1:-}" = --stop ]; then
  [ -d "${2:-}" ] || { echo "usage: $0 --stop <root>" >&2; exit 2; }
  stop_owned "$(cd "$2" && pwd -P)"
  exit 0
fi

app=${1:-}
if [ -z "$app" ] || [ ! -d "$app/Contents/MacOS" ]; then
  echo "usage: $0 <Dure.app>" >&2
  exit 2
fi
executable="$app/Contents/MacOS/$(plutil -extract CFBundleExecutable raw -o - "$app/Contents/Info.plist")"
real_exe="$(cd "$(dirname "$executable")" && pwd -P)/$(basename "$executable")"
seconds=${DURE_MACOS_SMOKE_SECONDS:-180}
launch_services=${DURE_MACOS_SMOKE_LAUNCH_SERVICES:-0}
evidence=${DURE_MACOS_SMOKE_EVIDENCE:-}
here=$(cd "$(dirname "$0")" && pwd -P)

if [ -n "${DURE_MACOS_SMOKE_ROOT:-}" ]; then
  mkdir -p "$DURE_MACOS_SMOKE_ROOT"
  root=$(cd "$DURE_MACOS_SMOKE_ROOT" && pwd -P)
  owns_root=0
else
  root=$(cd "$(mktemp -d "${TMPDIR:-/tmp}/dure-macos-smoke.XXXXXX")" && pwd -P)
  owns_root=1
fi
app_pid=
log="$root/app-$(date +%s).log"

screenshot() {
  if [ -n "$evidence" ]; then
    screencapture -x "$evidence/$1.png" 2>/dev/null || true
  fi
}

fail() {
  echo "$1" >&2
  screenshot failure
  tail -n 50 "$log" >&2 || true
  exit 1
}

cleanup() {
  if [ -n "$app_pid" ]; then
    if [ "$launch_services" = 1 ]; then
      kill -TERM "$app_pid" 2>/dev/null || true
      sleep 2
      kill -KILL "$app_pid" 2>/dev/null || true
    else
      kill -TERM -- "-$app_pid" 2>/dev/null || true
      sleep 2
      kill -KILL -- "-$app_pid" 2>/dev/null || true
    fi
  fi
  if [ -n "$evidence" ] && [ -f "$log" ]; then
    cp "$log" "$evidence/"
  fi
  if [ "$owns_root" = 1 ]; then
    stop_owned "$root"
    rm -rf -- "$root"
  fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

[ -z "$evidence" ] || mkdir -p "$evidence"
mkdir -p "$root/home" "$root/dure" "$root/discovery" "$root/tmp" "$root/bin"
# Hmux refuses a discovery root or runtime directory others can write.
chmod 700 "$root/home" "$root/dure" "$root/discovery" "$root/tmp"
xcrun swiftc -O -o "$root/bin/process-windows" "$here/macos-process-windows.swift"

# The CLI build this bundle carries. An earlier release's install and backend
# in the same home name another build, so they never count for this one.
build=$(plutil -extract buildId raw -o - "$app/Contents/Resources/resources/dure-cli/current/install.json")
cli_install="$root/home/.local/share/hebbian-ide-cli"
has_window() { [ "$("$root/bin/process-windows" "$app_pid")" -gt 0 ]; }
has_cli() {
  [ -f "$cli_install/current/install.json" ] &&
    [ "$(plutil -extract buildId raw -o - "$cli_install/current/install.json" 2>/dev/null)" = "$build" ]
}
has_backend() { owned_listing "$root" | grep -Fq "$cli_install/versions/$build/bin/dure-control-plane serve"; }
find_launched_app_pid() {
  owned_listing "$root" | awk -v exe="$real_exe" '
    {
      pid = $1
      sub(/^[[:space:]]*[0-9]+[[:space:]]+/, "")
      if ($0 == exe || substr($0, 1, length(exe) + 1) == exe " ") {
        print pid
        exit
      }
    }
  '
}

# How the app ended, once it has, into $ended: its exit status or the signal
# that stopped it, and the app's last output. When SIGKILL stopped it, also
# amfid's latest complaint about its code signature, which names the
# executable by its real path. amfid also logs about ad-hoc code it lets run,
# so a complaint counts only beside a kill. It waits in this shell, the app's
# parent, so never in a subshell.
app_ended() {
  if [ "$launch_services" = 1 ]; then
    ended="exited (launched via Launch Services)"
    refusal=$(/usr/bin/log show --style compact --last 10m --predicate 'process == "amfid"' 2>/dev/null |
      grep -F -- "$real_exe not valid" | sed -n 's/.*Code=\(-[0-9]*\) "\([^"]*\)".*/\2 (\1)/p' | tail -n 1 || true)
    [ -z "$refusal" ] || ended="$ended; the system refused its code signature: $refusal"
  else
    status=0
    wait "$app_pid" 2>/dev/null || status=$?
    if [ "$status" -gt 128 ]; then
      ended="killed by signal $((status - 128))"
    else
      ended="exit status $status"
    fi
    if [ "$status" = 137 ]; then
      refusal=$(/usr/bin/log show --style compact --last 10m --predicate 'process == "amfid"' 2>/dev/null |
        grep -F -- "$real_exe not valid" | sed -n 's/.*Code=\(-[0-9]*\) "\([^"]*\)".*/\2 (\1)/p' | tail -n 1 || true)
      [ -z "$refusal" ] || ended="$ended; the system refused its code signature: $refusal"
    fi
  fi
  last=$(tail -n 3 "$log" 2>/dev/null | tr '\n' ' ' | sed 's/ *$//' || true)
  [ -z "$last" ] || ended="$ended; its last output: $last"
}

if [ "$launch_services" = 1 ]; then
  # Clear quarantine on this disposable copy so Launch Services opens it without
  # waiting on a first-open sheet, while still making the app bundle its own
  # responsible process for macOS code-signature checks (#4060).
  xattr -dr com.apple.quarantine "$app" 2>/dev/null || true
  : >"$log"
  if ! env -u HMUX_SESSION_ID -u HMUX_WORKSPACE_ID /usr/bin/open -n -F \
    -o "$log" --stderr "$log" \
    --env "HOME=$root/home" \
    --env "DURE_HOME=$root/dure" \
    --env "HMUX_DISCOVERY_ROOT=$root/discovery" \
    --env "TMPDIR=$root/tmp" \
    --env "PATH=$PATH" \
    "$app" 2>>"$log"; then
    app_ended
    fail "Launch Services failed to open $app: $ended"
  fi
  find_elapsed=0
  while [ -z "$app_pid" ]; do
    app_pid=$(find_launched_app_pid || true)
    [ -n "$app_pid" ] && break
    if [ "$find_elapsed" -ge 30 ]; then
      app_ended
      fail "the app launched via Launch Services did not appear within 30s: $ended"
    fi
    sleep 1
    find_elapsed=$((find_elapsed + 1))
  done
else
  # The subshell becomes the app in a session of its own, so its process ID is
  # the app's process group.
  (
    unset HMUX_SESSION_ID HMUX_WORKSPACE_ID
    export HOME="$root/home" DURE_HOME="$root/dure" HMUX_DISCOVERY_ROOT="$root/discovery" TMPDIR="$root/tmp"
    exec perl -MPOSIX -e 'POSIX::setsid(); exec { $ARGV[0] } @ARGV or die "exec: $!\n"' -- "$executable"
  ) >"$log" 2>&1 &
  app_pid=$!
fi

wait_for() {
  description=$1
  shift
  elapsed=0
  until "$@"; do
    if ! kill -0 "$app_pid" 2>/dev/null; then
      app_ended
      fail "the app exited before $description: $ended"
    fi
    [ "$elapsed" -lt "$seconds" ] || fail "the app did not reach $description within ${seconds}s"
    sleep 2
    elapsed=$((elapsed + 2))
  done
}

wait_for "its window" has_window
wait_for "an install of its packaged Dure CLI $build" has_cli
wait_for "a backend running from Dure CLI $build" has_backend
# Let the interface load, then require the app to still be running.
sleep 20
if ! kill -0 "$app_pid" 2>/dev/null; then
  app_ended
  fail "the app exited after its backend started: $ended"
fi
if grep -q 'backend reconcile failed' "$log"; then
  grep 'backend reconcile failed' "$log" | tail -n 3 >&2
  fail "the app reported a backend failure"
fi
screenshot started

version=$(plutil -extract CFBundleShortVersionString raw -o - "$app/Contents/Info.plist")
summary="Dure $version reached a running app on macOS $(sw_vers -productVersion): its window, its Dure CLI $build installed and its backend running from it, still up after 20 s."
echo "$summary"
[ -z "$evidence" ] || echo "$summary" >"$evidence/summary.txt"
