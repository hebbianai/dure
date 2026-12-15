#!/bin/sh
# Refreshes the package lists of the hosted Ubuntu runner's own archive, for
# the public workflows' apt installs. The runner image also lists repositories
# none of them install from, such as packages.microsoft.com, and one of those
# answering 403 failed `apt-get update`, and with it the whole job (#1598).
# This updates from the Ubuntu archive alone: ubuntu.sources on Ubuntu 24.04,
# sources.list on 22.04. The other sources stay configured, and their lists
# stay as the image left them. Options for apt, such as retries, follow.
set -eu

if [ -f /etc/apt/sources.list.d/ubuntu.sources ]; then
  # apt reads a file ending in .sources as deb822, also as its main list.
  exec sudo apt-get "$@" -o APT::Get::List-Cleanup=0 \
    -o Dir::Etc::SourceList=/etc/apt/sources.list.d/ubuntu.sources -o Dir::Etc::SourceParts=/dev/null update
elif [ -f /etc/apt/sources.list ]; then
  exec sudo apt-get "$@" -o APT::Get::List-Cleanup=0 -o Dir::Etc::SourceParts=/dev/null update
else
  exec sudo apt-get "$@" update
fi
