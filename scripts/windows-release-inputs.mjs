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
import { appendFileSync } from "node:fs";
import { gitHubApi } from "./lib/github-api.mjs";
import { mainReleaseRunRefusal } from "./lib/release-version-floor.mjs";
import { isReleaseTag } from "./lib/release-version.mjs";

export const PROOF_RECIPE = Object.freeze([
  "hmux/crates/terminal-core-ghostty/exact_pin_build.rs",
  "hmux/crates/terminal-core-ghostty/ghostty_proof_receipt.rs",
]);
// The nightly keeps its supply for 7 days.
const NIGHTS = 10;
const SUPPLY = /^linux-packages-(v.+)-supply$/;

const present = (listing) => (listing?.artifacts ?? []).filter((artifact) => !artifact.expired);

// Anybody's run may keep an artifact of this name, a fork's pull request included,
// so the first one that a release on main made counts.
function releaseSupply({ api, repository, workflowSha, releaseRun, tag }) {
  const route = tag
    ? `repos/${repository}/actions/artifacts?name=linux-packages-${tag}-supply&per_page=100`
    : `repos/${repository}/actions/runs/${releaseRun}/artifacts?per_page=100`;
  let refused = "none is kept, and a release keeps it for 14 days";
  for (const { id, name, workflow_run: run } of present(api(route))) {
    const named = SUPPLY.exec(name)?.[1];
    if (!isReleaseTag(named)) continue;
    refused = mainReleaseRunRefusal(api(`repos/${repository}/actions/runs/${run.id}`), { read: api, repository, workflowSha });
    if (refused === null) return { artifact: id, run: run.id, tag: named };
  }
  throw new Error(`No Linux supply of ${tag ? `the release ${tag}` : `release run ${releaseRun}`}: ${refused}.`);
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
 */
export function windowsReleaseInputs({ api, repository, workflowSha, releaseRun, tag }) {
  if (tag ? !isReleaseTag(tag) : !/^[1-9]\d*$/.test(releaseRun ?? "")) {
    throw new Error("Name a release run by its ID, or a release by its tag (vX.Y.Z).");
  }
  const helpers = releaseSupply({ api, repository, workflowSha, releaseRun, tag });
  const { type, sha } = api(`repos/${repository}/git/ref/tags/${helpers.tag}`).object;
  if (type !== "commit") throw new Error(`${helpers.tag} is not a tag on a commit.`);
  const proof = nightlyProof({ api, repository, sha });
  if (!proof) {
    throw new Error(
      `No nightly Windows build of the last days has a terminal core proof for the recipe of ${helpers.tag}. ` +
        "If main still has that recipe, the next nightly build (windows-desktop.yml) makes one. " +
        `Then run: gh workflow run windows-release.yml -f tag=${helpers.tag}. ` +
        "If main's recipe has changed since, this release can't be built any more.",
    );
  }
  return {
    tag: helpers.tag,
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
      tag: TAG,
    });
    appendFileSync(GITHUB_OUTPUT, Object.entries(inputs).map(([name, value]) => `${name}=${value}\n`).join(""));
    const message = `Builds and tests the Windows installer of ${inputs.tag} (${inputs.sha}). It is not signed, and nothing is published.`;
    console.log(message);
    if (GITHUB_STEP_SUMMARY) appendFileSync(GITHUB_STEP_SUMMARY, `${message}\n`);
  } catch (error) {
    console.error(`::error::${error instanceof Error ? error.message : String(error)}`);
    process.exitCode = 1;
  }
}
