import { describe, expect, test } from "vitest";
import { newestReleaseTag, releaseVersionFloor, reservedTagRefusal } from "./lib/release-version-floor.mjs";

const repository = "hebbianai/dure";
const sourceSha = "a".repeat(40);
// The protected main commit the new release runs from.
const workflowSha = "9".repeat(40);
const tagSha = "c".repeat(40);
const record = (changes = {}) => ({
  schemaVersion: 1,
  runId: "4242",
  sourceRef: "main",
  workflowSha: "d".repeat(40),
  sourceSha: "b".repeat(40),
  tag: "v0.2.120",
  verification: "full",
  ...changes,
});
const provenance = (changes = {}) => ({
  runId: "4242",
  sourceRef: "main",
  sourceSha: "b".repeat(40),
  tagSha,
  verification: "full",
  workflowSha: "d".repeat(40),
  ...changes,
});
const release = (value = provenance()) => ({
  id: 7,
  tag_name: "v0.2.120",
  draft: false,
  prerelease: true,
  body: `Dure notes.\n\n<!-- dure-release-v2 ${JSON.stringify(value)} -->`,
});
const refs = (...tags) => tags.map((tag) => ({ ref: `refs/tags/${tag}`, object: { type: "commit", sha: tagSha } }));
const run = (changes = {}) => ({
  id: 4242,
  repository: { full_name: repository },
  path: ".github/workflows/release.yml",
  event: "workflow_dispatch",
  head_branch: "main",
  head_sha: "d".repeat(40),
  actor: { login: "release-admin" },
  triggering_actor: { login: "release-admin" },
  ...changes,
});
const manifest = (version) => ({ content: Buffer.from(`{"version":"${version}"}\n`).toString("base64") });
const route = {
  tags: `repos/${repository}/git/matching-refs/tags/v`,
  published: `repos/${repository}/releases/tags/v0.2.120`,
  runs: `repos/${repository}/actions/workflows/release.yml/runs?event=workflow_dispatch&branch=main&per_page=30`,
  run: `repos/${repository}/actions/runs/4242`,
  workflow: `repos/${repository}/compare/${"d".repeat(40)}...${workflowSha}`,
  admin: `repos/${repository}/collaborators/release-admin/permission`,
  jobs: `repos/${repository}/actions/runs/4242/jobs?per_page=100`,
  tag: `repos/${repository}/git/ref/tags/v0.2.120`,
  commit: `repos/${repository}/commits/${tagSha}`,
  manifest: `repos/${repository}/contents/package.json?ref=${tagSha}`,
  source: `repos/${repository}/compare/${"b".repeat(40)}...${sourceSha}`,
};

/** A GitHub where an administrator's release run on main published v0.2.120,
 * unless told otherwise. An absent route answers null, as `api(route, { absent })`.
 * `selections` maps run ids to their release-selection records; a run missing
 * from it has none. */
function github({ routes = {}, selections = { 4242: record() } } = {}) {
  const answers = {
    [route.tags]: refs("v0.2.99", "v0.2.119", "v0.2.120"),
    [route.published]: release(),
    [route.runs]: { workflow_runs: [{ id: 4242 }] },
    [route.run]: run(),
    [route.workflow]: { status: "ahead" },
    [route.admin]: { permission: "admin" },
    [route.jobs]: { jobs: [{ name: "source", conclusion: "success" }, { name: "version", conclusion: "success" }] },
    [route.tag]: { object: { type: "commit", sha: tagSha } },
    [route.commit]: { parents: [{ sha: "b".repeat(40) }] },
    [route.manifest]: manifest("0.2.120"),
    [route.source]: { status: "ahead" },
    ...routes,
  };
  const reads = [];
  const api = (path) => {
    reads.push(path);
    if (answers[path] instanceof Error) throw answers[path];
    return answers[path] ?? null;
  };
  const readSelection = (runId) => {
    reads.push(`selection ${runId}`);
    const value = selections[runId];
    if (value === undefined) throw new Error("no artifact named release-selection");
    if (value instanceof Error) throw value;
    return value;
  };
  return { api, readSelection, reads };
}

function floor(options, overrides = {}) {
  const { api, readSelection, reads } = github(options);
  const lines = [];
  let waits = 0;
  const value = releaseVersionFloor({
    api,
    readSelection,
    repository,
    sourceSha,
    workflowSha,
    log: (line) => lines.push(line),
    wait: () => waits++,
    ...overrides,
  });
  return { value, lines, waits, reads };
}

describe("the newest release tag a release may follow (#1598)", () => {
  test("follows a published release whose run checks out", () => {
    const { value, lines, reads } = floor();
    expect({ value, lines }).toEqual({ value: "0.2.120", lines: [] });
    // Its notes name its run: no other run's record is read.
    expect(reads.filter((path) => path.startsWith("selection"))).toEqual(["selection 4242"]);
  });

  test("follows a tag reserved by a run that failed before publishing it", () => {
    // v0.2.120's run reserved the tag and failed in its build: no release exists.
    // A later run failed in preflight and wrote no record.
    const { value, lines, reads } = floor({
      routes: {
        [route.published]: null,
        [route.runs]: { workflow_runs: [{ id: 4300 }, { id: 4242 }, { id: 4100 }] },
      },
      selections: { 4242: record(), 4100: record({ runId: "4100", tag: "v0.2.119" }) },
    });
    expect({ value, lines }).toEqual({ value: "0.2.120", lines: [] });
    expect(reads.filter((path) => path.startsWith("selection"))).toEqual(["selection 4300", "selection 4242"]);
  });

  test("is the highest version tag, compared by number", () => {
    expect(newestReleaseTag(refs("v0.2.99", "v0.2.120", "v0.2.119", "mobile-v0.1.10", "v1.0.0-rc.1"))).toEqual({
      tag: "v0.2.120",
    });
    expect(newestReleaseTag([{ ref: "refs/heads/v9.9.9" }, ...refs("v0.2.1")])).toEqual({ tag: "v0.2.1" });
    expect(newestReleaseTag([])).toBeNull();
    // A tag too large to step from is refused only when it is the newest.
    expect(newestReleaseTag(refs("v0.2.120", "v0.0.9007199254740993"))).toEqual({ tag: "v0.2.120" });
    expect(newestReleaseTag(refs("v0.2.120", "v0.2.9007199254740991"))).toMatchObject({
      refused: "its tag is not a release version",
    });
  });

  test("leaves the version to main's files when there are no version tags", () => {
    expect(floor({ routes: { [route.tags]: [] } })).toMatchObject({ value: null, lines: [] });
  });

  const noRun = "no release run's record names it";
  const notMain = "its run is not a release.yml dispatch on main";
  const notAdmin = "its run was not started by an administrator";
  const unpublished = { [route.published]: null };
  test.each([
    ["a tag no run's record names", { routes: unpublished, selections: { 4242: record({ tag: "v0.2.119" }) } }, noRun],
    ["a tag whose run has no record", { routes: unpublished, selections: {} }, noRun],
    ["a record with a field too many", { selections: { 4242: { ...record(), extra: 1 } } }, noRun],
    ["a record with a malformed source", { selections: { 4242: record({ sourceSha: "main" }) } }, noRun],
    ["a record of another run", { selections: { 4242: record({ runId: "4100" }) } }, noRun],
    ["emergency verification outside 0.2", {
      routes: { [route.tags]: refs("v0.3.0"), [`repos/${repository}/releases/tags/v0.3.0`]: null },
      selections: { 4242: record({ tag: "v0.3.0", verification: "emergency-0.2" }) },
    }, noRun],
    ["a run of another workflow", { routes: { [route.run]: run({ path: ".github/workflows/other.yml" }) } }, notMain],
    ["a run of another repository", { routes: { [route.run]: run({ repository: { full_name: "someone/fork" } }) } }, notMain],
    ["a release.yml run that no dispatch started", { routes: { [route.run]: run({ event: "push" }) } }, notMain],
    ["a release run from another branch", { routes: { [route.run]: run({ head_branch: "fork-branch" }) } }, notMain],
    ["a release run of another workflow commit", { routes: { [route.run]: run({ head_sha: "e".repeat(40) }) } }, notMain],
    ["a run GitHub does not have", { routes: { [route.run]: null } }, notMain],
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
      { routes: { [route.jobs]: { jobs: [{ name: "version", conclusion: "failure" }] } } },
      "its run did not finish its version step",
    ],
    [
      "a run that never reached its version step",
      { routes: { [route.jobs]: { jobs: [{ name: "source", conclusion: "success" }, { name: "version", conclusion: "skipped" }] } } },
      "its run did not finish its version step",
    ],
    ["a run whose jobs GitHub does not have", { routes: { [route.jobs]: null } }, "its run did not finish its version step"],
    ["an annotated tag", { routes: { [route.tag]: { object: { type: "tag", sha: tagSha } } } }, "its tag is not a lightweight tag on a commit"],
    ["a tag that is gone", { routes: { [route.tag]: null } }, "its tag is not a lightweight tag on a commit"],
    [
      "a tag commit that does not step from its run's source",
      { routes: { [route.commit]: { parents: [{ sha: "1".repeat(40) }] } } },
      "its tag commit does not step from its run's source",
    ],
    [
      "a tag commit that merges",
      { routes: { [route.commit]: { parents: [{ sha: "b".repeat(40) }, { sha: "1".repeat(40) }] } } },
      "its tag commit does not step from its run's source",
    ],
    ["a version that does not match the tag", { routes: { [route.manifest]: manifest("0.9.0") } }, "its tag commit does not carry the tag's version"],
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
    [
      "an absurd tag",
      { routes: { [route.tags]: refs("v0.2.120", "v9007199254740993.0.0") } },
      "its tag is not a release version",
    ],
  ])("refuses %s and leaves the version to main's files", (_, options, why) => {
    const { value, lines, waits } = floor(options);
    expect(value).toBeNull();
    expect(lines).toHaveLength(1);
    expect(lines[0]).toMatch(/^not following the newest release tag v[\d.]+: /);
    expect(lines[0].endsWith(`: ${why}`)).toBe(true);
    // A refusal is an answer, not a failure to read: nothing is tried again.
    expect(waits).toBe(0);
  });

  test.each([
    ["the tags", { routes: { [route.tags]: new Error("HTTP 502") } }],
    ["the run", { routes: { [route.run]: new Error("HTTP 502") } }],
    ["the workflow's history", { routes: { [route.workflow]: new Error("HTTP 502") } }],
    ["an actor's permission", { routes: { [route.admin]: new Error("HTTP 502") } }],
    ["the run's jobs", { routes: { [route.jobs]: new Error("HTTP 502") } }],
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
    const value = releaseVersionFloor({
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

  test("checks one tag for the bookkeeping the same way", () => {
    const { api, readSelection } = github({ routes: { [route.published]: null } });
    const check = (tag) => reservedTagRefusal({ tag, api, readSelection, repository, sourceSha, workflowSha, wait: () => {} });
    expect(check("v0.2.120")).toBeNull();
    expect(check("v0.2.119")).toBe("no release run's record names it");
  });
});
