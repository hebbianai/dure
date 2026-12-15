// Where an official Dure release keeps what the CLI installs on other hosts.
// The release scripts name the same assets (LINUX_BACKEND_PAYLOADS in
// scripts/lib/public-release-contract.mjs); they run from a checkout of
// scripts/ alone and the CLI ships without scripts/, so neither can import the
// other. scripts/dure-cli-backend-install.test.mjs keeps the two in step.

export const RELEASE_REPOSITORY = "hebbianai/dure";

/** The architecture names release assets use for a Linux host. */
const LINUX_ARCHITECTURES = new Set(["x86_64", "aarch64"]);

/** The one top entry of a backend payload: the Dure CLI payload (CLI, bundled
 * Node, control plane, Claude process relay and Hmux), which links `current`
 * to its one version, as the Linux packages carry it. */
export const BACKEND_PAYLOAD_ROOT = "dure-cli";

export function releaseAssetUrl(repository, version, file) {
  return `https://github.com/${repository}/releases/download/v${version}/${file}`;
}

/** The release's backend payload for `x86_64` or `aarch64`, or null. */
export function linuxBackendPayload(arch, version) {
  return LINUX_ARCHITECTURES.has(arch) ? `Dure_backend_${version}_linux_${arch}.tar.gz` : null;
}
