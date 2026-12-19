#!/bin/bash
# Prepares a disposable hosted Mac for drive.mjs: the published Dure app, the
# native input helper, and a Linux SSH Host of its own in an emulator. The Host
# answers SSH on this Mac's 127.0.0.1:2222; none of its other ports reach here.
set -euo pipefail
tag=${1:?usage: setup.sh <vX.Y.Z> <work directory>}
work=${2:?usage: setup.sh <vX.Y.Z> <work directory>}
here=$(cd "$(dirname "$0")" && pwd -P)
mkdir -p "$work/host/seed" "$work/app" "$work/shots"

# Downloads once where QA_CACHE names a folder that outlives the run.
fetch() {
  if [ -z "${QA_CACHE:-}" ]; then
    curl -fsSL --retry 3 -o "$2" "$1"
    return
  fi
  kept="$QA_CACHE/$(basename "$1")"
  [ -f "$kept" ] || { curl -fsSL --retry 3 -o "$kept.part" "$1" && mv "$kept.part" "$kept"; }
  cp "$kept" "$2"
}

app() {
  release="https://github.com/hebbianai/dure/releases/download/$tag"
  if [ "$(uname -s)" != Darwin ]; then
    fetch "$release/Dure_${tag#v}_amd64.deb" "$work/app.deb"
    dpkg-deb -x "$work/app.deb" "$work/app"
    return
  fi
  fetch "$release/Dure.app.tar.gz" "$work/app.tar.gz"
  tar -xzf "$work/app.tar.gz" -C "$work/app"
  codesign --verify --strict "$work/app/Dure.app"
  plutil -extract CFBundleShortVersionString raw -o - "$work/app/Dure.app/Contents/Info.plist"
  ls "$work/app/Dure.app/Contents/Resources/resources/hmux-remote"
}

host() {
  if [ "$(uname -s)" = Darwin ]; then
    HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 brew install --quiet qemu >"$work/brew.log" 2>&1
    firmware="$(brew --prefix qemu)/share/qemu/edk2-aarch64-code.fd"
  else
    firmware=/usr/share/qemu-efi-aarch64/QEMU_EFI.fd
  fi
  fetch https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-arm64.qcow2 "$work/host/disk.qcow2"
  for key in identity host_key; do
    ssh-keygen -q -t ed25519 -N "" -C qa -f "$work/host/$key"
  done
  node - "$work/host" <<'EOF'
const { readFileSync, writeFileSync } = require("node:fs");
const root = process.argv[2];
const read = (name) => readFileSync(`${root}/${name}`, "utf8");
const config = {
  hostname: "qa-linux",
  package_update: false,
  ssh_pwauth: false,
  ssh_keys: { ed25519_private: read("host_key"), ed25519_public: read("host_key.pub").trim() },
  users: [{
    name: "qa", shell: "/bin/bash", sudo: "ALL=(ALL) NOPASSWD:ALL",
    ssh_authorized_keys: [read("identity.pub").trim()],
  }],
};
writeFileSync(`${root}/seed/user-data`, `#cloud-config\n${JSON.stringify(config, null, 1)}\n`);
writeFileSync(`${root}/seed/meta-data`, "instance-id: qa-linux\nlocal-hostname: qa-linux\n");
EOF
  if [ "$(uname -s)" = Darwin ]; then
    hdiutil makehybrid -quiet -iso -joliet -default-volume-name cidata \
      -o "$work/host/seed.iso" "$work/host/seed"
  else
    genisoimage -quiet -volid cidata -joliet -o "$work/host/seed.iso" "$work/host/seed/user-data" "$work/host/seed/meta-data"
  fi
  # No hardware acceleration on these runners, so the machine is emulated.
  nohup qemu-system-aarch64 -M virt -accel tcg,thread=multi -cpu cortex-a72 -smp 2 -m 1536 \
    -bios "$firmware" \
    -drive "if=virtio,file=$work/host/disk.qcow2,format=qcow2" \
    -drive "if=virtio,file=$work/host/seed.iso,format=raw,readonly=on" \
    -netdev user,id=net,hostfwd=tcp:127.0.0.1:2222-:22 -device virtio-net-pci,netdev=net \
    -display none -monitor none -serial "file:$work/host/serial.log" \
    >"$work/host/qemu.log" 2>&1 </dev/null &
  echo $! >"$work/host/qemu.pid"
  echo "[127.0.0.1]:2222 $(cut -d' ' -f1,2 "$work/host/host_key.pub")" >"$work/host/known_hosts"
  started=$(date +%s)
  until ssh -F /dev/null -i "$work/host/identity" -o UserKnownHostsFile="$work/host/known_hosts" \
    -o ConnectTimeout=5 -o BatchMode=yes -p 2222 qa@127.0.0.1 'uname -sm; command -v python3' 2>"$work/host/ssh.log"; do
    if [ $(($(date +%s) - started)) -gt 420 ] || ! kill -0 "$(cat "$work/host/qemu.pid")" 2>/dev/null; then
      echo "the Linux Host did not answer" >&2
      cat "$work/host/ssh.log" "$work/host/qemu.log" >&2
      tail -c 3000 "$work/host/serial.log" >&2 || true
      return 1
    fi
    sleep 3
  done
  echo "the Linux Host answered after $(($(date +%s) - started)) s"
}

if [ "$(uname -s)" = Darwin ]; then
  swiftc -O -o "$work/gui" "$here/gui.swift" &
else
  install -m 755 "$here/gui-linux.py" "$work/gui" &
fi
helper=$!
app >"$work/setup-app.log" 2>&1 &
application=$!
host
wait "$helper"
wait "$application" || { cat "$work/setup-app.log" >&2; exit 1; }
cat "$work/setup-app.log"
