#!/usr/bin/env node
// Finds what windows-release.yml builds a release's Windows installer from
// (#1954): the release's tag and commit, and the two inputs that Windows can't
// build. Both were already built elsewhere, so this never takes a hosted Mac:
//
// - The checkout helpers for Linux SSH hosts come from the Linux supply of the
//   release run itself. The build checks their receipt against the commit.
// - The Ghostty VT proof for Windows comes from the newest nightly Windows build
//   whose commit has the same recipe as the release: the files that hold every
//   pin a proof's receipt must match. Cargo checks that receipt before it links.
//
// A recipe that changed since the last nightly has no proof yet. This then fails
// and says what to do. Only a scheduled run's proof is used: a dispatched run can
// build any commit it is given.
//
// A release run can also make a draft that never reaches people, to test a branch
// for example. After such a run there is nothing to build: this says so and names
// no release. The check is the one that publishing a draft makes.
import { appendFileSync } from "node:fs";
import { gitHubApi } from "./lib/github-api.mjs";
import { releaseSourceChecks } from "./lib/release-source-checks.mjs";
import { mainReleaseRunRefusal, releaseTagsNewestFirst, versionCommitMessage } from "./lib/release-version-floor.mjs";
import { isReleaseTag } from "./lib/release-version.mjs";

export const PROOF_RECIPE = Object.freeze([
  "hmux/crates/terminal-core-ghostty/exact_pin_build.rs",
  "hmux/crates/terminal-core-ghostty/ghostty_proof_receipt.rs",
]);
// The nightly keeps its supply for 7 days.
const NIGHTS = 10;
// Release runs take turns, so a run that just ended made one of the newest tags.
const NEWEST_TAGS = 10;

const present = (listing) => (listing?.artifacts ?? []).filter((artifact) => !artifact.expired);

// The tag whose version commit names the run. The run's own files may be gone.
function runTag({ api, repository, releaseRun }) {
  const tags = releaseTagsNewestFirst(api(`repos/${repository}/git/matching-refs/tags/v`)).slice(0, NEWEST_TAGS);
  for (const tag of tags) {
    const { sha } = api(`repos/${repository}/git/ref/tags/${tag}`).object;
    const { message } = api(`repos/${repository}/commits/${sha}`).commit;
    if (message.trim() === versionCommitMessage(tag, releaseRun).trim()) return tag;
  }
  throw new Error(`No release tag names the run ${releaseRun}.`);
}

// Anybody's run may keep an artifact of this name, a fork's pull request included,
// so the first one that a release on main made counts.
function releaseSupply({ api, repository, workflowSha, tag }) {
  const listing = api(`repos/${repository}/actions/artifacts?name=linux-packages-${tag}-supply&per_page=100`);
  let refused = "none is kept, and a release keeps it for 14 days";
  for (const { id, workflow_run: run } of present(listing)) {
    refused = mainReleaseRunRefusal(api(`repos/${repository}/actions/runs/${run.id}`), { read: api, repository, workflowSha });
    if (refused === null) return { artifact: id, run: run.id };
  }
  throw new Error(`No Linux supply of the release ${tag}: ${refused}.`);
}

function nightlyProof({ api, repository, sha }) {
  const recipe = (commit) =>
    PROOF_RECIPE.map((file) => api(`repos/${repository}/contents/${file}?ref=${commit}`).sha).join(" ");
  const wanted = recipe(sha);
  const nights = api(
    `repos/${repository}/actions/workflows/windows-desktop.yml/runs?event=schedule&branch=main&per_page=${NIGHTS}`,
  ).workflow_runs;
  for (const night of nights) {
    const supply = present(api(`repos/${repository}/actions/runs/${night.id}/artifacts?per_page=100`)).find(
      ({ name }) => name === `windows-desktop-supply-${night.id}`,
    );
    if (supply && recipe(night.head_sha) === wanted) return { artifact: supply.id, run: night.id };
  }
  return null;
}

/**
 * The release that `releaseRun` (a run ID) or `tag` names, and its build inputs.
 * `api(route)` reads GitHub's REST API; `workflowSha` is the commit this runs from.
 * For the run of a draft that can't be published it is `{ skip }`, the reason.
 */
export function windowsReleaseInputs({ api, repository, workflowSha, releaseRun, tag }) {
  if (tag ? !isReleaseTag(tag) : !/^[1-9]\d*$/.test(releaseRun ?? "")) {
    throw new Error("Name a release run by its ID, or a release by its tag (vX.Y.Z).");
  }
  const release = tag ?? runTag({ api, repository, releaseRun });
  const { type, sha } = api(`repos/${repository}/git/ref/tags/${release}`).object;
  if (type !== "commit") throw new Error(`${release} is not a tag on a commit.`);
  const source = api(`repos/${repository}/commits/${sha}`).parents[0].sha;
  try {
    // Right after its run a release is still a draft. One that is named by its
    // tag may be older than the newest published one.
    releaseSourceChecks({ api, repository }).requirePublishableSource(release, source, { draft: !tag });
  } catch (error) {
    // Only these two refusals: an unreadable answer must not skip a release.
    if (tag || !/^release_source_(outside_main|lacks_published):/.test(error.message)) throw error;
    return { skip: error.message };
  }
  const helpers = releaseSupply({ api, repository, workflowSha, tag: release });
  const proof = nightlyProof({ api, repository, sha });
  if (!proof) {
    throw new Error(
      `No nightly Windows build of the last days has a terminal core proof for the recipe of ${release}. ` +
        "If main still has that recipe, the next nightly build (windows-desktop.yml) makes one. " +
        `Then run: gh workflow run windows-release.yml -f tag=${release}. ` +
        "If main's recipe has changed since, this release can't be built any more.",
    );
  }
  return {
    tag: release,
    sha,
    "helpers-artifact": helpers.artifact,
    "helpers-run": helpers.run,
    "proof-artifact": proof.artifact,
    "proof-run": proof.run,
  };
}

if (import.meta.main) {
  try {
    const { GITHUB_OUTPUT, GITHUB_REPOSITORY, GITHUB_SHA, GITHUB_STEP_SUMMARY, RELEASE_RUN, TAG } = process.env;
    const inputs = windowsReleaseInputs({
      api: gitHubApi,
      repository: GITHUB_REPOSITORY,
      workflowSha: GITHUB_SHA,
      releaseRun: RELEASE_RUN,
      tag: TAG || undefined,
    });
    if (!inputs.skip) appendFileSync(GITHUB_OUTPUT, Object.entries(inputs).map(([name, value]) => `${name}=${value}\n`).join(""));
    const message = inputs.skip
      ? `Builds nothing, because this draft can't be published. ${inputs.skip}`
      : `Builds and tests the Windows installer of ${inputs.tag} (${inputs.sha}). It is not signed, and nothing is published.`;
    console.log(message);
    if (GITHUB_STEP_SUMMARY) appendFileSync(GITHUB_STEP_SUMMARY, `${message}\n`);
  } catch (error) {
    console.error(`::error::${error instanceof Error ? error.message : String(error)}`);
    process.exitCode = 1;
  }
}
