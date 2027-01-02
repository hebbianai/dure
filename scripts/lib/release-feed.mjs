import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { compareVersions, parseVersion } from "./release-version.mjs";
import { isWhatsNewList } from "./whats-new.mjs";

/** The two update feeds in the compatibility repository (#2865). Beta gets
 * every version at once; Stable only one that `release-public.mjs stable`
 * promoted. Both offer the same signed files. The app reads them from
 * `src-tauri/src/app_update.rs`. */
export const RELEASE_FEEDS = Object.freeze(Object.fromEntries(["beta", "stable"].map((channel) => {
  const path = `${channel}/latest.json`;
  return [channel, Object.freeze({
    path,
    url: `https://raw.githubusercontent.com/hebbianai/hebbian-releases/main/${path}`,
  })];
})));

/** Linux packages a release may carry, keyed by the updater's installer target
 * (`{os}-{arch}-{installer}`). File names are Tauri's own bundle names. A
 * release carries all of them or none, so no Linux install sees a partial set. */
export const LINUX_UPDATER_PACKAGES = Object.freeze([
  { platform: "linux-aarch64-appimage", arch: "aarch64", file: (version) => `Dure_${version}_aarch64.AppImage` },
  { platform: "linux-aarch64-deb", arch: "aarch64", file: (version) => `Dure_${version}_arm64.deb` },
  { platform: "linux-x86_64-appimage", arch: "x86_64", file: (version) => `Dure_${version}_amd64.AppImage` },
  { platform: "linux-x86_64-deb", arch: "x86_64", file: (version) => `Dure_${version}_amd64.deb` },
]);

const releaseUrl = (repository, version, file) =>
  `https://github.com/${repository}/releases/download/v${version}/${file}`;

const updaterEntry = (entry) =>
  Object.keys(entry ?? {}).sort().join() === "signature,url" &&
  typeof entry.signature === "string" && entry.signature.trim() !== "";

function manifest(bytes, channel = "beta") {
  const value = JSON.parse(bytes.toString("utf8"));
  const version = parseVersion(value.version);
  const platform = value.platforms?.["darwin-aarch64"];
  const platforms = Object.keys(value.platforms ?? {});
  const linux = platforms.length > 1;
  const expected = ["darwin-aarch64", ...(linux ? LINUX_UPDATER_PACKAGES.map((entry) => entry.platform) : [])];
  if (
    value.channel !== channel ||
    Object.keys(value).filter((key) => key !== "whats_new").sort().join() !== "channel,platforms,pub_date,version" ||
    (Object.hasOwn(value, "whats_new") && !isWhatsNewList(value.whats_new)) ||
    typeof value.pub_date !== "string" || !Number.isFinite(Date.parse(value.pub_date)) ||
    !version.every(Number.isSafeInteger) ||
    platforms.join() !== expected.join() ||
    !updaterEntry(platform) ||
    !["hebbianai/hebbian-releases", "hebbianai/dure"].some(
      repository => platform.url === releaseUrl(repository, value.version, "Dure.app.tar.gz"),
    ) ||
    // Linux packages are only published from the public source repository.
    (linux && !LINUX_UPDATER_PACKAGES.every((entry) => {
      const linuxPlatform = value.platforms[entry.platform];
      return updaterEntry(linuxPlatform) &&
        linuxPlatform.url === releaseUrl("hebbianai/dure", value.version, entry.file(value.version));
    }))
  ) throw new Error(`${channel}_manifest_invalid: require ${channel} macOS ARM64, optionally every Linux package, and immutable archive URLs/signatures`);
  return value;
}

/** The Stable feed's bytes for a release, from the `latest.json` it was
 * published with: the same files and signatures, named for Stable. */
export function stableManifest(bytes) {
  const value = manifest(bytes);
  const promoted = Buffer.from(`${JSON.stringify({ ...value, channel: "stable" }, null, 2)}\n`);
  manifest(promoted, "stable");
  return promoted;
}

/** Add every Linux package to a macOS-only manifest without changing any of
 * its existing bytes, so the same inputs always produce the same feed. */
export function withLinuxPlatforms(bytes, readSignature) {
  const value = manifest(bytes);
  if (Object.keys(value.platforms).length !== 1) {
    throw new Error("beta_manifest_linux_already_present");
  }
  for (const entry of LINUX_UPDATER_PACKAGES) {
    const file = entry.file(value.version);
    value.platforms[entry.platform] = {
      signature: readSignature(file).trim(),
      url: releaseUrl("hebbianai/dure", value.version, file),
    };
  }
  const merged = Buffer.from(`${JSON.stringify(value, null, 2)}\n`);
  manifest(merged);
  return merged;
}

/** The public versioned bytes own the channel update. GitHub's prior blob SHA
 * fences the only mutable file; a conflict must be reobserved by the caller.
 * A feed only moves forward: an older version would be offered to apps that
 * already have a newer one. */
export function planFeedUpdate({ channel = "beta", tag, bytes, signature, previous }) {
  const next = manifest(bytes, channel);
  if (`v${next.version}` !== tag || next.platforms["darwin-aarch64"].signature !== signature.trim()) {
    throw new Error(`${channel}_manifest_binding_mismatch: version or updater signature differs`);
  }
  let sha;
  if (previous) {
    if (previous.type !== "file" || previous.path !== RELEASE_FEEDS[channel].path || previous.encoding !== "base64" || !/^[0-9a-f]{40}$/.test(previous.sha)) {
      throw new Error(`${channel}_metadata_file_invalid`);
    }
    const priorBytes = Buffer.from(previous.content, "base64");
    const digest = createHash("sha1").update(`blob ${priorBytes.length}\0`).update(priorBytes).digest("hex");
    if (digest !== previous.sha) throw new Error(`${channel}_metadata_blob_mismatch`);
    const prior = manifest(priorBytes, channel);
    const left = parseVersion(prior.version);
    const right = parseVersion(next.version);
    const different = left.findIndex((part, index) => part !== right[index]);
    if (different < 0) {
      if (!bytes.equals(priorBytes)) throw new Error(`${channel}_metadata_same_version_mismatch`);
      return null;
    }
    if (left[different] > right[different]) throw new Error(`${channel}_metadata_downgrade_refused`);
    sha = previous.sha;
  }
  return {
    message: `Update Dure ${channel} metadata to ${tag}`,
    branch: "main",
    content: bytes.toString("base64"),
    ...(sha ? { sha } : {}),
  };
}

/** The contents API can return the old blob briefly after a PUT commits,
 * even when the PUT response was lost. Retry only the read. */
export function writeFeed({ channel, tag, bytes, signature }, { read, write, interval, wait, sleep }) {
  const plan = () => planFeedUpdate({ channel, tag, bytes, signature, previous: read() });
  const update = plan();
  let writeError;
  if (update) {
    try {
      write(update);
    } catch (error) {
      writeError = error;
    }
  }
  const deadline = performance.now() + wait;
  while (plan() !== null) {
    const remaining = deadline - performance.now();
    if (!update || remaining <= 0)
      throw writeError ?? new Error(`${channel}_metadata_readback_mismatch`);
    sleep(Math.min(interval, remaining));
  }
}

/** Poll the anonymous URL a written feed is served at until it serves
 * `bytes`: raw.githubusercontent.com caches a feed for up to five minutes,
 * and disagreement after `polls` checks stays red. */
export function awaitServedFeed(channel, bytes, { fetchServed, interval, polls, sleep }) {
  for (let poll = 0; ; poll++) {
    let served = null;
    try {
      served = fetchServed();
    } catch (error) {
      // The cache can keep answering 404 for a feed this write created, as
      // for the first Stable version: that is other bytes, polled again.
      if (error.status !== 22 || !/\b404\b/.test(String(error.stderr ?? ""))) throw error;
    }
    if (served?.equals(bytes)) return;
    if (poll >= polls)
      throw new Error(
        `${channel}_metadata_anonymous_readback_mismatch: resume ${channel === "beta" ? "metadata-only" : "stable"}; do not recreate assets`,
      );
    console.warn(
      `Anonymous ${channel} feed still serves other bytes; checking again (${poll + 1} of ${polls})`,
    );
    sleep(interval);
  }
}

/** How long a version is used on Beta before it may reach Stable. */
const DAY_ON_BETA_MS = 24 * 60 * 60 * 1000;
/** The label of a serious report that holds every version back from Stable. */
export const STABLE_BLOCKER_LABEL = "blocks:stable";

/** Refuse `release` unless it has proved itself on Beta. `openReports()` reads
 * the open issues labelled STABLE_BLOCKER_LABEL; `betaFeed()` reads the Beta
 * feed as the contents API holds it, or null before it exists. */
export function stableAdmission(release, proof, { openReports, betaFeed }) {
  if (proof.verification !== "full")
    throw new Error(`stable_requires_full_regression: ${release.tag_name} was released with verification=${proof.verification}; the full regression comes before Stable`);
  const published = Date.parse(release.published_at);
  assert(Number.isFinite(published), "stable_publication_time_unreadable");
  const ready = published + DAY_ON_BETA_MS;
  if (Date.now() < ready)
    throw new Error(`stable_needs_a_day_on_beta: ${release.tag_name} has been on Beta since ${release.published_at}; promote it after ${new Date(ready).toISOString()}`);
  const reports = openReports();
  assert(Array.isArray(reports), "stable_reports_unreadable");
  const open = reports.filter((issue) => !issue.pull_request);
  if (open.length > 0)
    throw new Error(`stable_blocked_by_open_reports: ${open.map((issue) => `#${issue.number}`).join(", ")} labelled ${STABLE_BLOCKER_LABEL}`);
  // Publishing can stop before the Beta feed moves: then nobody had it.
  const beta = betaFeed();
  const offered = beta && JSON.parse(Buffer.from(beta.content, "base64")).version;
  if (!offered || compareVersions(offered, release.tag_name.slice(1)) < 0)
    throw new Error(`stable_not_on_beta: the Beta feed offers ${offered ?? "nothing"}, so ${release.tag_name} has not been on Beta; resume metadata-only first`);
}
