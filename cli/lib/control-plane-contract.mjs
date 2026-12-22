import { spawnSync } from "./program-launch.mjs";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 } from "./backend-capabilities.mjs";

// `dure-control-plane identity` lists every capability of the build: room for
// the advertised limit at the longest name a manifest may hold (SAFE_TOKEN's
// 256 bytes, quoted, with a comma) beside the identity's other fields.
const MAX_IDENTITY_BYTES = 16 * 1024 + MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 * 259;
const SAFE_TOKEN = /^[A-Za-z0-9][A-Za-z0-9._+/-]{0,255}$/;
const BUILD_ID = /^dure-control-plane\/v([1-9][0-9]*)-[A-Za-z0-9._:/-]+$/;
const SHA256 = /^[a-f0-9]{64}$/;
// A manifest names a platform as Rust's `std::env::consts::OS` does
// (control_plane_build_identity.rs); Node names the same three this way.
const MANIFEST_PLATFORMS = Object.freeze({
  linux: "linux",
  darwin: "macos",
  win32: "windows",
});

function isCapabilityList(list) {
  return (
    Array.isArray(list) &&
    list.every(
      (capability) =>
        typeof capability === "string" && SAFE_TOKEN.test(capability),
    ) &&
    new Set(list).size === list.length
  );
}

/** A platform's own names, checked as the backend's reader checks them: each
 * entry adds new names to `shared` within the advertised limit. */
function parsePlatformCapabilities(value, shared) {
  if (value === undefined) return Object.freeze({});
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    return null;
  }
  const platforms = Object.values(MANIFEST_PLATFORMS);
  for (const [platform, added] of Object.entries(value)) {
    if (
      !platforms.includes(platform) ||
      !isCapabilityList(added) ||
      added.length < 1 ||
      added.some((capability) => shared.includes(capability)) ||
      shared.length + added.length > MAX_ADVERTISED_BACKEND_CAPABILITIES_V1
    ) {
      return null;
    }
  }
  return Object.freeze(
    Object.fromEntries(
      Object.entries(value).map(([platform, added]) => [
        platform,
        Object.freeze([...added]),
      ]),
    ),
  );
}

/** The build identity a manifest describes, or an error if any field is not
 * what both this reader and the backend's accept. */
export function parseBuildIdentityManifest(value) {
  const identity = value?.identity;
  const capabilities = identity?.capabilities;
  const currentBuild =
    typeof value?.currentBuildId === "string"
      ? BUILD_ID.exec(value.currentBuildId)
      : null;
  const previousBuild =
    typeof value?.previousBuildId === "string"
      ? BUILD_ID.exec(value.previousBuildId)
      : null;
  const currentSequence = currentBuild ? Number(currentBuild[1]) : NaN;
  const previousSequence = previousBuild ? Number(previousBuild[1]) : NaN;
  if (
    value === null ||
    typeof value !== "object" ||
    Array.isArray(value) ||
    Object.keys(value).length !== 4 ||
    !["schemaVersion", "currentBuildId", "previousBuildId", "identity"].every(
      (key) => Object.hasOwn(value, key),
    ) ||
    value.schemaVersion !== 1 ||
    typeof value.currentBuildId !== "string" ||
    typeof value.previousBuildId !== "string" ||
    !SAFE_TOKEN.test(value.currentBuildId) ||
    !SAFE_TOKEN.test(value.previousBuildId) ||
    !currentBuild ||
    !previousBuild ||
    !Number.isSafeInteger(currentSequence) ||
    !Number.isSafeInteger(previousSequence) ||
    previousSequence >= currentSequence ||
    identity === null ||
    typeof identity !== "object" ||
    Array.isArray(identity) ||
    Object.keys(identity).length !==
      (Object.hasOwn(identity, "platformCapabilities") ? 4 : 3) ||
    !["apiVersion", "kind", "capabilities"].every((key) =>
      Object.hasOwn(identity, key),
    ) ||
    typeof identity.apiVersion !== "string" ||
    typeof identity.kind !== "string" ||
    !SAFE_TOKEN.test(identity.apiVersion) ||
    !SAFE_TOKEN.test(identity.kind) ||
    !Array.isArray(capabilities) ||
    capabilities.length < 1 ||
    capabilities.length > MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 ||
    capabilities.some(
      (capability) =>
        typeof capability !== "string" || !SAFE_TOKEN.test(capability),
    ) ||
    new Set(capabilities).size !== capabilities.length
  ) {
    throw new Error("the control-plane build identity manifest is invalid");
  }
  const platformCapabilities = parsePlatformCapabilities(
    identity.platformCapabilities,
    capabilities,
  );
  if (platformCapabilities === null) {
    throw new Error("the control-plane build identity manifest is invalid");
  }
  return Object.freeze({
    currentBuildId: value.currentBuildId,
    previousBuildId: value.previousBuildId,
    apiVersion: identity.apiVersion,
    kind: identity.kind,
    capabilities: Object.freeze([...capabilities]),
    platformCapabilities,
  });
}

/** What a build of `identity` for Node's `platform` advertises: the shared
 * list, then that platform's own names, each in its manifest order, as the
 * backend lists them. */
export function capabilitiesForPlatform(identity, platform) {
  return Object.freeze([
    ...identity.capabilities,
    ...(identity.platformCapabilities[MANIFEST_PLATFORMS[platform]] ?? []),
  ]);
}

/** Every name a build of `identity` advertises on any platform, once each,
 * so a backend elsewhere keeps its own platform's names in what this client
 * knows. A name two platforms add appears once: a profile lists no name
 * twice. */
export function capabilitiesOnAnyPlatform(identity) {
  return Object.freeze([
    ...new Set([
      ...identity.capabilities,
      ...Object.values(identity.platformCapabilities).flat(),
    ]),
  ]);
}

function readBuildIdentityManifest() {
  let value;
  try {
    value = JSON.parse(
      readFileSync(
        new URL("./control-plane-build-identity.json", import.meta.url),
        "utf8",
      ),
    );
  } catch (error) {
    throw new Error("the control-plane build identity manifest is invalid", {
      cause: error,
    });
  }
  return parseBuildIdentityManifest(value);
}

// The CLI bundle and binary embed projections of one repository manifest, but
// neither trusts the other at runtime. Promotion still compares the binary's
// typed receipt and digest with this independently bundled projection.
const BUILD_IDENTITY = readBuildIdentityManifest();
export const CONTROL_PLANE_BUILD_ID = BUILD_IDENTITY.currentBuildId;
export const PREVIOUS_CONTROL_PLANE_BUILD_ID =
  BUILD_IDENTITY.previousBuildId;
export const CONTROL_PLANE_IDENTITY_API_VERSION = BUILD_IDENTITY.apiVersion;
export const CONTROL_PLANE_IDENTITY_KIND = BUILD_IDENTITY.kind;
/** What the backend this CLI ships for this computer advertises. Every exact
 * comparison with it is with that local backend, which runs on this platform:
 * the probe below, promotion and the managed local service. */
export const CONTROL_PLANE_CAPABILITIES = capabilitiesForPlatform(
  BUILD_IDENTITY,
  process.platform,
);
/** What this client knows of any backend of its build: what `servedProfile`
 * keeps of what a backend serves. */
export const KNOWN_CONTROL_PLANE_CAPABILITIES =
  capabilitiesOnAnyPlatform(BUILD_IDENTITY);

const MESSAGES = Object.freeze({
  control_plane_build_mismatch:
    "the control-plane build does not match the CLI contract",
  control_plane_capabilities_mismatch:
    "the control-plane capabilities do not match the CLI contract",
  control_plane_digest_mismatch:
    "the control-plane digest does not match the bundle receipt",
  control_plane_identity_invalid:
    "the control-plane returned an invalid identity receipt",
  control_plane_identity_unavailable:
    "the control-plane identity receipt is unavailable",
});

export class ControlPlaneContractError extends Error {
  constructor(code, options = {}) {
    super(MESSAGES[code] ?? "the control-plane contract is invalid", options);
    this.code = code;
    this.name = "ControlPlaneContractError";
  }
}

function fail(code, options) {
  throw new ControlPlaneContractError(code, options);
}

function sameCapabilities(left, right) {
  return isDeepStrictEqual(left, right);
}

function parseIdentity(source) {
  let value;
  try {
    value = JSON.parse(source);
  } catch (error) {
    fail("control_plane_identity_invalid", { cause: error });
  }
  const keys = [
    "schemaVersion",
    "apiVersion",
    "kind",
    "buildId",
    "capabilities",
  ];
  if (
    value === null ||
    typeof value !== "object" ||
    Array.isArray(value) ||
    Object.keys(value).length !== keys.length ||
    !keys.every((key) => Object.hasOwn(value, key)) ||
    value.schemaVersion !== 1 ||
    value.apiVersion !== CONTROL_PLANE_IDENTITY_API_VERSION ||
    value.kind !== CONTROL_PLANE_IDENTITY_KIND ||
    !SAFE_TOKEN.test(value.buildId) ||
    !Array.isArray(value.capabilities) ||
    value.capabilities.length < 1 ||
    value.capabilities.length > MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 ||
    value.capabilities.some((capability) => !SAFE_TOKEN.test(capability)) ||
    new Set(value.capabilities).size !== value.capabilities.length
  ) {
    fail("control_plane_identity_invalid");
  }
  return value;
}

function probeControlPlaneIdentity(
  executablePath,
  { environment = process.env, timeoutMs = 5_000 } = {},
) {
  const result = spawnSync(executablePath, ["identity"], {
    encoding: "utf8",
    env: environment,
    maxBuffer: MAX_IDENTITY_BYTES,
    timeout: timeoutMs,
    windowsHide: true,
  });
  if (result.error || result.status !== 0 || !result.stdout) {
    fail("control_plane_identity_unavailable", { cause: result.error });
  }
  return parseIdentity(result.stdout);
}

export function currentControlPlaneBundleIdentity(
  executablePath,
  options,
) {
  const identity = probeControlPlaneIdentity(executablePath, options);
  if (identity.buildId !== CONTROL_PLANE_BUILD_ID) {
    fail("control_plane_build_mismatch");
  }
  if (!sameCapabilities(identity.capabilities, CONTROL_PLANE_CAPABILITIES)) {
    fail("control_plane_capabilities_mismatch");
  }
  return {
    apiVersion: identity.apiVersion,
    buildId: identity.buildId,
    digest: createHash("sha256")
      .update(readFileSync(executablePath))
      .digest("hex"),
    capabilities: [...identity.capabilities],
  };
}

export function validateControlPlaneBundleIdentity(
  expected,
  executablePath,
  options,
) {
  if (
    expected === null ||
    typeof expected !== "object" ||
    Array.isArray(expected) ||
    Object.keys(expected).length !== 4 ||
    !["apiVersion", "buildId", "digest", "capabilities"].every((key) =>
      Object.hasOwn(expected, key),
    ) ||
    !SHA256.test(expected.digest ?? "")
  ) {
    fail("control_plane_identity_invalid");
  }
  const observed = currentControlPlaneBundleIdentity(executablePath, options);
  if (expected.digest !== observed.digest) {
    fail("control_plane_digest_mismatch");
  }
  if (
    expected.apiVersion !== observed.apiVersion ||
    expected.buildId !== observed.buildId ||
    !sameCapabilities(expected.capabilities, observed.capabilities)
  ) {
    fail("control_plane_identity_invalid");
  }
  return observed;
}
