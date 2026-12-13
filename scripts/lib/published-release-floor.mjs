// The newest published release that a release's next version follows (#1598).
// Its version lines reach main only when its bookkeeping lands through the
// merge queue, so a release that read only main's files would pick that
// release's version again. Only a release that the release workflow made for
// that very tag, from a source in the new source's history, counts. When a
// check fails or GitHub cannot be read, there is no floor: the next version
// comes from main's files, as before, and a release waits for the bookkeeping
// instead of taking a version nobody verified.
import { Buffer } from "node:buffer";
import { isDeepStrictEqual } from "node:util";
import {
  isReleaseTag,
  releaseProvenance,
  releaseSelectionRecord,
} from "./public-release-contract.mjs";
import { normalizeFullCommitSha } from "./release-gate.mjs";

const PAGE = 100;
const ATTEMPTS = 3;

const parts = (tag) => tag.slice(1).split(".").map(BigInt);
function newer(left, right) {
  const a = parts(left);
  const b = parts(right);
  const index = a.findIndex((value, position) => value !== b[position]);
  return index >= 0 && a[index] > b[index];
}

/** The listed release with the highest version that is not a draft, or null.
 * A highest tag whose numbers are not safe integers is refused, not skipped. */
export function newestPublishedRelease(releases) {
  let newest = null;
  for (const release of releases) {
    if (release?.draft !== false || !isReleaseTag(release.tag_name)) continue;
    if (!newest || newer(release.tag_name, newest.tag_name)) newest = release;
  }
  if (!newest) return null;
  if (!parts(newest.tag_name).every((value) => value <= BigInt(Number.MAX_SAFE_INTEGER)))
    return { release: newest, refused: "its tag is not a release version" };
  return { release: newest };
}

/** Why a published release may not be followed, or null when it may. Each
 * read throws when GitHub cannot answer. */
function refusal(release, sourceSha, { read, readSelection, repository }) {
  const tag = release.tag_name;
  let proof;
  try {
    proof = releaseProvenance(release);
  } catch {
    return "it has no valid release provenance";
  }
  const run = read(`repos/${repository}/actions/runs/${proof.runId}`);
  if (
    run?.repository?.full_name !== repository ||
    run.path !== ".github/workflows/release.yml" ||
    run.event !== "workflow_dispatch" ||
    run.head_branch !== "main" ||
    run.head_sha !== proof.workflowSha
  )
    return "its run is not a release.yml dispatch on main";
  // Only that run's protected source job writes this record, after admitting
  // an administrator's dispatch, and it names the tag the run was made for.
  const selection = readSelection(proof.runId);
  if (!isDeepStrictEqual(selection, releaseSelectionRecord(proof, tag, proof.runId)))
    return "its run was not made for this tag";
  const ref = read(`repos/${repository}/git/ref/tags/${tag}`);
  if (ref?.object?.type !== "commit" || ref.object.sha !== proof.tagSha)
    return "its tag commit is not the one its provenance names";
  const commit = read(`repos/${repository}/commits/${proof.tagSha}`);
  if (commit?.parents?.length !== 1 || commit.parents[0].sha !== proof.sourceSha)
    return "its tag commit does not step from its source";
  const manifest = read(`repos/${repository}/contents/package.json?ref=${proof.tagSha}`);
  let version;
  try {
    version = JSON.parse(Buffer.from(manifest.content, "base64").toString("utf8")).version;
  } catch {
    version = null;
  }
  if (version !== tag.slice(1)) return "its tag commit does not carry the tag's version";
  const comparison = read(`repos/${repository}/compare/${proof.sourceSha}...${sourceSha}`);
  if (!["ahead", "identical"].includes(comparison?.status))
    return "its source is not in the new source's history";
  return null;
}

function retried(reader, wait) {
  return (argument) => {
    for (let attempt = 1; ; attempt++) {
      try {
        return reader(argument);
      } catch (error) {
        if (attempt === ATTEMPTS) throw error;
        wait(2000 * attempt);
      }
    }
  };
}

function sleep(milliseconds) {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, milliseconds);
}

/**
 * The version of the newest published release that the next version may follow,
 * or null. `api(route)` reads GitHub's REST API, `readSelection(runId)` a release
 * run's release-selection record; both throw when GitHub cannot answer, and are
 * tried three times. `log` receives why a published release was not followed.
 */
export function publishedReleaseFloor({
  api,
  readSelection,
  repository,
  sourceSha,
  log = () => {},
  wait = sleep,
}) {
  const read = retried(api, wait);
  try {
    normalizeFullCommitSha(sourceSha);
    const releases = [];
    for (let page = 1; ; page++) {
      const entries = read(`repos/${repository}/releases?per_page=${PAGE}&page=${page}`);
      if (!Array.isArray(entries)) throw new Error("the release listing is not a list");
      releases.push(...entries);
      if (entries.length < PAGE) break;
      if (page === 100) throw new Error("the release listing does not end");
    }
    const newest = newestPublishedRelease(releases);
    if (!newest) return null;
    const why =
      newest.refused ??
      refusal(newest.release, sourceSha, { read, readSelection: retried(readSelection, wait), repository });
    if (why === null) return newest.release.tag_name.slice(1);
    log(`not following the newest published release ${newest.release.tag_name}: ${why}`);
  } catch (error) {
    log(`not following any published release: GitHub could not be read (${String(error?.message ?? error).split("\n")[0]})`);
  }
  return null;
}
