#!/bin/sh
set -eu

hmux_product_target=${1:-}
if [ "$#" -eq 0 ]; then
  echo "usage: $0 <target-triple> <cargo-command> [args...]" >&2
  exit 2
fi
shift
if [ "${1:-}" = "--" ]; then
  shift
fi
if [ "$#" -eq 0 ]; then
  echo "product Hmux build requires a Cargo command" >&2
  exit 2
fi
hmux_product_script_directory=$(
  CDPATH= cd -- "$(dirname -- "$0")" && pwd -P
)

sh "$hmux_product_script_directory/with-hmux-build-environment.sh" "$hmux_product_target" -- "$@"
