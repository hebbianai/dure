#!/bin/sh
# Refreshes the package lists of the hosted Ubuntu runner's own archive, for
# the public workflows' apt installs. The runner image also lists repositories
# none of them install from, such as packages.microsoft.com, and one of those
# answering 403 failed `apt-get update`, and with it the whole job (#1598).
# This updates from the Ubuntu archive's sources alone; apt still reads the
# others' lists as the image left them. The mirror is retried a few times.
set -eu

ubuntu=/etc/apt/sources.list.d/ubuntu.sources
if [ ! -f "$ubuntu" ]; then
  # Not the deb822 layout of Ubuntu 24.04: update from every source.
  exec sudo apt-get -o Acquire::Retries=3 update
fi
parts=$(mktemp -d)
trap 'rm -rf "$parts"' EXIT
cp "$ubuntu" "$parts/"
sudo apt-get -o Acquire::Retries=3 -o Dir::Etc::SourceList=/dev/null -o Dir::Etc::SourceParts="$parts" update
