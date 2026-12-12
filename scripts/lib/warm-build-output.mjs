/**
 * Warm build output: what a completed cargo build already left in a build's
 * own target directories, so storage admission can size a rebuild by what it
 * can still add instead of a full budget (#1281).
 *
 * A target directory is credited only when it proves both facts:
 *  - cargo created it: a real directory (not a link to some other build's
 *    output) whose `CACHEDIR.TAG` cargo wrote;
 *  - a build completed in it: a profile directory (`debug/`, `release/`, or
 *    `<triple>/<profile>/`) holds an uplifted dep-info file (`*.d`), which
 *    cargo writes beside each final artifact once that artifact is linked.
 * Anything else counts as fresh: a missing, linked, untagged or unreadable
 * target, or one an interrupted build left with dependencies but no final
 * artifact. Crediting such a target would size the request on a guess.
 */

import { lstatSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { measureBytes } from "./disk-reclaim.mjs";
import { formatBytes } from "./disk-space.mjs";

const CARGO_CACHEDIR_TAG = "Signature: 8a477f597d28d172789f06886806bc55";
const CARGO_TAG_WRITER = "created by cargo";
const MAX_TAG_BYTES = 1024;
/** Cargo's own subdirectories of a profile; none of them holds a profile. */
const PROFILE_INTERNALS = new Set([
  ".fingerprint", "build", "deps", "examples", "incremental",
]);
/** Settings that move cargo's output out of the checkout's target dirs. */
const TARGET_REDIRECTS = ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"];

function subdirectories(path) {
  try {
    return readdirSync(path, { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => ({ name: entry.name, path: join(path, entry.name) }));
  } catch {
    return [];
  }
}

function holdsDepInfo(profile) {
  try {
    return readdirSync(profile, { withFileTypes: true })
      .some((entry) => entry.isFile() && entry.name.endsWith(".d"));
  } catch {
    return false;
  }
}

function createdByCargo(target) {
  try {
    if (!lstatSync(target).isDirectory()) return false;
    const tagPath = join(target, "CACHEDIR.TAG");
    const tag = lstatSync(tagPath);
    if (!tag.isFile() || tag.size > MAX_TAG_BYTES) return false;
    const text = readFileSync(tagPath, "utf8");
    return text.startsWith(CARGO_CACHEDIR_TAG) && text.includes(CARGO_TAG_WRITER);
  } catch {
    return false;
  }
}

/** True when `target` is a cargo target directory a build completed in. */
export function isWarmCargoTarget(target) {
  if (!createdByCargo(target)) return false;
  // `<target>/<profile>/`, or `<target>/<triple>/<profile>/` for `--target`.
  return subdirectories(target).some((top) =>
    holdsDepInfo(top.path) ||
    subdirectories(top.path).some((nested) =>
      !PROFILE_INTERNALS.has(nested.name) && holdsDepInfo(nested.path)),
  );
}

/**
 * The warm output in `checkout`'s target directories for `workspaces`
 * (relative cargo workspace roots). A redirected cargo output counts nothing:
 * the checkout's own target directories are then not where the build writes.
 */
export function observeWarmBuildOutput({
  checkout,
  workspaces,
  environment = process.env,
  measure = measureBytes,
}) {
  const redirect = TARGET_REDIRECTS.find((name) => environment[name]);
  if (redirect) return { bytes: 0, targets: [], redirect };
  const warm = workspaces
    .map((workspace) => `${workspace}/target`)
    .filter((target) => isWarmCargoTarget(join(checkout, target)));
  const sizes = measure(warm.map((target) => join(checkout, target)));
  const targets = warm
    .map((path, index) => ({ path, bytes: sizes[index]?.bytes ?? 0 }))
    .filter((target) => target.bytes > 0);
  return {
    bytes: targets.reduce((total, target) => total + target.bytes, 0),
    targets,
    redirect: null,
  };
}

/** One phrase for logs and refusals: how much warm output was counted, where. */
export function describeWarmBuildOutput(warm) {
  if (warm.redirect) {
    return `no warm output counted, ${warm.redirect} moves cargo output elsewhere`;
  }
  if (warm.bytes <= 0) return "no warm cargo output";
  return `${formatBytes(warm.bytes)} warm output in ${warm.targets
    .map((target) => target.path)
    .join(", ")}`;
}
