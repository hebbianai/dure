import { absoluteProgramPath } from "./program-launch.mjs";
import { isDeepStrictEqual } from "node:util";

export const LOCAL_EXECUTABLE_IDENTITY_KEYS = Object.freeze([
  "executablePath",
  "executableDevice",
  "executableInode",
  "executableSize",
  "executableModified",
  "executableSha256",
]);

// The device numbers of a recorded identity: an executable's, and the Hmux
// toolchain's runtime executable and discovery directory.
const MOUNT_DEVICE_KEYS = new Set([
  "executableDevice",
  "runtimeExecutableDevice",
  "discoveryDevice",
]);

const DECIMAL_IDENTITY = /^[0-9]{1,64}$/;
const MODIFIED_IDENTITY = /^[0-9]{1,32}:[0-9]{1,32}$/;
const SHA256_IDENTITY = /^[a-f0-9]{64}$/;

/** Recorded paths use the backend's ordinary drive or UNC spelling. */
export function identityPath(value) {
  return typeof value === "string" && absoluteProgramPath(value) &&
    (process.platform !== "win32" || !value.startsWith("\\\\?\\"));
}

export function parseLocalExecutableIdentity(value) {
  if (
    value === null ||
    typeof value !== "object" ||
    Array.isArray(value) ||
    Object.keys(value).length !== LOCAL_EXECUTABLE_IDENTITY_KEYS.length ||
    !LOCAL_EXECUTABLE_IDENTITY_KEYS.every((key) => Object.hasOwn(value, key)) ||
    typeof value.executablePath !== "string" ||
    value.executablePath.length > 4_096 ||
    /[\u0000-\u001f\u007f]/.test(value.executablePath) ||
    !identityPath(value.executablePath) ||
    typeof value.executableDevice !== "string" ||
    !DECIMAL_IDENTITY.test(value.executableDevice) ||
    typeof value.executableInode !== "string" ||
    !DECIMAL_IDENTITY.test(value.executableInode) ||
    typeof value.executableSize !== "string" ||
    !DECIMAL_IDENTITY.test(value.executableSize) ||
    typeof value.executableModified !== "string" ||
    !MODIFIED_IDENTITY.test(value.executableModified) ||
    typeof value.executableSha256 !== "string" ||
    !SHA256_IDENTITY.test(value.executableSha256)
  ) {
    return null;
  }
  return Object.fromEntries(
    LOCAL_EXECUTABLE_IDENTITY_KEYS.map((key) => [key, value[key]]),
  );
}

/** Whether two recorded identities name the same installed files. A
 * filesystem gets its device number when it is mounted, and btrfs, ZFS and
 * overlay mounts can get another one at the next boot, so this compares every
 * field but the device numbers. Only a service that is not running restarts on
 * it; a running one keeps its exact identity. */
export function sameInstallation(left, right) {
  return isDeepStrictEqual(withoutMountDevices(left), withoutMountDevices(right));
}

export function withoutMountDevices(identity) {
  if (identity === null || typeof identity !== "object") return identity;
  return Object.fromEntries(
    Object.entries(identity).filter(([key]) => !MOUNT_DEVICE_KEYS.has(key)),
  );
}
