import { createWriteStream } from "node:fs";
import { join } from "node:path";
import { Readable, Transform } from "node:stream";
import { pipeline } from "node:stream/promises";
import { RELEASE_REPOSITORY, releaseAssetUrl } from "./release-assets.mjs";
import {
  DURE_UPDATER_PUBLIC_KEY,
  hashFile,
  verifyUpdaterSignature,
} from "./updater-signature.mjs";

// One asset of a published Dure release, checked twice before anyone runs it:
// its bytes match the SHA-256 digest GitHub recorded at upload, and its
// updater signature verifies against the key the app's own updates trust,
// with the asset's name in the signed comment.

const GITHUB_API = "https://api.github.com";
const LOOKUP_DEADLINE_MS = 30_000;
const DOWNLOAD_DEADLINE_MS = 20 * 60_000;
const MAX_RELEASE_BYTES = 4 * 1024 * 1024;
const MAX_SIGNATURE_BYTES = 4 * 1024;
const MAX_ASSET_BYTES = 1024 * 1024 * 1024;
const SHA256_DIGEST = /^sha256:([0-9a-f]{64})$/;
const RELEASE_VERSION = /^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})$/;
const REQUEST_HEADERS = Object.freeze({
  Accept: "application/vnd.github+json",
  "User-Agent": "dure-cli",
});

const MESSAGES = Object.freeze({
  release_version_invalid: "this Dure CLI has no release version to install",
  release_unavailable: "that Dure release is not published",
  release_lookup_failed: "could not read the Dure release from GitHub",
  release_asset_missing: "that Dure release has no package for this host",
  release_download_failed: "could not download the Dure release package",
  release_asset_mismatch:
    "the downloaded Dure package does not match the digest its release recorded; nothing was installed",
  release_signature_invalid:
    "the downloaded Dure package is not signed with Dure's release key; nothing was installed",
});

export class ReleaseDownloadError extends Error {
  constructor(code, { detail, cause } = {}) {
    const message = MESSAGES[code];
    super(detail === undefined ? message : `${message}: ${detail}`, { cause });
    this.code = code;
    this.name = "ReleaseDownloadError";
  }
}

function fail(code, options) {
  throw new ReleaseDownloadError(code, options);
}

async function request(fetchImpl, url, deadlineMs, failure, headers = REQUEST_HEADERS) {
  let response;
  try {
    response = await fetchImpl(url, {
      headers,
      redirect: "follow",
      signal: AbortSignal.timeout(deadlineMs),
    });
  } catch (error) {
    fail(failure, { cause: error, detail: error?.name ?? "network error" });
  }
  return response;
}

/** A small response body, read only up to `maxBytes`; with `cut`, what
 * comes past them is left unread instead of refused. */
async function boundedBytes(response, maxBytes, failure, { cut = false } = {}) {
  const chunks = [];
  let size = 0;
  // Leaving the loop early cancels the rest of the body.
  for await (const chunk of response.body ?? []) {
    size += chunk.byteLength;
    chunks.push(Buffer.from(chunk));
    if (size > maxBytes) {
      if (!cut) fail(failure, { detail: "response too large" });
      break;
    }
  }
  return Buffer.concat(chunks).subarray(0, maxBytes);
}

/** The release's assets by name, from GitHub's record of the published release. */
async function releaseAssets(fetchImpl, repository, version) {
  const response = await request(
    fetchImpl,
    `${GITHUB_API}/repos/${repository}/releases/tags/v${version}`,
    LOOKUP_DEADLINE_MS,
    "release_lookup_failed",
  );
  if (response.status === 404) fail("release_unavailable", { detail: `v${version}` });
  if (!response.ok) fail("release_lookup_failed", { detail: `HTTP ${response.status}` });
  let release;
  try {
    release = JSON.parse(
      (await boundedBytes(response, MAX_RELEASE_BYTES, "release_lookup_failed")).toString("utf8"),
    );
  } catch (error) {
    if (error instanceof ReleaseDownloadError) throw error;
    fail("release_lookup_failed", { detail: "unreadable release" });
  }
  if (release?.draft !== false || !Array.isArray(release.assets)) {
    fail("release_unavailable", { detail: `v${version}` });
  }
  return new Map(release.assets.map((asset) => [asset?.name, asset]));
}

async function download(fetchImpl, url, file, expectedSize) {
  const response = await request(fetchImpl, url, DOWNLOAD_DEADLINE_MS, "release_download_failed");
  if (!response.ok || !response.body) {
    fail("release_download_failed", { detail: `HTTP ${response.status}` });
  }
  let received = 0;
  const bounded = new Transform({
    transform(chunk, _encoding, callback) {
      received += chunk.byteLength;
      callback(received > expectedSize ? new Error("larger than recorded") : null, chunk);
    },
  });
  try {
    await pipeline(
      Readable.fromWeb(response.body),
      bounded,
      createWriteStream(file, { flags: "wx", mode: 0o600 }),
    );
  } catch (error) {
    fail("release_download_failed", { cause: error, detail: error?.message });
  }
  if (received !== expectedSize) {
    fail("release_asset_mismatch", { detail: "size differs from the release record" });
  }
}

/** Release `v<version>`'s asset `name`, as GitHub recorded it: its size and
 * digest, and that it is signed. */
async function publishedAsset(fetchImpl, repository, version, name) {
  if (!RELEASE_VERSION.test(version ?? "")) fail("release_version_invalid", { detail: version });
  const assets = await releaseAssets(fetchImpl, repository, version);
  const asset = assets.get(name);
  const digest = SHA256_DIGEST.exec(asset?.digest ?? "")?.[1];
  if (
    !digest ||
    !Number.isSafeInteger(asset.size) ||
    asset.size < 1 ||
    asset.size > MAX_ASSET_BYTES ||
    !assets.has(`${name}.sig`)
  ) {
    fail("release_asset_missing", { detail: name });
  }
  return { size: asset.size, digest };
}

/**
 * Bytes `[start, end]` of release `v<version>`'s asset `name`, where
 * `range(size)` names them from the asset's recorded size, to read what it
 * says of itself before anyone downloads it whole. Nothing here is verified:
 * what installs is downloaded whole and checked by
 * `downloadVerifiedReleaseAsset`.
 */
export async function readReleaseAssetRange({
  version,
  name,
  range,
  fetchImpl = fetch,
  repository = RELEASE_REPOSITORY,
}) {
  const { size } = await publishedAsset(fetchImpl, repository, version, name);
  const [start, end] = range(size).map((offset) => Math.min(Math.max(offset, 0), size - 1));
  const response = await request(
    fetchImpl,
    releaseAssetUrl(repository, version, name),
    LOOKUP_DEADLINE_MS,
    "release_download_failed",
    { ...REQUEST_HEADERS, Range: `bytes=${start}-${end}` },
  );
  // A server that ignores the range sends the whole asset; only one that
  // starts at its first byte can be read so. A range of another asset than
  // the one the release recorded, as when it was replaced meanwhile, is not
  // taken.
  const served = response.headers?.get?.("content-range");
  if (
    (response.status === 206 && served && served !== `bytes ${start}-${end}/${size}`) ||
    (response.status !== 206 && !(response.status === 200 && start === 0))
  ) {
    await response.body?.cancel?.().catch(() => {});
    fail("release_download_failed", {
      detail:
        response.status === 200
          ? "the server sent the whole asset, not the byte range asked for"
          : `HTTP ${response.status}`,
    });
  }
  let bytes;
  try {
    bytes = await boundedBytes(response, end - start + 1, "release_download_failed", { cut: true });
  } catch (error) {
    if (error instanceof ReleaseDownloadError) throw error;
    fail("release_download_failed", { cause: error, detail: error?.name ?? "network error" });
  }
  if (bytes.length !== end - start + 1) {
    fail("release_download_failed", { detail: "the asset ended early" });
  }
  return bytes;
}

/**
 * Download one asset of release `v<version>` into `directory` and verify it.
 * Resolves `{ file, name, size, sha256 }` only for bytes that match the
 * release's recorded digest and carry Dure's updater signature for `name`.
 * `onStart({ size })` hears the asset's recorded size once the release names
 * it, before anything of it is downloaded.
 */
export async function downloadVerifiedReleaseAsset({
  version,
  name,
  directory,
  fetchImpl = fetch,
  publicKey = DURE_UPDATER_PUBLIC_KEY,
  repository = RELEASE_REPOSITORY,
  onStart = () => {},
}) {
  const asset = await publishedAsset(fetchImpl, repository, version, name);
  onStart({ size: asset.size });
  const { digest } = asset;
  const signatureResponse = await request(
    fetchImpl,
    releaseAssetUrl(repository, version, `${name}.sig`),
    LOOKUP_DEADLINE_MS,
    "release_download_failed",
  );
  if (!signatureResponse.ok) {
    fail("release_download_failed", { detail: `HTTP ${signatureResponse.status}` });
  }
  const signature = (
    await boundedBytes(signatureResponse, MAX_SIGNATURE_BYTES, "release_signature_invalid")
  ).toString("utf8");
  const file = join(directory, name);
  await download(fetchImpl, releaseAssetUrl(repository, version, name), file, asset.size);
  if (hashFile(file) !== digest) fail("release_asset_mismatch");
  let signed;
  try {
    signed = verifyUpdaterSignature(file, publicKey, signature.trim());
  } catch (error) {
    fail("release_signature_invalid", { cause: error });
  }
  if (signed.file !== name) {
    fail("release_signature_invalid", { detail: "signed for another file" });
  }
  return { file, name, size: asset.size, sha256: digest };
}
