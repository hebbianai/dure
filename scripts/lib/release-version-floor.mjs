// The newest release version that a release's next version follows (#1598).
// It is the newest version tag that a verified release run reserved, published
// or not: a run that failed after reserving its tag has burned that version, and
// its bookkeeping, like a published release's, reaches main's version lines only
// later. Only a tag that an administrator's release run from protected main made
// for itself, from a source in the new source's history, counts. When a check
// fails or GitHub cannot be read, there is no floor: the next version comes from
// main's files, as before, and a release waits instead of taking a version
// nobody verified.
import { Buffer } from "node:buffer";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";
import { isReleaseTag, releaseProvenance, releaseSelectionRecord } from "./public-release-contract.mjs";
import { normalizeFullCommitSha } from "./release-gate.mjs";

// The release runs searched for the one that reserved a tag nobody published.
const RECENT_RUNS = 30;

const parts = (tag) => tag.slice(1).split(".").map(BigInt);
function newer(left, right) {
  const a = parts(left);
  const b = parts(right);
  const index = a.findIndex((value, position) => value !== b[position]);
  return index >= 0 && a[index] > b[index];
}

/** The highest version tag among git refs, or null. A highest tag from which the
 * next version would not be a safe integer is refused, not skipped. */
export function newestReleaseTag(refs) {
  let newest = null;
  for (const ref of refs) {
    const name = typeof ref?.ref === "string" && ref.ref.startsWith("refs/tags/") ? ref.ref.slice(10) : null;
    if (!isReleaseTag(name)) continue;
    if (!newest || newer(name, newest)) newest = name;
  }
  if (!newest) return null;
  if (!parts(newest).every((value) => value < BigInt(Number.MAX_SAFE_INTEGER)))
    return { tag: newest, refused: "its tag is not a release version" };
  return { tag: newest };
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
  if (!["full", "emergency-0.2"].includes(record.verification)) return false;
  if (record.verification === "emergency-0.2" && !/^v0\.2\.\d+$/.test(tag)) return false;
  return isDeepStrictEqual(record, releaseSelectionRecord(record, tag, runId));
}

/** The release run that reserved `tag` and its release-selection record, or null.
 * A published release names its run; otherwise the recent release runs are
 * searched for the one whose record names the tag. A run without a record is not
 * the one. */
function reservingRun(tag, { read, readSelection, repository }) {
  const candidates = [];
  const published = read(`repos/${repository}/releases/tags/${tag}`);
  if (published) {
    try {
      candidates.push(releaseProvenance(published).runId);
    } catch {
      // Its notes don't name a run; the search below may still find it.
    }
  }
  const runs = read(
    `repos/${repository}/actions/workflows/release.yml/runs?event=workflow_dispatch&branch=main&per_page=${RECENT_RUNS}`,
  )?.workflow_runs;
  for (const run of Array.isArray(runs) ? runs : []) candidates.push(String(run?.id));
  for (const runId of new Set(candidates)) {
    if (!/^[1-9]\d*$/.test(runId)) continue;
    let record;
    try {
      record = readSelection(runId);
    } catch {
      continue;
    }
    if (record?.tag === tag && wellFormed(record, tag, runId)) return { runId, record };
  }
  return null;
}

/** Why a reserved tag may not be followed, or null when it may. `read` answers
 * null for a route GitHub says is absent, which fails that check, and throws when
 * GitHub cannot answer. */
function refusal(tag, { read, readSelection, repository, sourceSha, workflowSha }) {
  const reserved = reservingRun(tag, { read, readSelection, repository });
  if (!reserved) return "no release run's record names it";
  const { runId, record } = reserved;
  const run = read(`repos/${repository}/actions/runs/${runId}`);
  if (
    run?.repository?.full_name !== repository ||
    String(run.id) !== runId ||
    run.path !== ".github/workflows/release.yml" ||
    run.event !== "workflow_dispatch" ||
    run.head_branch !== "main" ||
    run.head_sha !== record.workflowSha
  )
    return "its run is not a release.yml dispatch on main";
  // A run's branch name alone can be a tag's: its workflow commit must be in
  // the history of the protected main this release runs from.
  const workflow = read(`repos/${repository}/compare/${record.workflowSha}...${workflowSha}`);
  if (!["ahead", "identical"].includes(workflow?.status))
    return "its run's workflow is not in protected main's history";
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
  const ref = read(`repos/${repository}/git/ref/tags/${tag}`);
  if (ref?.object?.type !== "commit" || !/^[0-9a-f]{40}$/.test(ref.object.sha ?? ""))
    return "its tag is not a lightweight tag on a commit";
  const tagSha = ref.object.sha;
  const commit = read(`repos/${repository}/commits/${tagSha}`);
  if (commit?.parents?.length !== 1 || commit.parents[0].sha !== record.sourceSha)
    return "its tag commit does not step from its run's source";
  const manifest = read(`repos/${repository}/contents/package.json?ref=${tagSha}`);
  let version;
  try {
    version = JSON.parse(Buffer.from(manifest.content, "base64").toString("utf8")).version;
  } catch {
    version = null;
  }
  if (version !== tag.slice(1)) return "its tag commit does not carry the tag's version";
  const comparison = read(`repos/${repository}/compare/${record.sourceSha}...${sourceSha}`);
  if (!["ahead", "identical"].includes(comparison?.status))
    return "its source is not in the new source's history";
  return null;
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

/**
 * Why `tag` is not a version a release run verifiably reserved, or null. See
 * releaseVersionFloor for the readers; `sourceSha` is the source that may follow
 * it. A read that fails throws.
 */
export function reservedTagRefusal({ tag, api, readSelection, repository, sourceSha, workflowSha, attempts = 3, wait = sleep }) {
  normalizeFullCommitSha(sourceSha);
  normalizeFullCommitSha(workflowSha);
  return refusal(tag, { read: retried(api, wait, attempts), readSelection, repository, sourceSha, workflowSha });
}

/**
 * The version of the newest tag that a verified release run reserved, which the
 * next version follows, or null. `api(route)` reads GitHub's REST API and answers
 * null for an absent route; `readSelection(runId)` reads a release run's
 * release-selection record and throws when the run has none or GitHub cannot
 * answer. Each API read is tried `attempts` times. `workflowSha` is the protected
 * main commit this release runs from. `log` receives why a tag was not followed.
 */
export function releaseVersionFloor({
  api,
  readSelection,
  repository,
  sourceSha,
  workflowSha,
  attempts = 3,
  log = () => {},
  wait = sleep,
}) {
  try {
    const refs = retried(api, wait, attempts)(`repos/${repository}/git/matching-refs/tags/v`);
    if (!Array.isArray(refs)) throw new Error("the tag listing is not a list");
    const newest = newestReleaseTag(refs);
    if (!newest) return null;
    const why =
      newest.refused ??
      reservedTagRefusal({ tag: newest.tag, api, readSelection, repository, sourceSha, workflowSha, attempts, wait });
    if (why === null) return newest.tag.slice(1);
    log(`not following the newest release tag ${newest.tag}: ${why}`);
  } catch (error) {
    log(`not following any release tag: GitHub could not be read (${String(error?.message ?? error).split("\n")[0]})`);
  }
  return null;
}
