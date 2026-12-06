// Where an official Dure release keeps what the CLI installs on other hosts.
// The release scripts name the same assets (scripts/lib/beta-release-metadata.mjs);
// they run from a checkout of scripts/ alone and the CLI ships without
// scripts/, so neither can import the other. scripts/dure-cli-backend-install.test.mjs
// keeps the two in step.

export const RELEASE_REPOSITORY = "hebbianai/dure";

/** Tauri's Debian package names, by the release's architecture names. */
const LINUX_DEB_ARCHITECTURES = Object.freeze({ x86_64: "amd64", aarch64: "arm64" });

/** The Dure CLI payload (CLI, bundled Node, control plane, Claude process
 * relay and Hmux) inside a Linux Debian package: `usr/lib/<product>/` plus the
 * app's `resources/dure-cli`. It links `current` to its one version. */
export const LINUX_DEB_DURE_CLI_PAYLOAD = "usr/lib/Dure/resources/dure-cli";

export function releaseAssetUrl(repository, version, file) {
  return `https://github.com/${repository}/releases/download/v${version}/${file}`;
}

/** The release's Debian package for `x86_64` or `aarch64`, or null. */
export function linuxDebPackage(arch, version) {
  const debArch = LINUX_DEB_ARCHITECTURES[arch];
  return debArch === undefined ? null : `Dure_${version}_${debArch}.deb`;
}
