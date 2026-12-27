// The newest release version that a release's next version follows (#1598).
// It is the newest version tag that a verified release run reserved, published
// or not: a run that failed after reserving its tag has burned that version, and
// its bookkeeping, like a published release's, reaches main's version lines only
// later. Only a tag that an administrator's release run from protected main made
// for itself counts, whatever source that run built: a draft of a branch burns
// its version too. Which sources people may get is decided when a draft is
// published (release-public.mjs), not here. When a check fails or GitHub cannot
// be read, there is no floor: the next version comes from main's files, and a
// release waits instead of taking a version nobody verified.
import { Buffer } from "node:buffer";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";
import { isRecordedVerification, releaseProvenance, releaseSelectionRecord } from "./public-release-contract.mjs";
import { normalizeFullCommitSha } from "./release-gate.mjs";
import { isReleaseTag } from "./release-version.mjs";

// A version commit names the run that made it, so a tag costs one run's reads.
const RUN_TRAILER = "Release-Run";
// Tags from before that (v0.3.8x and older) don't. Release runs take turns (the
// workflow's concurrency group), so few are created between such a tag's run and
// its commit.
const EARLIER_RUNS = 10;

/** The message of the version commit that `runId` makes for `tag`. */
export function versionCommitMessage(tag, runId) {
  if (!/^[1-9]\d*$/.test(runId ?? "")) throw new Error("release_run_id_invalid");
  return `release: ${tag}\n\n${RUN_TRAILER}: ${runId}\n`;
}

/** The run a version commit's message names, or null. */
function namedRun(message) {
  return new RegExp(`^${RUN_TRAILER}: ([1-9]\\d*)$`, "m").exec(message ?? "")?.[1] ?? null;
}

const parts = (tag) => tag.slice(1).split(".").map(BigInt);
function newer(left, right) {
  const a = parts(left);
  const b = parts(right);
  const index = a.findIndex((value, position) => value !== b[position]);
  return index >= 0 && a[index] > b[index];
}

/** The version tags among git refs, highest first. */
export function releaseTagsNewestFirst(refs) {
  const tags = new Set();
  for (const ref of refs) {
    const name = typeof ref?.ref === "string" && ref.ref.startsWith("refs/tags/") ? ref.ref.slice(10) : null;
    if (isReleaseTag(name)) tags.add(name);
  }
  return [...tags].sort((left, right) => (newer(left, right) ? -1 : newer(right, left) ? 1 : 0));
}

/** A release-selection record of the expected shape, for `tag` and `runId`. */
function wellFormed(record, tag, runId) {
  try {
    normalizeFullCommitSha(record?.sourceSha);
    normalizeFullCommitSha(record?.workflowSha);
  } catch {
    return false;
  }
  if (typeof record.sourceRef !== "string" || !record.sourceRef || /[\r\n]/.test(record.sourceRef)) return false;
  if (!isRecordedVerification(record.verification, tag)) return false;
  return isDeepStrictEqual(record, releaseSelectionRecord(record, tag, runId));
}

/** A run's release-selection record, or null when the run has none: GitHub
 * lists no such artifact, or only an expired one. A record that GitHub lists
 * but can't hand over is a failure to read, which throws. */
function recordOf(runId, { read, readSelection, repository, records }) {
  if (records.has(runId)) return records.get(runId);
  const listing = read(`repos/${repository}/actions/runs/${runId}/artifacts?name=release-selection`);
  if (listing !== null && !Array.isArray(listing?.artifacts)) throw new Error("the run's artifact listing is not a list");
  const present = (listing?.artifacts ?? []).some(
    (artifact) => artifact?.name === "release-selection" && artifact.expired !== true,
  );
  const record = present ? readSelection(runId) : null;
  records.set(runId, record);
  return record;
}

/** The runs that may have reserved `tag`: the one its commit names. A commit
 * that names none is an older tag's: then the run a published release names, and,
 * only when that one is not it, the newest release runs created before the tag
 * commit. That search goes with v0.4.0, when no such tag is followed or
 * reconciled any more. */
function* candidateRuns(tag, tagCommit, { read, repository }) {
  const named = namedRun(tagCommit?.commit?.message);
  if (named !== null) {
    yield named;
    return;
  }
  const published = read(`repos/${repository}/releases/tags/${tag}`);
  if (published) {
    try {
      yield String(releaseProvenance(published).runId);
    } catch {
      // Its notes don't name a run; the search below may still find it.
    }
  }
  const until = Date.parse(tagCommit?.commit?.committer?.date);
  if (!Number.isFinite(until)) return;
  const runs = read(
    `repos/${repository}/actions/workflows/release.yml/runs?event=workflow_dispatch&branch=main` +
      `&created=${encodeURIComponent(`<=${new Date(until).toISOString()}`)}&per_page=${EARLIER_RUNS}`,
  )?.workflow_runs;
  if (!Array.isArray(runs)) throw new Error("the release run listing is not a list");
  for (const run of runs) yield String(run?.id);
}

/**
 * Why the workflow run `run`, as GitHub lists it, is not a release.yml
 * dispatch on protected main, or null when it is. `workflowSha` is the
 * protected main commit the asking release runs from.
 */
export function mainReleaseRunRefusal(run, { read, repository, workflowSha }) {
  if (
    run?.repository?.full_name !== repository ||
    run.path !== ".github/workflows/release.yml" ||
    run.event !== "workflow_dispatch" ||
    run.head_branch !== "main" ||
    !/^[0-9a-f]{40}$/.test(run.head_sha ?? "")
  )
    return "its run is not a release.yml dispatch on main";
  // A run's branch name alone can be a tag's: its workflow commit must be in
  // the history of the protected main this release runs from.
  const workflow = read(`repos/${repository}/compare/${run.head_sha}...${workflowSha}`);
  if (!["ahead", "identical"].includes(workflow?.status))
    return "its run's workflow is not in protected main's history";
  return null;
}

/** Why the run `runId`, whose record names the tag, did not verifiably reserve it. */
function runRefusal({ runId, record, tagCommit, read, repository, workflowSha }) {
  const run = read(`repos/${repository}/actions/runs/${runId}`);
  if (String(run?.id) !== runId || run.head_sha !== record.workflowSha)
    return "its run is not a release.yml dispatch on main";
  const why = mainReleaseRunRefusal(run, { read, repository, workflowSha });
  if (why !== null) return why;
  for (const actor of new Set([run.actor?.login, run.triggering_actor?.login])) {
    const permission =
      typeof actor === "string" && /^[a-z\d-]+$/i.test(actor)
        ? read(`repos/${repository}/collaborators/${actor}/permission`)
        : null;
    if (permission?.permission !== "admin") return "its run was not started by an administrator";
  }
  const jobs = read(`repos/${repository}/actions/runs/${runId}/jobs?per_page=100`)?.jobs;
  const versionJobs = Array.isArray(jobs) ? jobs.filter((job) => job?.name === "version") : [];
  if (versionJobs.length !== 1 || versionJobs[0].conclusion !== "success")
    return "its run did not finish its version step";
  if (tagCommit?.parents?.length !== 1 || tagCommit.parents[0].sha !== record.sourceSha)
    return "its tag commit does not step from its run's source";
  return null;
}

/** Why `tag` may not be followed, or null when it may. Every run whose record
 * names it is tried, and the first that passes every check counts. `read`
 * answers null for a route GitHub says is absent, which fails that check, and
 * throws when GitHub cannot answer. */
function refusal(tag, context) {
  const { read, repository, currentRunId } = context;
  if (!parts(tag).every((value) => value < BigInt(Number.MAX_SAFE_INTEGER))) return "its tag is not a release version";
  const ref = read(`repos/${repository}/git/ref/tags/${tag}`);
  if (ref?.object?.type !== "commit" || !/^[0-9a-f]{40}$/.test(ref.object.sha ?? ""))
    return "its tag is not a lightweight tag on a commit";
  const tagSha = ref.object.sha;
  const manifest = read(`repos/${repository}/contents/package.json?ref=${tagSha}`);
  let version;
  try {
    version = JSON.parse(Buffer.from(manifest.content, "base64").toString("utf8")).version;
  } catch {
    version = null;
  }
  if (version !== tag.slice(1)) return "its tag commit does not carry the tag's version";
  const tagCommit = read(`repos/${repository}/commits/${tagSha}`);
  let first = null;
  const tried = new Set();
  for (const runId of candidateRuns(tag, tagCommit, context)) {
    // This release's own run reserves no tag but its own.
    if (tried.has(runId) || runId === currentRunId || !/^[1-9]\d*$/.test(runId)) continue;
    tried.add(runId);
    const record = recordOf(runId, context);
    if (record?.tag !== tag || !wellFormed(record, tag, runId)) continue;
    const why = runRefusal({ runId, record, tagCommit, ...context });
    if (why === null) return null;
    first ??= why;
  }
  return first ?? "no release run's record names it";
}

/** A readSelection for releaseVersionFloor: `download(runId, directory)` puts a
 * run's release-selection artifact into the folder, and throws without one. */
export function releaseSelectionReader(download) {
  return (runId) => {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-selection-"));
    try {
      download(runId, directory);
      if (!isDeepStrictEqual(fs.readdirSync(directory), ["selection.json"])) throw new Error("release_selection_mismatch");
      return JSON.parse(fs.readFileSync(path.join(directory, "selection.json"), "utf8"));
    } finally {
      fs.rmSync(directory, { recursive: true, force: true });
    }
  };
}

function retried(reader, wait, attempts) {
  return (argument) => {
    for (let attempt = 1; ; attempt++) {
      try {
        return reader(argument);
      } catch (error) {
        if (attempt >= attempts) throw error;
        wait(5000 * attempt);
      }
    }
  };
}

function sleep(milliseconds) {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, milliseconds);
}

function readers({
  api,
  readSelection,
  repository,
  workflowSha,
  currentRunId = null,
  records = new Map(),
  attempts = 3,
  wait = sleep,
}) {
  normalizeFullCommitSha(workflowSha);
  return {
    read: retried(api, wait, attempts),
    readSelection: retried(readSelection, wait, attempts),
    repository,
    workflowSha,
    currentRunId: currentRunId === null ? null : String(currentRunId),
    records,
  };
}

/**
 * Why `tag` is not a version a release run verifiably reserved, or null. See
 * releaseVersionFloor for the readers; `records`, a Map, keeps the records read
 * by run id for later calls. A read that fails throws.
 */
export function reservedTagRefusal({ tag, ...options }) {
  return refusal(tag, readers(options));
}

/**
 * The version of the newest tag that a verified release run reserved, which the
 * next version follows, or null. `api(route)` reads GitHub's REST API and answers
 * null for an absent route; `readSelection(runId)` downloads a release run's
 * release-selection record and throws when it cannot. Each read is tried
 * `attempts` times. `workflowSha` is the protected main commit this release runs
 * from. `currentRunId`, given to a rerun of this release's version step, is its
 * own run: when its record names the newest tag and no other run verifiably
 * reserved that tag, it is the tag this run pushed before, and the release
 * before it is the floor. `log` receives why a tag was not followed.
 */
export function releaseVersionFloor({ log = () => {}, ...options }) {
  try {
    const context = readers(options);
    const refs = context.read(`repos/${context.repository}/git/matching-refs/tags/v`);
    if (!Array.isArray(refs)) throw new Error("the tag listing is not a list");
    const [newest, before] = releaseTagsNewestFirst(refs);
    if (!newest) return null;
    let tag = newest;
    let why;
    if (context.currentRunId) {
      const own = recordOf(context.currentRunId, context);
      if (own?.tag === newest && wellFormed(own, newest, context.currentRunId)) {
        // Another run that selected the same version may have pushed it: then
        // it is that run's tag, and this rerun must not take it as its own.
        why = refusal(newest, context);
        if (why !== null) [tag, why] = [before, undefined];
      }
    }
    if (!tag) return null;
    if (why === undefined) why = refusal(tag, context);
    if (why === null) return tag.slice(1);
    log(
      tag === newest
        ? `not following the newest release tag ${tag}: ${why}`
        : `not following the release tag ${tag} before this run's own ${newest}: ${why}`,
    );
  } catch (error) {
    log(`not following any release tag: GitHub could not be read (${String(error?.message ?? error).split("\n")[0]})`);
  }
  return null;
}
