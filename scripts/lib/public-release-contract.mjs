import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, createPublicKey, verify } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";
import {
  LINUX_UPDATER_PACKAGES,
  planFeedUpdate,
  withLinuxPlatforms,
} from "./release-feed.mjs";
import {
  RELEASE_CARGO_WORKSPACES,
  releaseCandidateFiles,
  replaceReleaseCargoLock,
} from "./release-candidate.mjs";
import {
  checkHostToolArchives,
  debHostTools,
  HOST_TOOL_TRIPLES,
  hostToolArchive,
  isHostToolArchive,
  linuxHostTools,
} from "./host-tools.mjs";
import { normalizeFullCommitSha } from "./release-gate.mjs";
import {
  VERSION_FILES,
  bump,
  isReleaseTag,
  laterVersion,
  parseVersion,
  readVersionText,
  replaceVersion,
} from "./release-version.mjs";

export const RELEASE_REPOSITORY = "hebbianai/dure";
export const COMPATIBILITY_REPOSITORY = "hebbianai/hebbian-releases";

/** What a release checked before publication (#2865). `beta`, the short check,
 * is the rule for every Beta version, whatever its number; a version needs
 * `full`, the full regression, before it reaches Stable. */
export const RELEASE_VERIFICATIONS = Object.freeze(["full", "beta"]);

/** Whether a release of `tag` can have recorded `verification`. Besides the
 * two above, 0.2.x releases made before the rename recorded the short check as
 * `emergency-0.2`; their notes and selection records stay readable. */
export function isRecordedVerification(verification, tag) {
  return RELEASE_VERIFICATIONS.includes(verification) ||
    (verification === "emergency-0.2" && /^v0\.2\.\d+$/.test(tag));
}

/** Jobs of the release run whose signed Linux packages belong to its draft. */
export const LINUX_SIGNING_JOB = "linux-sign";
// The jobs of the workflows the release calls, as its run lists them: the
// Linux packages, and the launch check of the final macOS app (#1441).
const CALLED_JOB_PREFIXES = Object.freeze(["linux-packages / ", "launch / "]);
// Every job of the release workflow, by the name its run lists, besides those
// under CALLED_JOB_PREFIXES. Draft recovery accepts no run with any other job.
export const RELEASE_RUN_JOBS = Object.freeze([
  "source",
  "candidate",
  "verification",
  "host-preflight",
  "version",
  "macos-hmux",
  "macos-backend",
  "build",
  "linux-manifests",
  LINUX_SIGNING_JOB,
  "launch-report",
  "draft",
  "queue-wait",
]);
// Jobs the workflow no longer has, which runs from before their removal still
// list. Draft recovery accepts those runs while their artifacts last (90 days).
// release-host went with the self-hosted release host, unused since 2026-11-28.
export const RETIRED_RELEASE_RUN_JOBS = Object.freeze(["release-host"]);

export function isReleaseRunJob(name) {
  return RELEASE_RUN_JOBS.includes(name) || RETIRED_RELEASE_RUN_JOBS.includes(name) ||
    LINUX_BACKEND_PAYLOADS.some(({ arch }) => name === `linux-manifests (${arch})`) ||
    CALLED_JOB_PREFIXES.some((prefix) => name.startsWith(prefix));
}

/** Verifies every required release build job succeeded, including the parallel
 * macOS workspace jobs (`macos-hmux`, `macos-backend`) when present (#5257). */
export function verifyRequiredReleaseJobs(jobs) {
  for (const name of ["source", "candidate", "version", "build"]) {
    const matches = jobs.filter((job) => job.name === name);
    assert.equal(matches.length, 1, `release_job_missing: ${name}`);
    assert.equal(matches[0].conclusion, "success", `release_job_not_successful: ${name}`);
  }
  for (const name of ["macos-hmux", "macos-backend"]) {
    const matches = jobs.filter((job) => job.name === name);
    assert(matches.length <= 1, `release_job_ambiguous: ${name}`);
    if (matches.length === 1) {
      assert.equal(matches[0].conclusion, "success", `release_job_not_successful: ${name}`);
    }
  }
}

export function releaseVersion(tag) {
  if (!isReleaseTag(tag)) throw new Error("release_tag_invalid");
  const version = tag.slice(1);
  const parts = parseVersion(version);
  if (!parts.every(Number.isSafeInteger))
    throw new Error("release_version_invalid");
  // Earlier desktop versions already belong to the pre-transition publisher.
  if (parts[0] === 0 && (parts[1] < 2 || (parts[1] === 2 && parts[2] < 29))) {
    throw new Error(
      "release_version_reserved: reconcile the reviewed version inventory before releasing v0.2.29 or later",
    );
  }
  return version;
}

export function releaseAdmission({
  repository,
  event,
  ref,
  source,
  head,
  current,
  // The newest version a release run reserved, published or not, or null. Its
  // version lines reach main only when its bookkeeping lands through the merge
  // queue, so the next version follows it even while main is still behind it (#1598).
  published = null,
  bumpKind,
  verification,
}) {
  if (
    repository !== RELEASE_REPOSITORY ||
    event !== "workflow_dispatch" ||
    ref !== "refs/heads/main"
  ) {
    throw new Error("release_requires_canonical_main_dispatch");
  }
  const sourceSha = normalizeFullCommitSha(source);
  const workflowSha = normalizeFullCommitSha(head);
  if (published !== null && !isReleaseTag(`v${published}`))
    throw new Error("release_tag_invalid");
  const version = bump(laterVersion(current, published), bumpKind);
  const tag = `v${version}`;
  releaseVersion(tag);
  if (!RELEASE_VERIFICATIONS.includes(verification)) {
    throw new Error("release_verification_scope_invalid");
  }
  return {
    sourceSha, workflowSha, current, published, version, tag, verification, channel: "beta",
  };
}

/** Every release the authenticated listing returns, drafts included.
 * `read(route)` answers a GitHub API route. */
export function listReleases(read) {
  const releases = [];
  for (let page = 1; page <= 100; page++) {
    const entries = read(`repos/${RELEASE_REPOSITORY}/releases?per_page=100&page=${page}`);
    assert(Array.isArray(entries), "release_listing_invalid");
    releases.push(...entries);
    if (entries.length < 100) return releases;
  }
  throw new Error("release_listing_incomplete");
}

/** The provenance the release tooling writes into a release's notes. */
export function releaseProvenance(released) {
  const match = released.body?.match(/<!-- dure-release-v2 (\{[^\n]+\}) -->/);
  if (!match) throw new Error("release_provenance_missing");
  const value = JSON.parse(match[1]);
  assert.deepEqual(Object.keys(value).sort(), [
    "runId",
    "sourceRef",
    "sourceSha",
    "tagSha",
    "verification",
    "workflowSha",
  ]);
  normalizeFullCommitSha(value.sourceSha);
  normalizeFullCommitSha(value.tagSha);
  normalizeFullCommitSha(value.workflowSha);
  assert(
    typeof value.sourceRef === "string" && value.sourceRef.length > 0 &&
    !/[\r\n]/.test(value.sourceRef),
  );
  assert(/^[1-9]\d*$/.test(value.runId));
  assert(isRecordedVerification(value.verification, released.tag_name));
  return value;
}

/** The draft-recovery record `recover-draft` writes into a draft's notes, or null. */
export function draftRecovery(released) {
  const matches = [...released.body.matchAll(/<!-- dure-draft-recovery-v1 (\{[^\n]+\}) -->/g)];
  assert(matches.length <= 1, "release_recovery_ambiguous");
  if (matches.length === 0) return null;
  const value = JSON.parse(matches[0][1]);
  assert.deepEqual(Object.keys(value).sort(), ["assets", "operator", "releaseId", "runId", "schemaVersion", "toolingSha"]);
  assert.equal(value.schemaVersion, 1);
  assert.equal(value.releaseId, released.id);
  assert.equal(value.runId, releaseProvenance(released).runId);
  assert(typeof value.operator === "string" && /^[a-z\d-]+$/i.test(value.operator));
  normalizeFullCommitSha(value.toolingSha);
  return value;
}

/** What a release run's source job records about its admission (release-selection). */
export function releaseSelectionRecord(selected, tag, runId) {
  return {
    schemaVersion: 1,
    runId,
    sourceRef: selected.sourceRef,
    workflowSha: selected.workflowSha,
    sourceSha: selected.sourceSha,
    tag,
    verification: selected.verification,
  };
}

/** The admission of this release run, read from its workflow environment.
 * `published` is the newest version a release run reserved, or null. */
export function environmentReleaseAdmission(environment, source, current, published) {
  return releaseAdmission({
    repository: environment.GITHUB_REPOSITORY,
    event: environment.GITHUB_EVENT_NAME,
    ref: environment.GITHUB_REF,
    head: environment.GITHUB_SHA,
    source,
    current,
    published,
    bumpKind: environment.RELEASE_BUMP,
    verification: environment.RELEASE_VERIFICATION,
  });
}

/** The privileged version writer reconstructs every allowed byte from its own
 * source. A tag is checked with the Cargo inventory its own source declares. */
export function expectedVersionFiles(
  read, current, next, cargoWorkspaces = RELEASE_CARGO_WORKSPACES,
) {
  const files = new Map();
  for (const file of VERSION_FILES) {
    const original = read(file.path);
    if (readVersionText(file, original) !== current)
      throw new Error("release_source_inventory_mismatch");
    files.set(file.path, replaceVersion(file, original, next));
  }
  for (const workspace of cargoWorkspaces) {
    files.set(
      workspace.lockPath,
      replaceReleaseCargoLock(
        read(workspace.lockPath),
        workspace,
        current,
        next,
      ),
    );
  }
  assert.deepEqual([...files.keys()], releaseCandidateFiles(cargoWorkspaces));
  return files;
}

const MACOS_ARCHIVE = "Dure.app.tar.gz";

/** The one top entry of a backend payload, and the folder the packages keep
 * the same tree in, below the app's resources. */
export const LINUX_BACKEND_PAYLOAD_ROOT = "dure-cli";

/** The backend payload of each Linux architecture: the Dure CLI tree the
 * packages carry at usr/lib/Dure/resources/dure-cli (CLI, its Node runtime,
 * the control plane, the Claude process relay and Hmux), alone, as a gzip tar
 * whose one top entry is LINUX_BACKEND_PAYLOAD_ROOT. `dure backend install`
 * sends it to a Linux host in place of the whole Debian package (#2246).
 * latest.json does not list it: no app updates itself from it. */
export const LINUX_BACKEND_PAYLOADS = Object.freeze([
  { arch: "aarch64", file: (version) => `Dure_backend_${version}_linux_aarch64.tar.gz` },
  { arch: "x86_64", file: (version) => `Dure_backend_${version}_linux_x86_64.tar.gz` },
]);

/** The macOS app's four files; `hostTools` adds the archives of the SSH Host
 * programs, `linux` every Linux package, and `backend` every backend payload,
 * the last two with their updater signatures. The app itself lists the digests
 * of the SSH Host programs, so their archives need no signature.
 * latest.json always describes exactly the packages present. */
export function releaseAssetNames(tag, { linux = false, backend = linux, hostTools = false } = {}) {
  return [
    ...macosReleaseAssetNames(tag),
    ...(hostTools ? HOST_TOOL_TRIPLES.map((triple) => hostToolArchive(releaseVersion(tag), triple)) : []),
    ...(linux ? linuxReleaseAssetNames(tag, { backend }) : []),
  ].sort();
}

function macosReleaseAssetNames(tag) {
  return [
    `Dure_${releaseVersion(tag)}_aarch64.dmg`,
    MACOS_ARCHIVE,
    `${MACOS_ARCHIVE}.sig`,
    "latest.json",
  ].sort();
}

/** What a release's Linux jobs add: the packages and, unless `backend` is
 * false, the backend payloads, each with its signature. Releases before
 * #2246 carry no payloads, so a release has both payloads or neither. */
export function linuxReleaseAssetNames(tag, { backend = true } = {}) {
  const version = releaseVersion(tag);
  return [...LINUX_UPDATER_PACKAGES, ...(backend ? LINUX_BACKEND_PAYLOADS : [])].flatMap((entry) => [
    entry.file(version),
    `${entry.file(version)}.sig`,
  ]).sort();
}

/** Whether `names` hold any backend payload of release `tag`. A release
 * carries both or neither, and the set that follows checks which. */
export function withBackendPayloads(names, tag) {
  const version = releaseVersion(tag);
  return LINUX_BACKEND_PAYLOADS.some((entry) => names.includes(entry.file(version)));
}

function hashFile(file, algorithm = "sha256") {
  const hash = createHash(algorithm);
  const fd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
  try {
    if (!fs.fstatSync(fd).isFile())
      throw new Error("release_asset_not_regular");
    const chunk = Buffer.alloc(64 * 1024);
    for (;;) {
      const count = fs.readSync(fd, chunk, 0, chunk.length, null);
      if (count === 0) break;
      hash.update(chunk.subarray(0, count));
    }
  } finally {
    fs.closeSync(fd);
  }
  return hash.digest("hex");
}

/** Verify Tauri's base64-wrapped, prehashed minisign archive and trusted comment. */
export function verifyUpdaterSignature(file, encodedKey, encodedSignature) {
  const keyLines = Buffer.from(encodedKey, "base64")
    .toString("utf8")
    .trim()
    .split(/\r?\n/);
  const lines = Buffer.from(encodedSignature, "base64")
    .toString("utf8")
    .trim()
    .split(/\r?\n/);
  const key = Buffer.from(keyLines[1] ?? "", "base64");
  const signature = Buffer.from(lines[1] ?? "", "base64");
  const commentSignature = Buffer.from(lines[3] ?? "", "base64");
  if (
    keyLines.length !== 2 ||
    lines.length !== 4 ||
    key.length !== 42 ||
    signature.length !== 74 ||
    commentSignature.length !== 64 ||
    !["Ed", "ED"].includes(key.subarray(0, 2).toString()) ||
    signature.subarray(0, 2).toString() !== "ED" ||
    !key.subarray(2, 10).equals(signature.subarray(2, 10)) ||
    !lines[2].startsWith("trusted comment: ")
  )
    throw new Error("release_signature_format_invalid");
  const publicKey = createPublicKey({
    key: Buffer.concat([
      Buffer.from("302a300506032b6570032100", "hex"),
      key.subarray(10),
    ]),
    format: "der",
    type: "spki",
  });
  const signed = signature.subarray(10);
  if (
    !verify(
      null,
      Buffer.from(hashFile(file, "blake2b512"), "hex"),
      publicKey,
      signed,
    ) ||
    !verify(
      null,
      Buffer.concat([signed, Buffer.from(lines[2].slice(17))]),
      publicKey,
      commentSignature,
    )
  ) {
    throw new Error("release_updater_signature_invalid");
  }
}

/** The archives beside the app hold the SSH Host programs it lists, and an app
 * that lists some has their archives. */
function checkAppHostTools(directory, tag) {
  const unpacked = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-app-"));
  const lists = "Dure.app/Contents/Resources/resources/hmux-remote";
  try {
    // An app without that folder has no lists, which the check then sees.
    spawnSync("tar", ["-xzf", path.resolve(directory, MACOS_ARCHIVE), "-C", unpacked, lists], { stdio: "ignore" });
    return checkHostToolArchives(path.join(unpacked, lists), directory, releaseVersion(tag));
  } finally {
    fs.rmSync(unpacked, { recursive: true, force: true });
  }
}

export function inspectReleaseFiles(directory, tag, publicKey) {
  const present = fs.readdirSync(directory).sort();
  const hostTools = present.some(isHostToolArchive);
  const linux = present.filter((name) => !isHostToolArchive(name)).length !== macosReleaseAssetNames(tag).length;
  const backend = linux && withBackendPayloads(present, tag);
  const names = releaseAssetNames(tag, { linux, backend, hostTools });
  assert.deepEqual(present, names, "release_asset_set_required");
  const assets = names.map((name) => {
    const file = path.join(directory, name);
    const stat = fs.lstatSync(file);
    if (!stat.isFile() || stat.size <= 0)
      throw new Error("release_asset_not_regular");
    return { name, size: stat.size, digest: `sha256:${hashFile(file)}` };
  });
  const bytes = fs.readFileSync(path.join(directory, "latest.json"));
  const read = (name) => fs.readFileSync(path.join(directory, name), "utf8").trim();
  const signature = read(`${MACOS_ARCHIVE}.sig`);
  planFeedUpdate({ tag, bytes, signature, previous: null });
  const manifest = JSON.parse(bytes);
  if (
    manifest.platforms["darwin-aarch64"].url !==
    `https://github.com/${RELEASE_REPOSITORY}/releases/download/${tag}/${MACOS_ARCHIVE}`
  ) {
    throw new Error("release_manifest_source_repository_mismatch");
  }
  if ((Object.keys(manifest.platforms).length > 1) !== linux)
    throw new Error("release_manifest_platform_set_mismatch");
  verifyUpdaterSignature(
    path.join(directory, MACOS_ARCHIVE),
    publicKey,
    signature,
  );
  const listed = checkAppHostTools(directory, tag);
  if (linux) {
    const version = releaseVersion(tag);
    // A repeated half of a release may have built the programs anew.
    for (const { file } of LINUX_UPDATER_PACKAGES.filter(({ platform }) => platform.endsWith("-deb"))) {
      if (!isDeepStrictEqual(debHostTools(path.join(directory, file(version))), linuxHostTools(listed)))
        throw new Error(`host_tools_linux_package_mismatch: ${file(version)}`);
    }
    for (const entry of LINUX_UPDATER_PACKAGES) {
      const file = entry.file(version);
      const packageSignature = read(`${file}.sig`);
      if (manifest.platforms[entry.platform].signature !== packageSignature)
        throw new Error(`release_manifest_linux_binding_mismatch: ${entry.platform}`);
      verifyUpdaterSignature(path.join(directory, file), publicKey, packageSignature);
    }
    for (const entry of backend ? LINUX_BACKEND_PAYLOADS : []) {
      const file = entry.file(version);
      verifyUpdaterSignature(path.join(directory, file), publicKey, read(`${file}.sig`));
    }
  }
  return { assets, bytes, signature, linux };
}

/** One release directory from the macOS build's four files and the signed
 * Linux packages. The macOS manifest gains the Linux entries deterministically,
 * so staging and later verification derive identical latest.json bytes. */
export function assembleReleaseFiles({ tag, macos, linux, output }) {
  const macosNames = releaseAssetNames(tag, { hostTools: fs.readdirSync(macos).some(isHostToolArchive) });
  const signedLinux = fs.readdirSync(linux).sort();
  const linuxNames = linuxReleaseAssetNames(tag, { backend: withBackendPayloads(signedLinux, tag) });
  assert.deepEqual(fs.readdirSync(macos).sort(), macosNames, "release_macos_assets_required");
  assert.deepEqual(signedLinux, linuxNames, "release_linux_assets_required");
  fs.mkdirSync(output);
  const copy = (from, name) => {
    const source = path.join(from, name);
    if (!fs.lstatSync(source).isFile()) throw new Error("release_asset_not_regular");
    fs.copyFileSync(source, path.join(output, name), fs.constants.COPYFILE_EXCL);
  };
  for (const name of macosNames.filter((name) => name !== "latest.json")) copy(macos, name);
  for (const name of linuxNames) copy(linux, name);
  fs.writeFileSync(
    path.join(output, "latest.json"),
    withLinuxPlatforms(fs.readFileSync(path.join(macos, "latest.json")), (file) =>
      fs.readFileSync(path.join(linux, `${file}.sig`), "utf8")),
    { flag: "wx" },
  );
  return output;
}

/** Missing-only reconciliation: neither a draft nor a retry permits replacement. */
export function missingReleaseAssets(
  expected,
  remote,
  { complete = false } = {},
) {
  if (
    !Array.isArray(remote) ||
    new Set(remote.map((asset) => asset.name)).size !== remote.length
  )
    throw new Error("release_asset_inventory_invalid");
  for (const actual of remote) {
    const wanted = expected.find((asset) => asset.name === actual.name);
    if (
      !wanted ||
      actual.state !== "uploaded" ||
      wanted.size !== actual.size ||
      wanted.digest !== actual.digest
    ) {
      throw new Error(`release_asset_mismatch: ${actual.name}`);
    }
  }
  const missing = expected.filter(
    (asset) => !remote.some((actual) => actual.name === asset.name),
  );
  if (complete && missing.length) throw new Error("release_assets_incomplete");
  return missing;
}

/** What `verify`, `publish`, `metadata-only` and `recover-draft` record once
 * every comparison passed. `assets` holds the size and SHA-256 of the bytes
 * they compared; `toolingSha` is the clean tooling checkout's commit, or null;
 * `verifyReceipt` is the verify receipt a publish reused, as `readVerifyReceipt` read it. */
export function releaseReceipt({
  command, tag, proof, release, assets, recovery, runConclusion, toolingSha, verifyReceipt,
}) {
  return {
    tag,
    proof,
    releaseId: release.id,
    draft: release.draft,
    assets,
    command,
    toolingSha,
    metadataUpdated: command !== "verify" && release.draft === false,
    ...(recovery ? { draftRecovery: recovery, originalRunConclusion: runConclusion } : {}),
    ...(verifyReceipt ? { verifyReceipt } : {}),
    nativeAcceptance: "Operator prerequisite; not inferred from these integrity checks",
  };
}

/** The receipt.json a `verify` wrote, as `{ path, sha256, receipt }`: a regular
 * file of this user with mode 0600, in its own evidence folder (mode 0700)
 * directly under the temporary folder. Anything else is refused. */
export function readVerifyReceipt(file, root = os.tmpdir()) {
  const folder = fs.realpathSync(path.dirname(path.resolve(file)));
  if (path.basename(file) !== "receipt.json" || path.dirname(folder) !== fs.realpathSync(root) ||
    !path.basename(folder).startsWith("dure-public-release-"))
    throw new Error("release_verify_receipt_location: name the receipt.json in the Release evidence folder verify printed");
  const owned = (stat, mode) => stat.uid === process.getuid() && (stat.mode & 0o777) === mode;
  const receiptPath = path.join(folder, "receipt.json");
  const fd = fs.openSync(receiptPath, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
  try {
    const stat = fs.fstatSync(fd);
    if (!stat.isFile() || !owned(stat, 0o600) || !owned(fs.statSync(folder), 0o700))
      throw new Error("release_verify_receipt_unsafe: verify writes it as this user, mode 0600, in a 0700 folder");
    const bytes = fs.readFileSync(fd);
    return { path: receiptPath, sha256: createHash("sha256").update(bytes).digest("hex"), receipt: JSON.parse(bytes) };
  } finally {
    fs.closeSync(fd);
  }
}

const isAssetRecord = (asset) =>
  isDeepStrictEqual(Object.keys(asset ?? {}).sort(), ["digest", "name", "size"]) &&
  Number.isSafeInteger(asset.size) && asset.size > 0 && /^sha256:[\da-f]{64}$/.test(asset.digest);

/** The assets a `verify` receipt compared byte for byte with the run's signed
 * build, while `release` is that same draft and still holds exactly those
 * assets by name, size and digest, and the same clean tooling commit runs:
 * `{ assets }`. A publish then needs neither download again. Otherwise
 * `{ mismatch }` names the first difference. */
export function verifiedReleaseAssets(receipt, { tag, proof, release, linux, recovery, toolingSha }) {
  if (!toolingSha) return { mismatch: "tooling (uncommitted changes)" };
  const names = Array.isArray(receipt?.assets) && receipt.assets.every(isAssetRecord)
    ? receipt.assets.map((asset) => asset.name)
    : null;
  // A draft from before the backend payloads verified without them.
  const backend = linux && names !== null && withBackendPayloads(names, tag);
  const hostTools = names !== null && names.some(isHostToolArchive);
  const difference = [
    ["command", receipt?.command, "verify"],
    ["tooling", receipt?.toolingSha, toolingSha],
    ["tag", receipt?.tag, tag],
    ["proof", receipt?.proof, proof],
    ["draft", [receipt?.releaseId, receipt?.draft], [release.id, true]],
    ["draft recovery", receipt?.draftRecovery ?? null, recovery ?? null],
    ["assets", names, releaseAssetNames(tag, { linux, backend, hostTools })],
  ].find(([, actual, expected]) => !isDeepStrictEqual(actual, expected));
  if (difference) return { mismatch: difference[0] };
  try {
    missingReleaseAssets(receipt.assets, release.assets, { complete: true });
  } catch (error) {
    return { mismatch: error.message };
  }
  return { assets: receipt.assets };
}
