#!/bin/sh
# The system libraries Tauri builds against on Linux, for the public workflow's
# hosted Ubuntu runners: the desktop app's, which the phone crate's Linux build
# for its tests needs as well. `pnpm app:linux:doctor` names the ones a
# contributor's machine misses. Dictation adds three: ALSA's headers for the
# microphone, and CMake and libclang, which build whisper.cpp and its bindings.
# The package mirror is retried a few times, because one slow mirror otherwise
# fails a whole check.
set -eu

packages="cmake libasound2-dev libayatana-appindicator3-dev libclang-dev libdbus-1-dev libgtk-3-dev librsvg2-dev libssl-dev libwebkit2gtk-4.1-dev libxdo-dev"
for attempt in 1 2 3; do
  # shellcheck disable=SC2086 # one word per package
  if sh "$(dirname "$0")/ci-apt-update.sh" -o Acquire::Retries=3 &&
    sudo apt-get -o Acquire::Retries=3 install -y --no-install-recommends $packages; then
    exit 0
  fi
  sleep $((attempt * 20))
done
exit 1
