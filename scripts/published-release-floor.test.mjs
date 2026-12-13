import { describe, expect, test } from "vitest";
import {
  newestPublishedRelease,
  publishedReleaseFloor,
} from "./lib/published-release-floor.mjs";

const repository = "hebbianai/dure";
const sourceSha = "a".repeat(40);
// The protected main commit the new release runs from.
const workflowSha = "9".repeat(40);
const proof = {
  runId: "4242",
  sourceRef: "main",
  sourceSha: "b".repeat(40),
  tagSha: "c".repeat(40),
  verification: "full",
  workflowSha: "d".repeat(40),
};
function proofBody(value) {
  return `Dure notes.\n\n<!-- dure-release-v2 ${JSON.stringify(value)} -->`;
}
const release = (tag, { draft = false, body = proofBody(proof) } = {}) => ({
  id: 7,
  tag_name: tag,
  draft,
  prerelease: true,
  body,
});
const manifest = (version) => ({
  content: Buffer.from(`{"version":"${version}"}\n`).toString("base64"),
});
const run = (changes = {}) => ({
  repository: { full_name: repository },
  path: ".github/workflows/release.yml",
  event: "workflow_dispatch",
  head_branch: "main",
  head_sha: proof.workflowSha,
  actor: { login: "release-admin" },
  triggering_actor: { login: "release-admin" },
  ...changes,
});
const record = (changes = {}) => ({
  schemaVersion: 1,
  runId: proof.runId,
  sourceRef: proof.sourceRef,
  workflowSha: proof.workflowSha,
  sourceSha: proof.sourceSha,
  tag: "v0.2.120",
  verification: proof.verification,
  ...changes,
});
const route = {
  run: `repos/${repository}/actions/runs/4242`,
  workflow: `repos/${repository}/compare/${proof.workflowSha}...${workflowSha}`,
  admin: `repos/${repository}/collaborators/release-admin/permission`,
  jobs: `repos/${repository}/actions/runs/4242/jobs?per_page=100`,
  tag: `repos/${repository}/git/ref/tags/v0.2.120`,
  commit: `repos/${repository}/commits/${proof.tagSha}`,
  manifest: `repos/${repository}/contents/package.json?ref=${proof.tagSha}`,
  source: `repos/${repository}/compare/${proof.sourceSha}...${sourceSha}`,
};

/** A GitHub where an administrator's release run on main published v0.2.120,
 * unless told otherwise. An absent route answers null, as `api(route, { absent })`. */
function github({ releases = [release("v0.2.120")], routes = {}, selection = record() } = {}) {
  const answers = {
    [route.run]: run(),
    [route.workflow]: { status: "ahead" },
    [route.admin]: { permission: "admin" },
    [route.jobs]: { jobs: [{ name: "source", conclusion: "success" }, { name: "version", conclusion: "success" }] },
    [route.tag]: { object: { type: "commit", sha: proof.tagSha } },
    [route.commit]: { parents: [{ sha: proof.sourceSha }] },
    [route.manifest]: manifest("0.2.120"),
    [route.source]: { status: "ahead" },
    ...routes,
  };
  const api = (path) => {
    const page = path.match(/^repos\/hebbianai\/dure\/releases\?per_page=100&page=(\d+)$/);
    if (page) {
      if (releases instanceof Error) throw releases;
      return Number(page[1]) === 1 ? releases : [];
    }
    if (answers[path] instanceof Error) throw answers[path];
    return answers[path] ?? null;
  };
  const readSelection = () => {
    if (selection instanceof Error) throw selection;
    return selection;
  };
  return { api, readSelection };
}

function floor(options, overrides = {}) {
  const lines = [];
  let waits = 0;
  const value = publishedReleaseFloor({
    ...github(options),
    repository,
    sourceSha,
    workflowSha,
    log: (line) => lines.push(line),
    wait: () => waits++,
    ...overrides,
  });
  return { value, lines, waits };
}

describe("the newest published release a release may follow (#1598)", () => {
  test("is followed when every check passes", () => {
    expect(floor()).toMatchObject({ value: "0.2.120", lines: [] });
    // The new source may be the very source of that release, from the same workflow.
    expect(
      floor({ routes: { [route.source]: { status: "identical" }, [route.workflow]: { status: "identical" } } }),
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
    // A tag too large to step from is refused only when it is the newest.
    expect(newestPublishedRelease([release("v0.2.120"), release("v0.0.9007199254740993")])).toEqual({
      release: release("v0.2.120"),
    });
    const { api, readSelection } = github();
    const full = Array.from({ length: 100 }, (_, index) => release(`v0.1.${index}`));
    const pages = { 1: full, 2: [release("v0.2.120")] };
    const reads = [];
    const value = publishedReleaseFloor({
      api: (path) => {
        reads.push(path);
        const page = path.match(/&page=(\d+)$/);
        return page ? pages[page[1]] ?? [] : api(path);
      },
      readSelection,
      repository,
      sourceSha,
      workflowSha,
      wait: () => {},
    });
    expect(value).toBe("0.2.120");
    expect(reads.filter((path) => path.includes("/releases?"))).toHaveLength(2);
  });

  test("gives up on a listing that does not end after 100 pages", () => {
    const { readSelection } = github();
    const full = Array.from({ length: 100 }, (_, index) => release(`v0.1.${index}`));
    let pages = 0;
    const lines = [];
    const value = publishedReleaseFloor({
      api: (path) => {
        if (path.includes("/releases?")) pages++;
        return full;
      },
      readSelection,
      repository,
      sourceSha,
      workflowSha,
      log: (line) => lines.push(line),
      wait: () => {},
    });
    expect(value).toBeNull();
    expect(pages).toBe(100);
    expect(lines).toEqual([expect.stringContaining("the release listing does not end")]);
  });

  test("leaves the version to main's files when nothing is published", () => {
    expect(floor({ releases: [] })).toMatchObject({ value: null, lines: [] });
    expect(floor({ releases: [release("v0.2.120", { draft: true })] })).toMatchObject({ value: null, lines: [] });
  });

  const notMain = "its run is not a release.yml dispatch on main";
  const notAdmin = "its run was not started by an administrator";
  test.each([
    ["a run of another workflow", { routes: { [route.run]: run({ path: ".github/workflows/other.yml" }) } }, notMain],
    ["a run of another repository", { routes: { [route.run]: run({ repository: { full_name: "someone/fork" } }) } }, notMain],
    ["a release.yml run that no dispatch started", { routes: { [route.run]: run({ event: "push" }) } }, notMain],
    ["a release run from another branch", { routes: { [route.run]: run({ head_branch: "fork-branch" }) } }, notMain],
    ["a release run of another workflow commit", { routes: { [route.run]: run({ head_sha: "e".repeat(40) }) } }, notMain],
    ["a run that GitHub does not have", { routes: { [route.run]: null } }, notMain],
    [
      // A dispatch on a tag named like the branch reports head_branch "main".
      "a run whose workflow is not in protected main's history",
      { routes: { [route.workflow]: { status: "diverged" } } },
      "its run's workflow is not in protected main's history",
    ],
    [
      "a run whose workflow is newer than protected main",
      { routes: { [route.workflow]: { status: "behind" } } },
      "its run's workflow is not in protected main's history",
    ],
    [
      "a run started by a writer",
      { routes: { [route.run]: run({ actor: { login: "writer" } }), [`repos/${repository}/collaborators/writer/permission`]: { permission: "write" } } },
      notAdmin,
    ],
    [
      "a run started again by a writer",
      { routes: { [route.run]: run({ triggering_actor: { login: "writer" } }), [`repos/${repository}/collaborators/writer/permission`]: { permission: "write" } } },
      notAdmin,
    ],
    ["a run started by someone who is no collaborator", { routes: { [route.run]: run({ actor: { login: "stranger" } }) } }, notAdmin],
    ["a run without an actor", { routes: { [route.run]: run({ actor: null }) } }, notAdmin],
    [
      "a run that failed before its version step finished",
      { routes: { [route.jobs]: { jobs: [{ name: "source", conclusion: "success" }, { name: "version", conclusion: "failure" }] } } },
      "its run did not finish its version step",
    ],
    [
      "a run that never reached its version step",
      { routes: { [route.jobs]: { jobs: [{ name: "source", conclusion: "success" }, { name: "version", conclusion: "skipped" }] } } },
      "its run did not finish its version step",
    ],
    ["a run whose jobs GitHub does not have", { routes: { [route.jobs]: null } }, "its run did not finish its version step"],
    ["a real release run that was made for another tag", { selection: record({ tag: "v0.2.119" }) }, "its run was not made for this tag"],
    ["a run whose record names another source", { selection: record({ sourceSha: "1".repeat(40) }) }, "its run was not made for this tag"],
    [
      "a tag commit that differs from the provenance",
      { routes: { [route.tag]: { object: { type: "commit", sha: "f".repeat(40) } } } },
      "its tag commit is not the one its provenance names",
    ],
    [
      "an annotated tag",
      { routes: { [route.tag]: { object: { type: "tag", sha: proof.tagSha } } } },
      "its tag commit is not the one its provenance names",
    ],
    ["a tag that is gone", { routes: { [route.tag]: null } }, "its tag commit is not the one its provenance names"],
    [
      "a tag commit that does not step from its source",
      { routes: { [route.commit]: { parents: [{ sha: "1".repeat(40) }] } } },
      "its tag commit does not step from its source",
    ],
    [
      "a tag commit that merges",
      { routes: { [route.commit]: { parents: [{ sha: proof.sourceSha }, { sha: "1".repeat(40) }] } } },
      "its tag commit does not step from its source",
    ],
    [
      "a version that does not match the tag",
      { routes: { [route.manifest]: manifest("0.9.0") } },
      "its tag commit does not carry the tag's version",
    ],
    ["a tag commit without package.json", { routes: { [route.manifest]: null } }, "its tag commit does not carry the tag's version"],
    [
      "a source that is not an ancestor of the new source",
      { routes: { [route.source]: { status: "diverged" } } },
      "its source is not in the new source's history",
    ],
    [
      "a source newer than the new source",
      { routes: { [route.source]: { status: "behind" } } },
      "its source is not in the new source's history",
    ],
    ["an absurd tag", { releases: [release("v0.2.120"), release("v9007199254740993.0.0")] }, "its tag is not a release version"],
    [
      // The next version would not be a safe integer any more.
      "a tag one step from the largest safe integer",
      { releases: [release("v0.2.120"), release("v0.2.9007199254740991")] },
      "its tag is not a release version",
    ],
    ["a release without provenance", { releases: [release("v0.2.120", { body: "Dure notes." })] }, "it has no valid release provenance"],
    [
      "provenance missing a field",
      { releases: [release("v0.2.120", { body: proofBody({ ...proof, runId: undefined }) })] },
      "it has no valid release provenance",
    ],
    [
      "emergency provenance on a version outside 0.2",
      { releases: [release("v0.3.0", { body: proofBody({ ...proof, verification: "emergency-0.2" }) })] },
      "it has no valid release provenance",
    ],
  ])("refuses %s and leaves the version to main's files", (_, options, why) => {
    const { value, lines, waits } = floor(options);
    expect(value).toBeNull();
    expect(lines).toEqual([`not following the newest published release ${lines[0]?.match(/v[\d.]+/)?.[0]}: ${why}`]);
    // A refusal is an answer, not a failure to read: nothing is tried again.
    expect(waits).toBe(0);
  });

  test.each([
    ["the listing", { releases: new Error("HTTP 502") }],
    ["the run", { routes: { [route.run]: new Error("HTTP 502") } }],
    ["the workflow's history", { routes: { [route.workflow]: new Error("HTTP 502") } }],
    ["an actor's permission", { routes: { [route.admin]: new Error("HTTP 502") } }],
    ["the run's jobs", { routes: { [route.jobs]: new Error("HTTP 502") } }],
    ["the run's record", { selection: new Error("no artifact named release-selection") }],
    ["the tag", { routes: { [route.tag]: new Error("HTTP 502") } }],
    ["the comparison", { routes: { [route.source]: new Error("HTTP 502") } }],
  ])("leaves the version to main's files when GitHub cannot read %s", (_, options) => {
    const { value, lines, waits } = floor(options);
    expect(value).toBeNull();
    expect(lines).toEqual([expect.stringContaining("GitHub could not be read")]);
    // Three tries, two waits between them.
    expect(waits).toBe(2);
    // The version step waits out more of an outage.
    expect(floor(options, { attempts: 6 }).waits).toBe(5);
  });

  test("tries a read that fails once again before giving up", () => {
    const { api, readSelection } = github();
    let failures = 1;
    const value = publishedReleaseFloor({
      api: (path) => {
        if (path.includes("/compare/") && failures-- > 0) throw new Error("HTTP 502");
        return api(path);
      },
      readSelection,
      repository,
      sourceSha,
      workflowSha,
      wait: () => {},
    });
    expect(value).toBe("0.2.120");
  });
});
