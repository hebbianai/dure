#!/usr/bin/env bash
# Install while the cloud workspace has network access. The agent may run offline.
set -eo pipefail
cd "$(dirname "$0")/.."
export CI=1

if [[ $(uname -s) == Linux ]] && command -v apt-get >/dev/null &&
   { ! command -v zsh >/dev/null || ! sh scripts/qa/linux-desktop-doctor.sh >/dev/null 2>&1; }; then
  packages=(
    build-essential ca-certificates curl wget git zsh patchelf xdg-utils pkg-config file
    libdbus-1-dev libwebkit2gtk-4.1-dev libgtk-3-dev libxdo-dev libssl-dev
    libayatana-appindicator3-dev librsvg2-dev cmake libclang-dev libasound2-dev
  )
  install_packages() {
    "$@" env DEBIAN_FRONTEND=noninteractive apt-get update -qq
    "$@" env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "${packages[@]}"
  }
  if [[ $(id -u) == 0 ]]; then
    install_packages
  elif command -v sudo >/dev/null && sudo -n true 2>/dev/null; then
    install_packages sudo -n
  else
    echo "Skipping system packages without root or passwordless sudo — ${packages[*]}" >&2
  fi
fi

version=$(tr -d '[:space:]' < .node-version)
if [[ $(node --version 2>/dev/null || true) != "v$version" ]]; then
  for nvm_root in "${NVM_DIR:-$HOME/.nvm}" /opt/nvm; do
    if [[ -s $nvm_root/nvm.sh ]]; then
      export NVM_DIR=$nvm_root
      . "$NVM_DIR/nvm.sh"
      nvm install "$version"
      nvm alias default "$version"
      break
    fi
  done
fi
if [[ $(node --version 2>/dev/null || true) != "v$version" ]]; then
  case $(uname -m) in
    x86_64) arch=x64 ;;
    arm64|aarch64) arch=arm64 ;;
    *) echo "No pinned Node build for $(uname -m)" >&2; exit 1 ;;
  esac
  os=$(uname -s)
  if [[ $os == Darwin ]]; then os=macOS; fi
  cache="${XDG_CACHE_HOME:-$HOME/.cache}/dure"
  mkdir -p "$cache"
  RUNNER_OS=$os RUNNER_ARCH=$(echo "$arch" | tr a-z A-Z) RUNNER_TOOL_CACHE=$cache RUNNER_TEMP=$cache \
    bash scripts/fetch-pinned-node.sh
  export PATH="$cache/node/$version/$arch/bin:$PATH"
fi
if [[ $(node --version 2>/dev/null || true) != "v$version" ]]; then
  echo "Cloud setup requires Node $version from .node-version." >&2
  exit 1
fi
node_bin=$(dirname "$(command -v node)")
if [[ $(id -u) == 0 ]]; then
  command -v corepack >/dev/null || npm install -g corepack
  node scripts/ci-prepare-pnpm.mjs
else
  # Corepack otherwise creates pnpm next to the system Node installation.
  mkdir -p "$HOME/.local/bin"
  node_bin="$node_bin:$HOME/.local/bin"
  export PATH="$HOME/.local/bin:$PATH"
  command -v corepack >/dev/null || npm install -g --prefix "$HOME/.local" corepack
  corepack enable --install-directory "$HOME/.local/bin" pnpm
fi
git config --local worktree.useRelativePaths true
corepack pnpm install --frozen-lockfile
corepack pnpm --dir mobile install --frozen-lockfile
corepack pnpm --dir crates/dure-app/control-plane/provider-drivers/claude install --frozen-lockfile --ignore-scripts

export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
if ! command -v rustup >/dev/null; then
  curl --proto '=https' --tlsv1.2 -fsSL --retry 3 https://sh.rustup.rs |
    sh -s -- -y --no-modify-path --default-toolchain none --profile minimal
fi
# rustup reads the channel, profile, components and targets from rust-toolchain.toml.
rustup toolchain install
host=$(rustc -vV | awk '/^host:/ {print $2}')
for lock in crates/*/Cargo.lock hmux/Cargo.lock orchestration/Cargo.lock {mobile/,}src-tauri/Cargo.lock; do
  cargo fetch --locked --manifest-path "${lock%lock}toml" --target "$host"
done

# Make the pins available to both login shells and interactive Bash.
printf -v path_line 'export PATH=%q:$PATH' "$node_bin:${CARGO_HOME:-$HOME/.cargo}/bin"
for rc in "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
  if [[ $rc == "$HOME/.bashrc" || -f $rc || $rc == "$HOME/.profile" ]]; then
    grep -qxF "$path_line" "$rc" 2>/dev/null || printf '\n%s\n' "$path_line" >> "$rc"
    if [[ $rc != "$HOME/.bashrc" ]]; then break; fi
  fi
done
