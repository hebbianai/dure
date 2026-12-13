import { describe, expect, test } from "vitest";
import {
  newestPublishedRelease,
  publishedReleaseFloor,
} from "./lib/published-release-floor.mjs";

const repository = "hebbianai/dure";
const sourceSha = "a".repeat(40);
const proof = {
  runId: "4242",
  sourceRef: "main",
  sourceSha: "b".repeat(40),
  tagSha: "c".repeat(40),
  verification: "full",
  workflowSha: "d".repeat(40),
};
const release = (tag, { draft = false, body = proofBody(proof) } = {}) => ({
  id: 7,
  tag_name: tag,
  draft,
  prerelease: true,
  body,
});
function proofBody(value) {
  return `Dure notes.\n\n<!-- dure-release-v2 ${JSON.stringify(value)} -->`;
}
const manifest = (version) => ({
  content: Buffer.from(`{"version":"${version}"}\n`).toString("base64"),
});

/** A GitHub that published v0.2.120 from a release run on main, unless told otherwise. */
function github({ releases = [release("v0.2.120")], routes = {}, selection } = {}) {
  const answers = {
    [`repos/${repository}/actions/runs/4242`]: {
      repository: { full_name: repository },
      path: ".github/workflows/release.yml",
      event: "workflow_dispatch",
      head_branch: "main",
      head_sha: proof.workflowSha,
    },
    [`repos/${repository}/git/ref/tags/v0.2.120`]: {
      object: { type: "commit", sha: proof.tagSha },
    },
    [`repos/${repository}/commits/${proof.tagSha}`]: { parents: [{ sha: proof.sourceSha }] },
    [`repos/${repository}/contents/package.json?ref=${proof.tagSha}`]: manifest("0.2.120"),
    [`repos/${repository}/compare/${proof.sourceSha}...${sourceSha}`]: { status: "ahead" },
    ...routes,
  };
  const reads = [];
  const api = (route) => {
    reads.push(route);
    const page = route.match(/^repos\/hebbianai\/dure\/releases\?per_page=100&page=(\d+)$/);
    if (page) return Number(page[1]) === 1 ? releases : [];
    if (!(route in answers)) throw new Error(`HTTP 404: ${route}`);
    if (answers[route] instanceof Error) throw answers[route];
    return answers[route];
  };
  const readSelection = (runId) => {
    reads.push(`selection ${runId}`);
    const value = selection ?? {
      schemaVersion: 1,
      runId: proof.runId,
      sourceRef: proof.sourceRef,
      workflowSha: proof.workflowSha,
      sourceSha: proof.sourceSha,
      tag: "v0.2.120",
      verification: proof.verification,
    };
    if (value instanceof Error) throw value;
    return value;
  };
  return { api, readSelection, reads };
}

function floor(options) {
  const { api, readSelection, reads } = github(options);
  const lines = [];
  const value = publishedReleaseFloor({
    api, readSelection, repository, sourceSha, log: (line) => lines.push(line), wait: () => {},
  });
  return { value, lines, reads };
}

describe("the newest published release a release may follow (#1598)", () => {
  test("is followed when every check passes", () => {
    expect(floor()).toMatchObject({ value: "0.2.120", lines: [] });
    // The new source may be the very source of that release.
    expect(
      floor({ routes: { [`repos/${repository}/compare/${proof.sourceSha}...${sourceSha}`]: { status: "identical" } } }),
    ).toMatchObject({ value: "0.2.120", lines: [] });
  });

  test("is the highest version that is not a draft, across every page", () => {
    expect(
      newestPublishedRelease([
        release("v0.2.121", { draft: true }),
        release("v0.2.99"),
        release("v0.2.120"),
        release("mobile-v0.1.10"),
        { tag_name: "v0.2.122" },
      ]).release.tag_name,
    ).toBe("v0.2.120");
    expect(newestPublishedRelease([release("v0.2.121", { draft: true })])).toBeNull();
    // A tag too large for a safe integer is refused only when it is the newest.
    expect(newestPublishedRelease([release("v0.2.120"), release("v0.0.9007199254740993")])).toEqual({
      release: release("v0.2.120"),
    });
    const full = Array.from({ length: 100 }, (_, index) => release(`v0.1.${index}`));
    const pages = { 1: full, 2: [release("v0.2.120")] };
    const reads = [];
    const value = publishedReleaseFloor({
      api: (route) => {
        reads.push(route);
        const page = route.match(/&page=(\d+)$/);
        if (page) return pages[page[1]] ?? [];
        return github().api(route);
      },
      readSelection: github().readSelection,
      repository,
      sourceSha,
      wait: () => {},
    });
    expect(value).toBe("0.2.120");
    expect(reads.filter((route) => route.includes("/releases?"))).toHaveLength(2);
  });

  test("leaves the version to main's files when nothing is published", () => {
    expect(floor({ releases: [] })).toMatchObject({ value: null, lines: [] });
    expect(floor({ releases: [release("v0.2.120", { draft: true })] })).toMatchObject({ value: null, lines: [] });
  });

  test.each([
    [
      "a release whose run is not a release.yml dispatch on main",
      { routes: { [`repos/${repository}/actions/runs/4242`]: { repository: { full_name: repository }, path: ".github/workflows/other.yml", event: "workflow_dispatch", head_branch: "main", head_sha: proof.workflowSha } } },
      "its run is not a release.yml dispatch on main",
    ],
    [
      "a release run from another branch",
      { routes: { [`repos/${repository}/actions/runs/4242`]: { repository: { full_name: repository }, path: ".github/workflows/release.yml", event: "workflow_dispatch", head_branch: "fork-branch", head_sha: proof.workflowSha } } },
      "its run is not a release.yml dispatch on main",
    ],
    [
      "a release run of another workflow commit",
      { routes: { [`repos/${repository}/actions/runs/4242`]: { repository: { full_name: repository }, path: ".github/workflows/release.yml", event: "workflow_dispatch", head_branch: "main", head_sha: "e".repeat(40) } } },
      "its run is not a release.yml dispatch on main",
    ],
    [
      "a run of another repository",
      { routes: { [`repos/${repository}/actions/runs/4242`]: { repository: { full_name: "someone/fork" }, path: ".github/workflows/release.yml", event: "workflow_dispatch", head_branch: "main", head_sha: proof.workflowSha } } },
      "its run is not a release.yml dispatch on main",
    ],
    [
      "a release.yml run that no dispatch started",
      { routes: { [`repos/${repository}/actions/runs/4242`]: { repository: { full_name: repository }, path: ".github/workflows/release.yml", event: "push", head_branch: "main", head_sha: proof.workflowSha } } },
      "its run is not a release.yml dispatch on main",
    ],
    [
      "a real release run that was made for another tag",
      { selection: { schemaVersion: 1, runId: proof.runId, sourceRef: proof.sourceRef, workflowSha: proof.workflowSha, sourceSha: proof.sourceSha, tag: "v0.2.119", verification: proof.verification } },
      "its run was not made for this tag",
    ],
    [
      "a run whose record names another source",
      { selection: { schemaVersion: 1, runId: proof.runId, sourceRef: proof.sourceRef, workflowSha: proof.workflowSha, sourceSha: "1".repeat(40), tag: "v0.2.120", verification: proof.verification } },
      "its run was not made for this tag",
    ],
    [
      "a tag commit that does not step from its source",
      { routes: { [`repos/${repository}/commits/${proof.tagSha}`]: { parents: [{ sha: "1".repeat(40) }] } } },
      "its tag commit does not step from its source",
    ],
    [
      "a tag commit that merges",
      { routes: { [`repos/${repository}/commits/${proof.tagSha}`]: { parents: [{ sha: proof.sourceSha }, { sha: "1".repeat(40) }] } } },
      "its tag commit does not step from its source",
    ],
    [
      "emergency provenance on a version outside 0.2",
      {
        releases: [release("v0.3.0", { body: proofBody({ ...proof, verification: "emergency-0.2" }) })],
      },
      "it has no valid release provenance",
    ],
    [
      "a tag commit that differs from the provenance",
      { routes: { [`repos/${repository}/git/ref/tags/v0.2.120`]: { object: { type: "commit", sha: "f".repeat(40) } } } },
      "its tag commit is not the one its provenance names",
    ],
    [
      "an annotated tag",
      { routes: { [`repos/${repository}/git/ref/tags/v0.2.120`]: { object: { type: "tag", sha: proof.tagSha } } } },
      "its tag commit is not the one its provenance names",
    ],
    [
      "a version that does not match the tag",
      { routes: { [`repos/${repository}/contents/package.json?ref=${proof.tagSha}`]: manifest("0.9.0") } },
      "its tag commit does not carry the tag's version",
    ],
    [
      "a source that is not an ancestor of the new source",
      { routes: { [`repos/${repository}/compare/${proof.sourceSha}...${sourceSha}`]: { status: "diverged" } } },
      "its source is not in the new source's history",
    ],
    [
      "a source newer than the new source",
      { routes: { [`repos/${repository}/compare/${proof.sourceSha}...${sourceSha}`]: { status: "behind" } } },
      "its source is not in the new source's history",
    ],
    [
      "an absurd tag",
      { releases: [release("v0.2.120"), release("v9007199254740993.0.0")] },
      "its tag is not a release version",
    ],
    [
      "a release without provenance",
      { releases: [release("v0.2.120", { body: "Dure notes." })] },
      "it has no valid release provenance",
    ],
    [
      "provenance missing a field",
      { releases: [release("v0.2.120", { body: proofBody({ ...proof, runId: undefined }) })] },
      "it has no valid release provenance",
    ],
  ])("refuses %s and leaves the version to main's files", (_, options, why) => {
    const { value, lines } = floor(options);
    expect(value).toBeNull();
    expect(lines).toHaveLength(1);
    expect(lines[0]).toContain(why);
  });

  test.each([
    ["the listing", { releases: new Error("HTTP 502") }],
    ["the run", { routes: { [`repos/${repository}/actions/runs/4242`]: new Error("HTTP 502") } }],
    ["the tag", { routes: { [`repos/${repository}/git/ref/tags/v0.2.120`]: new Error("HTTP 404") } }],
    ["the comparison", { routes: { [`repos/${repository}/compare/${proof.sourceSha}...${sourceSha}`]: new Error("HTTP 502") } }],
    ["the run's record", { selection: new Error("no artifact named release-selection") }],
  ])("leaves the version to main's files when GitHub cannot read %s", (_, options) => {
    const { api, readSelection } = github(options);
    const lines = [];
    let waits = 0;
    const value = publishedReleaseFloor({
      api: (route) => {
        if (options.releases instanceof Error && route.includes("/releases?")) throw options.releases;
        return api(route);
      },
      readSelection,
      repository,
      sourceSha,
      log: (line) => lines.push(line),
      wait: () => waits++,
    });
    expect(value).toBeNull();
    expect(lines).toEqual([expect.stringContaining("GitHub could not be read")]);
    // Three tries, two waits between them.
    expect(waits).toBe(2);
  });

  test("tries a read that fails once again before giving up", () => {
    const { api, readSelection } = github();
    let failures = 1;
    const value = publishedReleaseFloor({
      api: (route) => {
        if (route.includes("/compare/") && failures-- > 0) throw new Error("HTTP 502");
        return api(route);
      },
      readSelection,
      repository,
      sourceSha,
      wait: () => {},
    });
    expect(value).toBe("0.2.120");
  });
});
