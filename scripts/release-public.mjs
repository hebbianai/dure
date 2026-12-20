#!/usr/bin/env node
// First, so that no module below copies the tag deploy key into its environment.
import { releaseTagKey } from "./lib/release-tag-key.mjs";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { RELEASE_FEEDS, planFeedUpdate, stableManifest } from "./lib/release-feed.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { draftReleaseNotes } from "./lib/release-notes.mjs";
import { releaseSelectionReader, releaseVersionFloor } from "./lib/release-version-floor.mjs";
import {
  RELEASE_CANDIDATE_FILES,
  releaseCargoWorkspacesAt,
} from "./lib/release-candidate.mjs";
import { releasePushRemote } from "./lib/release-push.mjs";
import {
  ciEvidenceGaps,
  exactCiEvidenceRuns,
  normalizeFullCommitSha,
} from "./lib/release-gate.mjs";
import {
  COMPATIBILITY_REPOSITORY,
  LINUX_SIGNING_JOB,
  RELEASE_REPOSITORY,
  assembleReleaseFiles,
  draftRecovery,
  environmentReleaseAdmission,
  expectedVersionFiles,
  inspectReleaseFiles,
  isReleaseRunJob,
  listReleases,
  missingReleaseAssets,
  readVerifyReceipt,
  releaseProvenance,
  releaseReceipt,
  releaseSelectionRecord,
  releaseVersion,
  verifiedReleaseAssets,
} from "./lib/public-release-contract.mjs";
import {
  VERSION_FILES,
  compareVersions,
  readUnifiedVersion,
  readVersionText,
} from "./lib/release-version.mjs";

const [command, ...args] = process.argv.slice(2);
const environment = withoutLocalGitOverrides();
const run = (bin, argv, options = {}) =>
  execFileSync(bin, argv, {
    env: environment,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
    ...options,
  });
const git = (...argv) => run("git", argv).trim();
const gh = (...argv) => run("gh", argv);
const sleep = (milliseconds) =>
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, milliseconds);
// Waits are configurable only so fixtures need not spend real time on them.
function duration(name, fallback) {
  const source = process.env[name];
  if (source === undefined || source === "") return fallback;
  const value = Number(source);
  if (!Number.isSafeInteger(value) || value < 0)
    throw new Error(`${name} must be a nonnegative integer`);
  return value;
}

const DOWNLOAD_ATTEMPTS = 3;
// gh reports Go network errors and HTTP status lines; curl reports exit codes.
const TRANSPORT_FAILURE =
  /operation timed out|i\/o timeout|TLS handshake timeout|connection (?:reset|refused)|broken pipe|unexpected EOF|context deadline exceeded|Client\.Timeout|no such host|stream error|GOAWAY|HTTP (?:429|5\d\d)\b|returned error:? (?:429|5\d\d)\b/i;
const CURL_TRANSPORT_EXIT = new Set([5, 6, 7, 16, 18, 28, 35, 52, 55, 56, 92]);

/** Repeat a read-only download after a transport failure only. `reset`
 * restores an empty destination first, so each attempt yields complete files
 * for the unchanged comparison that follows. */
function download(label, fetch, { reset = () => {}, curl = false } = {}) {
  const delay = duration("DURE_RELEASE_DOWNLOAD_RETRY_MS", 5_000);
  for (let attempt = 1; ; attempt++) {
    reset();
    try {
      return fetch();
    } catch (error) {
      const transport =
        (curl && CURL_TRANSPORT_EXIT.has(error.status)) ||
        TRANSPORT_FAILURE.test(String(error.stderr ?? ""));
      if (!transport || attempt === DOWNLOAD_ATTEMPTS) throw error;
      console.warn(
        `${label}: transport failure on attempt ${attempt} of ${DOWNLOAD_ATTEMPTS}; retrying`,
      );
      sleep(delay * 2 ** (attempt - 1));
    }
  }
}
const emptyDirectory = (directory) => () => {
  fs.rmSync(directory, { recursive: true, force: true });
  fs.mkdirSync(directory);
};
function api(route, { absent = false, input, compatibility = false } = {}) {
  try {
    const env =
      compatibility && process.env.DURE_BETA_FEED_TOKEN
        ? { ...environment, GH_TOKEN: process.env.DURE_BETA_FEED_TOKEN }
        : environment;
    const argv = [
      "api",
      route,
      ...(input ? ["--method", "PUT", "--input", "-"] : []),
    ];
    return JSON.parse(
      run("gh", argv, {
        env,
        input: input ? JSON.stringify(input) : undefined,
        stdio: [input ? "pipe" : "ignore", "pipe", "pipe"],
      }),
    );
  } catch (error) {
    let response;
    try {
      response = JSON.parse(error.stdout?.toString() ?? "null");
    } catch {
      /* Preserve non-JSON transport errors. */
    }
    if (absent && String(response?.status) === "404") return null;
    throw error;
  }
}
function release(tag) {
  const published = api(`repos/${RELEASE_REPOSITORY}/releases/tags/${tag}`, { absent: true });
  if (published) return published;
  // The tag endpoint returns published releases. Authenticated listing also
  // returns drafts; an absent public tag must never create a duplicate draft.
  const matches = listReleases(api).filter((entry) => entry.tag_name === tag);
  assert(matches.length <= 1, "release_draft_ambiguous");
  const match = matches[0];
  if (!match) return null;
  assert(Number.isSafeInteger(match.id) && match.id > 0, "release_draft_id_invalid");
  // Draft listings can omit uploaded assets. Validate the current inventory
  // from the detail endpoint after uniquely identifying the release.
  const detail = api(`repos/${RELEASE_REPOSITORY}/releases/${match.id}`);
  assert(detail?.id === match.id && detail.tag_name === tag,
    "release_draft_identity_mismatch");
  return detail;
}
const output = (values) => {
  console.log(JSON.stringify(values));
  if (process.env.GITHUB_OUTPUT)
    fs.appendFileSync(
      process.env.GITHUB_OUTPUT,
      Object.entries(values)
        .map(([key, value]) => `${key}=${value}\n`)
        .join(""),
    );
};

function admission(source, current) {
  const log = (line) => console.error(`release version: ${line}; the next version comes from main's files`);
  const readSelection = releaseSelectionReader((runId, directory) =>
    gh("run", "download", runId, "--repo", RELEASE_REPOSITORY, "--name", "release-selection", "--dir", directory));
  const published = releaseVersionFloor({
    api: (route) => api(route, { absent: true }),
    readSelection,
    repository: RELEASE_REPOSITORY,
    sourceSha: source,
    workflowSha: process.env.GITHUB_SHA,
    // Only a rerun of the version step can find the tag it pushed before.
    currentRunId: command === "version" && Number(process.env.GITHUB_RUN_ATTEMPT || 1) > 1 ? process.env.GITHUB_RUN_ID : null,
    // The version step runs after the long verification: wait out more of a GitHub outage.
    attempts: command === "version" ? 6 : 3,
    log,
  });
  return environmentReleaseAdmission(process.env, source, current, published);
}

function sourceRef() {
  const ref = process.env.REQUESTED_SOURCE_REF || "main";
  assert(!/[\s\x00-\x1f\x7f]/.test(ref), "release_source_ref_invalid");
  assert(
    !ref.startsWith("refs/") || /^refs\/(heads|tags)\//.test(ref),
    "release_source_ref_invalid",
  );
  assert(!ref.includes("@{"), "release_source_ref_invalid");
  // Git owns ref syntax; never interpret shell expressions, revision ranges or PR refs.
  git("check-ref-format", "--branch", ref);
  return ref;
}

function requireReleaseAdmin() {
  const actors = new Set([
    process.env.GITHUB_ACTOR,
    process.env.GITHUB_TRIGGERING_ACTOR,
  ]);
  for (const actor of actors) {
    assert(actor && /^[a-z\d-]+$/i.test(actor), "release_admin_required");
    assert.equal(
      api(`repos/${RELEASE_REPOSITORY}/collaborators/${actor}/permission`).permission,
      "admin",
      "release_admin_required",
    );
  }
}

function exactCi(sha) {
  const runs = JSON.parse(
    gh(
      "run",
      "list",
      "--repo",
      RELEASE_REPOSITORY,
      "--commit",
      sha,
      "--workflow",
      "public-repository.yml",
      "--limit",
      "30",
      "--json",
      "headSha,status,conclusion,databaseId,event,headBranch",
    ),
  );
  // Any of these runs may carry the evidence; one can conclude success with its
  // code jobs skipped, as a documentation-only push run does.
  const observed = [];
  for (const candidate of exactCiEvidenceRuns(sha, runs)) {
    assert(
      Number.isSafeInteger(candidate.databaseId) && candidate.databaseId > 0,
      "release_exact_ci_run_id_invalid",
    );
    const gaps = ciEvidenceGaps(
      api(
        `repos/${RELEASE_REPOSITORY}/actions/runs/${candidate.databaseId}/jobs?filter=latest&per_page=100`,
      ),
    );
    if (gaps.length === 0) return;
    observed.push(`run ${candidate.databaseId}: ${gaps.join(", ")}`);
  }
  throw new Error(
    `release_exact_ci_required: ${sha} (${observed.join("; ") || "no successful run"}); ` +
      "run public-repository.yml on a ref at this commit and wait for it to succeed, " +
      `for example \`gh workflow run public-repository.yml --repo ${RELEASE_REPOSITORY} --ref main\` ` +
      "while main points at it",
  );
}

function checkVersionCommit(tagSha, sourceSha, tag) {
  const version = releaseVersion(tag);
  assert.equal(
    git("show", "-s", "--format=%P", tagSha),
    sourceSha,
    "release_single_parent_required",
  );
  const show = (file) => run("git", ["show", `${sourceSha}:${file}`]);
  const current = JSON.parse(show("package.json")).version;
  const expected = expectedVersionFiles(
    show, current, version, releaseCargoWorkspacesAt(process.cwd(), sourceSha),
  );
  const changed = git("diff", "--name-only", sourceSha, tagSha).split("\n");
  assert.deepEqual(
    changed.sort(),
    [...expected.keys()].sort(),
    "release_version_only_required",
  );
  for (const [file, bytes] of expected) {
    assert.equal(
      run("git", ["show", `${tagSha}:${file}`]),
      bytes,
      `release_version_bytes_mismatch: ${file}`,
    );
    for (const sha of [sourceSha, tagSha])
      assert(
        git("ls-tree", sha, "--", file).startsWith("100644 blob "),
        "release_version_mode_changed",
      );
  }
}

function preflight() {
  assert(args.length <= 1, "preflight accepts an optional selection receipt path");
  assert.equal(process.env.GITHUB_REPOSITORY, RELEASE_REPOSITORY);
  assert.equal(process.env.GITHUB_EVENT_NAME, "workflow_dispatch");
  assert.equal(process.env.GITHUB_REF, "refs/heads/main");
  const workflowSha = normalizeFullCommitSha(process.env.GITHUB_SHA);
  assert.equal(
    git("rev-parse", "HEAD"), workflowSha, "release_checkout_mismatch",
  );
  requireReleaseAdmin();
  // A successful source job is never reselected. Resume failed downstream jobs instead.
  assert.equal(
    process.env.GITHUB_RUN_ATTEMPT || "1", "1",
    "release_selection_rerun_forbidden: rerun failed jobs or start a new unused version",
  );
  const ref = sourceRef();
  const sourceSha = ["main", "refs/heads/main"].includes(ref)
    ? workflowSha
    : normalizeFullCommitSha(
        api(`repos/${RELEASE_REPOSITORY}/commits/${encodeURIComponent(ref)}`).sha,
      );
  git(
    "fetch", "--no-tags", `https://github.com/${RELEASE_REPOSITORY}.git`, sourceSha,
  );
  const versions = VERSION_FILES.map((file) =>
    readVersionText(file, run("git", ["show", `${sourceSha}:${file.path}`])),
  );
  assert.equal(new Set(versions).size, 1, "release_source_inventory_mismatch");
  const selected = { ...admission(sourceSha, versions[0]), sourceRef: ref };
  assert.equal(
    git("status", "--porcelain", "--untracked-files=all"),
    "",
    "release_clean_source_required",
  );
  for (const sha of new Set([sourceSha, workflowSha])) exactCi(sha);
  for (const repository of [RELEASE_REPOSITORY, COMPATIBILITY_REPOSITORY]) {
    for (const route of [
      `git/ref/tags/${selected.tag}`,
      `releases/tags/${selected.tag}`,
    ]) {
      if (api(`repos/${repository}/${route}`, { absent: true }))
        throw new Error(
          `release_version_already_reserved: ${repository}/${selected.tag}`,
        );
    }
  }
  if (
    api(`repos/${RELEASE_REPOSITORY}/git/ref/heads/release/${selected.tag}`, {
      absent: true,
    })
  )
    throw new Error("release_branch_already_reserved");
  if (args[0])
    fs.writeFileSync(
      path.resolve(args[0]),
      JSON.stringify(releaseSelectionRecord(selected, selected.tag, process.env.GITHUB_RUN_ID)),
      { flag: "wx" },
    );
  if (process.env.GITHUB_STEP_SUMMARY)
    fs.appendFileSync(
      process.env.GITHUB_STEP_SUMMARY,
      `Source ref: ${ref}\n\nFrozen source: ${sourceSha}\n\nProtected workflow: ${workflowSha}\n\nVersion: ${selected.tag}; verification: ${selected.verification}\n`,
    );
  output({ ...selected, published: selected.published ?? "" });
}

function version() {
  assert.equal(args.length, 1, "version requires the candidate directory");
  requireReleaseAdmin();
  const selected = admission(process.env.RELEASE_SOURCE_SHA, readUnifiedVersion());
  assert.equal(
    git("rev-parse", "HEAD"), selected.sourceSha, "release_checkout_mismatch",
  );
  const directory = path.resolve(args[0]);
  assert.deepEqual(fs.readdirSync(directory).sort(), [
    "candidate.json",
    "version.patch",
  ]);
  const candidate = JSON.parse(
    fs.readFileSync(path.join(directory, "candidate.json")),
  );
  const patch = fs.readFileSync(path.join(directory, "version.patch"));
  assert.equal(candidate.version, selected.version,
    `release_candidate_version_mismatch: the candidate has ${candidate.version}, this step ${selected.version}`);
  assert.deepEqual(candidate, {
    schemaVersion: 1,
    baseSha: selected.sourceSha,
    bump: process.env.RELEASE_BUMP,
    currentVersion: selected.current,
    version: selected.version,
    tag: selected.tag,
    files: RELEASE_CANDIDATE_FILES,
    patchSha256: createHash("sha256").update(patch).digest("hex"),
  });
  const existing = api(
    `repos/${RELEASE_REPOSITORY}/git/ref/tags/${selected.tag}`,
    { absent: true },
  );
  if (existing) {
    assert.equal(
      existing.object.type,
      "commit",
      "release_lightweight_tag_required",
    );
    const sha = normalizeFullCommitSha(existing.object.sha);
    git("fetch", "--no-tags", "origin", sha);
    checkVersionCommit(sha, selected.sourceSha, selected.tag);
    assert.equal(
      api(`repos/${RELEASE_REPOSITORY}/git/ref/heads/release/${selected.tag}`)
        .object.sha,
      sha,
    );
    output({
      tag: selected.tag,
      release_sha: sha,
      source_sha: selected.sourceSha,
    });
    return;
  }
  assert.equal(
    git("status", "--porcelain", "--untracked-files=all"),
    "",
    "release_clean_source_required",
  );
  git("apply", "--check", path.join(directory, "version.patch"));
  git("apply", path.join(directory, "version.patch"));
  const expected = expectedVersionFiles(
    (file) => run("git", ["show", `${selected.sourceSha}:${file}`]),
    selected.current,
    selected.version,
  );
  const changed = git("status", "--porcelain=v1", "--untracked-files=all")
    .split("\n")
    .map((line) => line.trimStart());
  assert.deepEqual(
    changed.sort(),
    RELEASE_CANDIDATE_FILES.map((file) => `M ${file}`).sort(),
  );
  for (const [file, bytes] of expected) {
    assert.equal(
      fs.readFileSync(file, "utf8"),
      bytes,
      `release_candidate_bytes_mismatch: ${file}`,
    );
    assert(
      fs.lstatSync(file).isFile(),
      "release_regular_version_file_required",
    );
  }
  git("diff", "--check");
  git("add", "--", ...RELEASE_CANDIDATE_FILES);
  git(
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "user.name=Dure release",
    "-c",
    "user.email=release@dureai.dev",
    "-c",
    "commit.gpgsign=false",
    "commit",
    "-m",
    `release: ${selected.tag}`,
  );
  const sha = git("rev-parse", "HEAD");
  checkVersionCommit(sha, selected.sourceSha, selected.tag);
  git("tag", selected.tag, sha);
  if (!process.env.GH_TOKEN) throw new Error("release_write_token_required");
  const target = `https://github.com/${RELEASE_REPOSITORY}.git`;
  const branch = `refs/heads/release/${selected.tag}`;
  const tagRef = `refs/tags/${selected.tag}`;
  assert.equal(
    git("ls-remote", "--refs", target, branch, tagRef),
    "",
    "release_refs_already_reserved",
  );
  const remote = releasePushRemote({
    repository: RELEASE_REPOSITORY,
    token: process.env.GH_TOKEN,
    key: releaseTagKey,
    environment,
  });
  console.log(`Pushing the release branch and tag with ${remote.credential}.`);
  let pushed;
  try {
    pushed = spawnSync(
      "git",
      ["-c", "core.hooksPath=/dev/null", "push", "--atomic", remote.target, `HEAD:${branch}`, `${tagRef}:${tagRef}`],
      { env: remote.env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
    );
  } finally {
    remote.cleanup();
  }
  if (pushed.status !== 0)
    console.error(`git push ended with ${pushed.status ?? pushed.signal}:\n${pushed.stderr ?? ""}`);
  const observed = git("ls-remote", "--refs", target, branch, tagRef)
    .split("\n")
    .map((line) => line.split(/\s+/));
  assert.equal(observed.length, 2, "release_atomic_push_unconfirmed");
  for (const ref of [branch, tagRef])
    assert.equal(
      observed.find((row) => row[1] === ref)?.[0],
      sha,
      "release_atomic_push_unconfirmed",
    );
  if (pushed.status !== 0)
    console.warn(
      "Release push response failed; exact remote refs confirm the atomic publication.",
    );
  output({
    tag: selected.tag,
    release_sha: sha,
    source_sha: selected.sourceSha,
  });
}

function checkDraftIdentity(released, tag, proof) {
  assert.equal(released.tag_name, tag);
  assert.equal(released.prerelease, true);
  assert.deepEqual(releaseProvenance(released), proof, "release_provenance_mismatch");
}

function completeDraft(tag, directory, assets, proof, current) {
  checkDraftIdentity(current, tag, proof);
  assert.equal(current.draft, true, "release_already_public: never stage again");
  const before = current.assets.map(({ id, name, digest, size }) => ({ id, name, digest, size }));
  for (const asset of missingReleaseAssets(assets, current.assets)) {
    try {
      gh("release", "upload", tag, "--repo", RELEASE_REPOSITORY, path.join(directory, asset.name));
    } catch (error) {
      current = release(tag);
      checkDraftIdentity(current, tag, proof);
      assert.equal(current.draft, true);
      if (missingReleaseAssets(assets, current.assets).some((missing) => missing.name === asset.name)) throw error;
    }
  }
  current = release(tag);
  checkDraftIdentity(current, tag, proof);
  assert.equal(current.draft, true);
  missingReleaseAssets(assets, current.assets, { complete: true });
  for (const asset of before)
    assert.deepEqual(current.assets.filter((item) => item.id === asset.id)
      .map(({ id, name, digest, size }) => ({ id, name, digest, size })), [asset]);
  return current;
}

/** The release tooling checkout's commit while its tracked files are unchanged, otherwise null. */
const cleanToolingSha = () => git("status", "--porcelain", "--untracked-files=no") === ""
  ? normalizeFullCommitSha(git("rev-parse", "HEAD")) : null;

function reviewedRecoveryTooling(sha, operator) {
  assert.equal(api(`repos/${RELEASE_REPOSITORY}/collaborators/${operator}/permission`).permission,
    "admin", "release_recovery_admin_required");
  const comparison = api(`repos/${RELEASE_REPOSITORY}/compare/${sha}...main`);
  assert.equal(comparison.base_commit.sha, sha, "release_recovery_tooling_unreviewed");
  assert(["identical", "ahead"].includes(comparison.status), "release_recovery_tooling_unreviewed");
  exactCi(sha);
}

function stage() {
  assert(
    args.length === 4 || args.length === 5,
    "stage requires TAG ASSET_DIRECTORY SOURCE_SHA VERIFICATION [LINUX_ASSET_DIRECTORY]",
  );
  const [tag, macosDirectory, rawSource, verification, linuxDirectory] = args;
  requireReleaseAdmin();
  const sourceSha = normalizeFullCommitSha(rawSource);
  const tagSha = git("rev-parse", "HEAD");
  const proof = {
    runId: process.env.GITHUB_RUN_ID,
    sourceRef: sourceRef(),
    workflowSha: normalizeFullCommitSha(process.env.GITHUB_SHA),
    sourceSha,
    tagSha,
    verification,
  };
  assert.equal(process.env.GITHUB_REPOSITORY, RELEASE_REPOSITORY);
  assert.equal(process.env.GITHUB_EVENT_NAME, "workflow_dispatch");
  assert.equal(process.env.GITHUB_REF, "refs/heads/main");
  assert.equal(process.env.RELEASE_SOURCE_SHA, sourceSha);
  assert.equal(
    api(`repos/${RELEASE_REPOSITORY}/git/ref/tags/${tag}`).object.sha,
    tagSha,
  );
  checkVersionCommit(tagSha, sourceSha, tag);
  const publicKey = JSON.parse(
    run("git", ["show", `${tagSha}:src-tauri/tauri.conf.json`]),
  ).plugins.updater.pubkey;
  const directory = linuxDirectory
    ? assembleReleaseFiles({
        tag,
        macos: path.resolve(macosDirectory),
        linux: path.resolve(linuxDirectory),
        output: path.join(fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-stage-")), "assets"),
      })
    : macosDirectory;
  const { assets, linux } = inspectReleaseFiles(directory, tag, publicKey);
  let current = release(tag);
  if (!current) {
    const notes = draftReleaseNotes({ tag, tagSha, sourceSha, proof, verification, linux, read: api, env: environment });
    releaseProvenance({ body: notes, tag_name: tag });
    try {
      gh(
        "release",
        "create",
        tag,
        "--repo",
        RELEASE_REPOSITORY,
        "--verify-tag",
        "--draft",
        "--prerelease",
        "--latest=false",
        "--title",
        `Dure ${tag} Public Beta`,
        "--notes",
        notes,
      );
    } catch (error) {
      if (!release(tag)) throw error;
    }
    current = createdRelease(tag);
  }
  current = completeDraft(tag, directory, assets, proof, current);
  output({ tag, release_id: current.id, draft: true });
}

/** The authenticated listing can omit a draft for a moment after it is
 * created. Observe it again, briefly, rather than staging into nothing. */
function createdRelease(tag) {
  for (let attempt = 0; attempt < 10; attempt++) {
    const current = release(tag);
    if (current) return current;
    sleep(3_000);
  }
  throw new Error("release_draft_not_observed");
}

function anonymous(url, file) {
  return run(
    "curl",
    [
      "--disable",
      "--fail",
      "--silent",
      "--show-error",
      "--location",
      "--proto",
      "=https",
      "--proto-redir",
      "=https",
      ...(file ? ["--output", file] : []),
      url,
    ],
    { encoding: file ? "utf8" : null },
  );
}

/** The `channel` feed as the contents API holds it, or null before it exists. */
function readFeed(channel) {
  const route = `repos/${COMPATIBILITY_REPOSITORY}/contents/${RELEASE_FEEDS[channel].path}`;
  return api(`${route}?ref=main`, { absent: true, compatibility: true });
}

/** Move the `channel` feed to `bytes`, the manifest of `tag`. */
function updateFeed(channel, tag, { bytes, signature }) {
  const feed = RELEASE_FEEDS[channel];
  const route = `repos/${COMPATIBILITY_REPOSITORY}/contents/${feed.path}`;
  const read = () => readFeed(channel);
  const plan = (previous) =>
    planFeedUpdate({ channel, tag, bytes, signature, previous });
  const update = plan(read());
  if (update) {
    try {
      api(route, { input: update, compatibility: true });
    } catch (error) {
      if (plan(read()) !== null) throw error;
    }
  }
  if (plan(read()) !== null) throw new Error(`${channel}_metadata_readback_mismatch`);
  // raw.githubusercontent.com caches the feed for up to five minutes. Poll the
  // exact client URL for a bounded time; disagreement after that stays red.
  const interval = duration("DURE_RELEASE_FEED_POLL_MS", 20_000);
  const polls = Math.floor(
    duration("DURE_RELEASE_FEED_WAIT_MS", 360_000) / Math.max(interval, 1),
  );
  for (let poll = 0; ; poll++) {
    let served = null;
    try {
      served = download(
        `anonymous ${channel} feed`,
        () => anonymous(feed.url),
        { curl: true },
      );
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
const STABLE_BLOCKER_LABEL = "blocks:stable";

/** Refuse a version that hasn't proved itself on Beta, naming what shows it. */
function stableAdmission(current, proof) {
  if (proof.verification !== "full")
    throw new Error(`stable_requires_full_regression: ${current.tag_name} was released with verification=${proof.verification}; the full regression comes before Stable`);
  const published = Date.parse(current.published_at);
  assert(Number.isFinite(published), "stable_publication_time_unreadable");
  const ready = published + DAY_ON_BETA_MS;
  if (Date.now() < ready)
    throw new Error(`stable_needs_a_day_on_beta: ${current.tag_name} has been on Beta since ${current.published_at}; promote it after ${new Date(ready).toISOString()}`);
  const reports = api(
    `repos/${RELEASE_REPOSITORY}/issues?state=open&labels=${encodeURIComponent(STABLE_BLOCKER_LABEL)}&per_page=100`,
  );
  assert(Array.isArray(reports), "stable_reports_unreadable");
  const open = reports.filter((issue) => !issue.pull_request);
  if (open.length > 0)
    throw new Error(`stable_blocked_by_open_reports: ${open.map((issue) => `#${issue.number}`).join(", ")} labelled ${STABLE_BLOCKER_LABEL}`);
  // Publishing can stop before the Beta feed moves: then nobody had it.
  const beta = readFeed("beta");
  const offered = beta && JSON.parse(Buffer.from(beta.content, "base64")).version;
  if (!offered || compareVersions(offered, current.tag_name.slice(1)) < 0)
    throw new Error(`stable_not_on_beta: the Beta feed offers ${offered ?? "nothing"}, so ${current.tag_name} has not been on Beta; resume metadata-only first`);
}

// A promotion's copies of the release files, by folder in its evidence
// directory. All go once its receipt records each asset's size and digest.
const COPIES = Object.freeze({
  macos: "original", linux: "original-linux", assembled: "assembled",
  draft: "downloaded", anonymous: "anonymous",
});

/** The run's signed build assets, compared byte for byte with a fresh
 * download of the draft. A recovery first uploads what the draft is missing. */
function comparedDraft({ tag, proof, current, linux, recovery, recovering, publicKey, work }) {
  const copy = (name) => path.join(work, COPIES[name]);
  const artifact = (name, directory) => download(
    `${name} artifact`,
    () => gh("run", "download", proof.runId, "--repo", RELEASE_REPOSITORY, "--name", name, "--dir", directory),
    { reset: emptyDirectory(directory) },
  );
  artifact(`release-assets-${tag}`, copy("macos"));
  let original = copy("macos");
  if (linux) {
    artifact(`release-linux-assets-${tag}`, copy("linux"));
    original = assembleReleaseFiles({
      tag, macos: original, linux: copy("linux"), output: copy("assembled"),
    });
  }
  const expected = inspectReleaseFiles(original, tag, publicKey);
  assert.equal(expected.linux, linux, "release_linux_assets_mismatch");
  if (recovery) assert.deepEqual(recovery.assets, expected.assets, "release_recovery_asset_mismatch");
  if (recovering) current = completeDraft(tag, original, expected.assets, proof, current);
  else missingReleaseAssets(expected.assets, current.assets, { complete: true });
  download(
    `${tag} release assets`,
    () => gh("release", "download", tag, "--repo", RELEASE_REPOSITORY, "--dir", copy("draft")),
    { reset: emptyDirectory(copy("draft")) },
  );
  assert.deepEqual(
    inspectReleaseFiles(copy("draft"), tag, publicKey).assets,
    expected.assets,
    "release_build_asset_mismatch",
  );
  return { assets: expected.assets, current };
}

function promote() {
  // Only publish takes a receipt: that of a verify of this draft, to reuse.
  assert(args.length === 1 || (command === "publish" && args.length === 2),
    `${command} requires TAG${command === "publish" ? " [VERIFY_RECEIPT]" : ""}`);
  const [tag, receiptPath] = args;
  const verified = receiptPath === undefined ? undefined : readVerifyReceipt(receiptPath);
  const toolingSha = cleanToolingSha();
  releaseVersion(tag);
  let current = release(tag);
  assert(current, "release_draft_missing");
  const proof = releaseProvenance(current);
  checkDraftIdentity(current, tag, proof);
  const recovering = command === "recover-draft";
  let recovery = draftRecovery(current);
  if (recovering) assert.equal(current.draft, true, "release_recovery_requires_draft");
  if (command === "metadata-only")
    assert.equal(current.draft, false, "metadata_only_requires_public_release");
  if (command === "stable") {
    // Stable gets the versions that have proved themselves on Beta (#2865):
    // each refusal names what it has seen.
    assert.equal(current.draft, false, "stable_requires_public_release: a draft has not been on Beta");
    stableAdmission(current, proof);
  }
  if (command === "publish")
    assert.equal(
      current.draft,
      true,
      "release_already_public: use metadata-only",
    );
  const buildRun = api(
    `repos/${RELEASE_REPOSITORY}/actions/runs/${proof.runId}`,
  );
  assert.equal(buildRun.repository.full_name, RELEASE_REPOSITORY);
  assert.equal(buildRun.path, ".github/workflows/release.yml");
  assert.equal(buildRun.event, "workflow_dispatch");
  assert.equal(buildRun.head_branch, "main", "release_main_source_required");
  assert.equal(buildRun.head_sha, proof.workflowSha, "release_workflow_source_mismatch");
  assert.equal(buildRun.status, "completed");
  const failedDraft = buildRun.conclusion === "failure";
  if (recovering) assert(failedDraft, "release_recovery_requires_failed_draft");
  assert(buildRun.conclusion === "success" || (failedDraft && (recovering || recovery)),
    "release_run_not_successful");
  const jobs = api(
    `repos/${RELEASE_REPOSITORY}/actions/runs/${proof.runId}/jobs?filter=latest&per_page=100`,
  );
  assert(
    jobs.total_count <= 100 && jobs.jobs.length === jobs.total_count,
    "release_job_observation_incomplete",
  );
  for (const name of ["source", "candidate", "version", "build"]) {
    const matches = jobs.jobs.filter((job) => job.name === name);
    assert.equal(matches.length, 1, `release_job_missing: ${name}`);
    assert.equal(
      matches[0].conclusion,
      "success",
      `release_job_not_successful: ${name}`,
    );
  }
  const draftJobs = jobs.jobs.filter((job) => job.name === "draft");
  assert.equal(draftJobs.length, 1, "release_job_missing: draft");
  assert.equal(draftJobs[0].conclusion, failedDraft ? "failure" : "success",
    "release_job_not_successful: draft");
  if (failedDraft) {
    assert.deepEqual(jobs.jobs.filter((job) => !isReleaseRunJob(job.name)),
      [], "release_recovery_unexpected_job");
    if (recovery) reviewedRecoveryTooling(recovery.toolingSha, recovery.operator);
  }
  let recoveryOperator;
  if (recovering) {
    recoveryOperator = api("user").login;
    assert(typeof recoveryOperator === "string" && /^[a-z\d-]+$/i.test(recoveryOperator));
    assert(toolingSha, "release_recovery_tooling_dirty");
    reviewedRecoveryTooling(toolingSha, recoveryOperator);
  }
  // A run whose Linux jobs were switched off skips them; only a successful
  // signing job contributes Linux packages to the draft.
  const linuxSigning = jobs.jobs.filter((job) => job.name === LINUX_SIGNING_JOB);
  assert(linuxSigning.length <= 1, "release_job_ambiguous: linux-sign");
  const linux = linuxSigning[0]?.conclusion === "success";
  const verificationJobs = jobs.jobs.filter(
    (job) => job.name === "verification",
  );
  assert.equal(verificationJobs.length, 1);
  assert.equal(
    verificationJobs[0].conclusion,
    proof.verification === "full" ? "success" : "skipped",
    "release_verification_claim_mismatch",
  );
  assert.equal(
    api(`repos/${RELEASE_REPOSITORY}/git/ref/tags/${tag}`).object.sha,
    proof.tagSha,
  );
  git(
    "fetch",
    "--no-tags",
    `https://github.com/${RELEASE_REPOSITORY}.git`,
    proof.tagSha,
    proof.sourceSha,
  );
  checkVersionCommit(proof.tagSha, proof.sourceSha, tag);
  for (const sha of new Set([proof.sourceSha, proof.workflowSha, proof.tagSha]))
    exactCi(sha);
  const publicKey = JSON.parse(
    run("git", ["show", `${proof.tagSha}:src-tauri/tauri.conf.json`]),
  ).plugins.updater.pubkey;
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "dure-public-release-"));
  // Retained for reconciliation; no updater or user app is invoked. Only the
  // downloaded asset copies are removed, and only after a successful receipt.
  console.log(`Release evidence: ${work}`);
  const selection = path.join(work, "selection");
  download(
    "release-selection artifact",
    () => gh(
      "run", "download", proof.runId, "--repo", RELEASE_REPOSITORY,
      "--name", "release-selection", "--dir", selection,
    ),
    { reset: emptyDirectory(selection) },
  );
  assert.deepEqual(
    fs.readdirSync(selection), ["selection.json"], "release_selection_mismatch",
  );
  assert.deepEqual(
    JSON.parse(fs.readFileSync(path.join(selection, "selection.json"))),
    releaseSelectionRecord(proof, tag, proof.runId),
    "release_selection_mismatch",
  );
  const reused = verified === undefined ? {}
    : verifiedReleaseAssets(verified.receipt, { tag, proof, release: current, linux, recovery, toolingSha });
  if (reused.mismatch) console.warn(`The verify receipt ${verified.path} does not match this draft (${reused.mismatch}); downloading and comparing it again.`);
  if (reused.assets) console.log(`The draft still holds the assets verified in ${verified.path}; the run artifacts and the draft are not downloaded again.`);
  let { assets } = reused;
  if (!assets) ({ assets, current } = comparedDraft({ tag, proof, current, linux, recovery, recovering, publicKey, work }));
  if (recovering && !recovery) {
    recovery = {
      schemaVersion: 1,
      releaseId: current.id,
      runId: proof.runId,
      operator: recoveryOperator,
      toolingSha,
      assets,
    };
    const notes = path.join(work, "recovered-notes.md");
    fs.writeFileSync(notes, `${current.body}\n\nDraft upload was recovered by a repository administrator from the original successful signed build artifact. The linked build workflow retains its failed draft-job result; no rebuild or asset replacement was used. Recovery tooling: https://github.com/${RELEASE_REPOSITORY}/tree/${toolingSha}\n\n<!-- dure-draft-recovery-v1 ${JSON.stringify(recovery)} -->\n`,
      { flag: "wx", mode: 0o600 });
    try {
      gh("release", "edit", tag, "--repo", RELEASE_REPOSITORY, "--notes-file", notes);
    } catch (error) {
      if (JSON.stringify(draftRecovery(release(tag))) !== JSON.stringify(recovery)) throw error;
    }
    current = release(tag);
    checkDraftIdentity(current, tag, proof);
    assert.equal(current.draft, true);
    assert.deepEqual(draftRecovery(current), recovery, "release_recovery_readback_mismatch");
    missingReleaseAssets(assets, current.assets, { complete: true });
  }
  if (command === "publish") {
    // Flip only the same draft, still holding exactly the checked assets.
    const latest = release(tag);
    assert.equal(latest?.id, current.id, "release_draft_replaced");
    checkDraftIdentity(latest, tag, proof);
    assert.equal(latest.draft, true, "release_already_public: use metadata-only");
    missingReleaseAssets(assets, latest.assets, { complete: true });
    try {
      gh(
        "release",
        "edit",
        tag,
        "--repo",
        RELEASE_REPOSITORY,
        "--draft=false",
        "--prerelease",
        "--latest=false",
      );
    } catch (error) {
      if (release(tag)?.draft !== false) throw error;
    }
    current = release(tag);
    assert.equal(current?.draft, false, "release_publication_unconfirmed");
  }
  if (current.draft === false) {
    checkDraftIdentity(current, tag, proof);
    missingReleaseAssets(assets, current.assets, { complete: true });
    const publicDirectory = path.join(work, COPIES.anonymous);
    fs.mkdirSync(publicDirectory);
    for (const asset of assets) {
      const file = path.join(publicDirectory, asset.name);
      download(
        `anonymous ${asset.name}`,
        () => anonymous(
          `https://github.com/${RELEASE_REPOSITORY}/releases/download/${tag}/${asset.name}`,
          file,
        ),
        { reset: () => fs.rmSync(file, { force: true }), curl: true },
      );
    }
    const served = inspectReleaseFiles(publicDirectory, tag, publicKey);
    assert.deepEqual(served.assets, assets);
    if (command === "stable") updateFeed("stable", tag, { ...served, bytes: stableManifest(served.bytes) });
    else if (command !== "verify") updateFeed("beta", tag, served);
  }
  const receipt = releaseReceipt({
    command, tag, proof, release: current, assets, recovery,
    runConclusion: buildRun.conclusion, toolingSha, verifyReceipt: reused.assets && verified,
  });
  fs.writeFileSync(
    path.join(work, "receipt.json"),
    JSON.stringify(receipt, null, 2),
    { flag: "wx", mode: 0o600 },
  );
  // Each copy matched and the receipt keeps every asset's size and digest, so
  // drop the roughly 1 GB of downloads. Any failure above has already thrown
  // and left them in place.
  for (const copy of Object.values(COPIES).map((name) => path.join(work, name))) {
    try {
      fs.rmSync(copy, { recursive: true, force: true });
    } catch (error) {
      console.warn(`Downloaded release copies remain at ${copy}: ${error.message}`);
    }
  }
  console.log(JSON.stringify(receipt));
}

try {
  if (command === "preflight") preflight();
  else if (command === "version") version();
  else if (command === "stage") stage();
  else if (["verify", "publish", "metadata-only", "recover-draft", "stable"].includes(command)) promote();
  else
    throw new Error(
      "usage: release-public.mjs preflight | version CANDIDATE_DIRECTORY | stage TAG ASSETS SOURCE VERIFICATION [LINUX_ASSETS] | verify|metadata-only|recover-draft|stable TAG | publish TAG [VERIFY_RECEIPT]",
    );
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
}
