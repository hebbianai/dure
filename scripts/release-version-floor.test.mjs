import { describe, expect, test } from "vitest";
import {
  releaseTagsNewestFirst, releaseVersionFloor, reservedTagRefusal, versionCommitMessage,
} from "./lib/release-version-floor.mjs";

const repository = "hebbianai/dure";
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
// An older tag's commit names no run: the ten newest release runs created before
// it may be the one that made it.
const tagDate = "2026-12-13T12:00:00Z";
const runs =
  `repos/${repository}/actions/workflows/release.yml/runs?event=workflow_dispatch&branch=main&created=` +
  `${encodeURIComponent("<=2026-12-13T12:00:00.000Z")}&per_page=10`;
const artifacts = (runId) => `repos/${repository}/actions/runs/${runId}/artifacts?name=release-selection`;
const route = {
  tags: `repos/${repository}/git/matching-refs/tags/v`,
  published: `repos/${repository}/releases/tags/v0.2.120`,
  runs,
  run: `repos/${repository}/actions/runs/4242`,
  workflow: `repos/${repository}/compare/${"d".repeat(40)}...${workflowSha}`,
  admin: `repos/${repository}/collaborators/release-admin/permission`,
  jobs: `repos/${repository}/actions/runs/4242/jobs?per_page=100`,
  tag: `repos/${repository}/git/ref/tags/v0.2.120`,
  commit: `repos/${repository}/commits/${tagSha}`,
  manifest: `repos/${repository}/contents/package.json?ref=${tagSha}`,
};

/** A GitHub where an administrator's release run on main published v0.2.120,
 * unless told otherwise. An absent route answers null, as `api(route, { absent })`.
 * `selections` maps run ids to their release-selection records, which GitHub
 * lists as an artifact of the run; a run missing from it lists none. */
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
    [route.commit]: { commit: { committer: { date: tagDate } }, parents: [{ sha: "b".repeat(40) }] },
    [route.manifest]: manifest("0.2.120"),
    ...routes,
  };
  for (const runId of Object.keys(selections))
    if (!(artifacts(runId) in answers)) answers[artifacts(runId)] = { artifacts: [{ name: "release-selection", expired: false }] };
  for (const runId of [4100, 4242, 4300]) if (!(artifacts(runId) in answers)) answers[artifacts(runId)] = { artifacts: [] };
  const reads = [];
  const api = (path) => {
    reads.push(path);
    if (answers[path] instanceof Error) throw answers[path];
    return answers[path] ?? null;
  };
  const readSelection = (runId) => {
    reads.push(`selection ${runId}`);
    const value = selections[runId];
    if (value === undefined) throw new Error(`run ${runId} lists no record to download`);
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
    // Its notes name its run: no other run's record is read, nor the run list.
    expect(reads.filter((path) => path.startsWith("selection"))).toEqual(["selection 4242"]);
    expect(reads).not.toContain(route.runs);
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
    // A run that lists no record is not downloaded from.
    expect(reads).toContain(artifacts(4300));
    expect(reads.filter((path) => path.startsWith("selection"))).toEqual(["selection 4242"]);
  });

  test("follows a 0.2.x release whose run recorded the short check under its former name (#2865)", () => {
    const { value, lines } = floor({
      routes: { [route.published]: release(provenance({ verification: "emergency-0.2" })) },
      selections: { 4242: record({ verification: "emergency-0.2" }) },
    });
    expect({ value, lines }).toEqual({ value: "0.2.120", lines: [] });
  });

  test("follows a 0.3.x tag whose run recorded the Beta short check (#2865)", () => {
    const { value, lines } = floor({
      routes: {
        [route.tags]: refs("v0.3.0"),
        [`repos/${repository}/releases/tags/v0.3.0`]: null,
        [`repos/${repository}/git/ref/tags/v0.3.0`]: { object: { type: "commit", sha: tagSha } },
        [route.manifest]: manifest("0.3.0"),
      },
      selections: { 4242: record({ tag: "v0.3.0", verification: "beta" }) },
    });
    expect({ value, lines }).toEqual({ value: "0.3.0", lines: [] });
  });

  test("is the highest version tag, compared by number", () => {
    expect(releaseTagsNewestFirst(refs("v0.2.99", "v0.2.120", "v0.2.119", "mobile-v0.1.10", "v1.0.0-rc.1", "v0.2.120"))).toEqual([
      "v0.2.120",
      "v0.2.119",
      "v0.2.99",
    ]);
    expect(releaseTagsNewestFirst([{ ref: "refs/heads/v9.9.9" }, ...refs("v0.2.1")])).toEqual(["v0.2.1"]);
    expect(releaseTagsNewestFirst([])).toEqual([]);
    // A tag too large to step from is refused only when it is the newest.
    expect(floor({ routes: { [route.tags]: refs("v0.2.120", "v0.0.9007199254740993") } }).value).toBe("0.2.120");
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
    [
      "a tag whose run's record expired",
      { routes: { ...unpublished, [artifacts(4242)]: { artifacts: [{ name: "release-selection", expired: true }] } } },
      noRun,
    ],
    ["a tag whose run GitHub no longer has", { routes: { ...unpublished, [artifacts(4242)]: null } }, noRun],
    ["emergency verification outside 0.2", {
      routes: {
        [route.tags]: refs("v0.3.0"),
        [`repos/${repository}/releases/tags/v0.3.0`]: null,
        [`repos/${repository}/git/ref/tags/v0.3.0`]: { object: { type: "commit", sha: tagSha } },
        [route.manifest]: manifest("0.3.0"),
      },
      selections: { 4242: record({ tag: "v0.3.0", verification: "emergency-0.2" }) },
    }, noRun],
    ["a run of another workflow", { routes: { [route.run]: run({ path: ".github/workflows/other.yml" }) } }, notMain],
    ["a run of another repository", { routes: { [route.run]: run({ repository: { full_name: "someone/fork" } }) } }, notMain],
    ["a release.yml run that no dispatch started", { routes: { [route.run]: run({ event: "push" }) } }, notMain],
    ["a release run from another branch", { routes: { [route.run]: run({ head_branch: "fork-branch" }) } }, notMain],
    ["a release run of another workflow commit", { routes: { [route.run]: run({ head_sha: "e".repeat(40) }) } }, notMain],
    ["a run GitHub does not have", { routes: { [route.run]: null } }, notMain],
    ["a run GitHub reports under another id", { routes: { [route.run]: run({ id: 4100 }) } }, notMain],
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
    ["the tag's release", { routes: { [route.published]: new Error("HTTP 502") } }],
    ["the release runs", { routes: { ...unpublished, [route.runs]: new Error("HTTP 502") } }],
    ["a run's artifacts", { routes: { [artifacts(4242)]: new Error("HTTP 502") } }],
    // GitHub lists the record but can't hand it over: no other run is taken instead.
    ["a run's record", { selections: { 4242: new Error("HTTP 502") } }],
    ["the tag commit", { routes: { [route.commit]: new Error("HTTP 502") } }],
    ["the run", { routes: { [route.run]: new Error("HTTP 502") } }],
    ["the workflow's history", { routes: { [route.workflow]: new Error("HTTP 502") } }],
    ["an actor's permission", { routes: { [route.admin]: new Error("HTTP 502") } }],
    ["the run's jobs", { routes: { [route.jobs]: new Error("HTTP 502") } }],
    ["the tag", { routes: { [route.tag]: new Error("HTTP 502") } }],
  ])("leaves the version to main's files when GitHub cannot read %s", (_, options) => {
    const { value, lines, waits } = floor(options);
    expect(value).toBeNull();
    expect(lines).toEqual([expect.stringContaining("GitHub could not be read")]);
    // Three tries, two waits between them.
    expect(waits).toBe(2);
    // The version step waits out more of an outage.
    expect(floor(options, { attempts: 6 }).waits).toBe(5);
  });

  test("leaves the version to main's files when a run's artifacts are no list", () => {
    const { value, lines } = floor({ routes: { [artifacts(4242)]: { message: "Server Error" } } });
    expect({ value, lines }).toEqual({
      value: null,
      lines: ["not following any release tag: GitHub could not be read (the run's artifact listing is not a list)"],
    });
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
      workflowSha,
      wait: () => {},
    });
    expect(value).toBe("0.2.120");
  });

  test("checks tags for the bookkeeping the same way, reading each run's record once", () => {
    const { api, readSelection, reads } = github({ routes: { [route.published]: null } });
    const records = new Map();
    const check = (tag) =>
      reservedTagRefusal({ tag, api, readSelection, repository, workflowSha, records, wait: () => {} });
    expect(check("v0.2.120")).toBeNull();
    expect(check("v0.2.120")).toBeNull();
    expect(check("v0.2.119")).toBe("its tag is not a lightweight tag on a commit");
    expect(reads.filter((path) => path === artifacts(4242) || path.startsWith("selection"))).toEqual([
      artifacts(4242),
      "selection 4242",
    ]);
  });

  describe("a rerun of the version step", () => {
    // Run 4300 reserved v0.2.121 and failed after its version step pushed it.
    const rerun = {
      routes: { [route.tags]: refs("v0.2.119", "v0.2.120", "v0.2.121") },
      selections: { 4242: record(), 4300: record({ runId: "4300", tag: "v0.2.121" }) },
    };

    test("steps past the tag its own run reserved, to the release before it", () => {
      const { value, lines, reads } = floor(rerun, { currentRunId: "4300" });
      expect({ value, lines }).toEqual({ value: "0.2.120", lines: [] });
      // It first makes sure that no other run reserved v0.2.121.
      expect(reads).toContain(`repos/${repository}/git/ref/tags/v0.2.121`);
      // Another run's rerun judges the newest tag, which here has no tag ref.
      expect(floor(rerun, { currentRunId: "4242" }).lines).toEqual([
        "not following the newest release tag v0.2.121: its tag is not a lightweight tag on a commit",
      ]);
      expect(floor(rerun).lines).toEqual([
        "not following the newest release tag v0.2.121: its tag is not a lightweight tag on a commit",
      ]);
    });

    test("steps past its own tag when that tag's commit names this run", () => {
      const ownSha = "e".repeat(40);
      const routes = {
        ...rerun.routes,
        [`repos/${repository}/git/ref/tags/v0.2.121`]: { object: { type: "commit", sha: ownSha } },
        [`repos/${repository}/contents/package.json?ref=${ownSha}`]: manifest("0.2.121"),
        [`repos/${repository}/commits/${ownSha}`]: {
          commit: { committer: { date: tagDate }, message: versionCommitMessage("v0.2.121", "4300") },
          parents: [{ sha: "b".repeat(40) }],
        },
      };
      const { value, lines, reads } = floor({ ...rerun, routes }, { currentRunId: "4300" });
      expect({ value, lines }).toEqual({ value: "0.2.120", lines: [] });
      expect(reads).not.toContain(`repos/${repository}/actions/runs/4300`);
    });

    test("judges the release before its own tag like any other", () => {
      const refused = floor(
        { ...rerun, routes: { ...rerun.routes, [route.workflow]: { status: "diverged" } } },
        { currentRunId: "4300" },
      );
      expect(refused).toMatchObject({
        value: null,
        lines: ["not following the release tag v0.2.120 before this run's own v0.2.121: its run's workflow is not in protected main's history"],
      });
      // Its own tag is the only one: main's files decide.
      expect(floor({ ...rerun, routes: { [route.tags]: refs("v0.2.121") } }, { currentRunId: "4300" })).toMatchObject({
        value: null,
        lines: [],
      });
      // A record that names it but isn't the release's own shape is not its own.
      const malformed = { ...rerun, selections: { ...rerun.selections, 4300: { ...record({ runId: "4300", tag: "v0.2.121" }), extra: 1 } } };
      expect(floor(malformed, { currentRunId: "4300" }).value).toBeNull();
    });

    test("follows the newest tag when another run verifiably reserved it", () => {
      // Run 4300 selected v0.2.120 too, but failed before its version step;
      // run 4242 pushed v0.2.120. A rerun of 4300 must not take that tag as its own.
      const { value, lines } = floor(
        { selections: { 4242: record(), 4300: record({ runId: "4300" }) } },
        { currentRunId: "4300" },
      );
      expect({ value, lines }).toEqual({ value: "0.2.120", lines: [] });
    });

    test("judges the newest tag when its own record is absent, and reads none when it can't be read", () => {
      const absent = floor(
        { ...rerun, routes: { ...rerun.routes, [artifacts(4300)]: { artifacts: [{ name: "release-selection", expired: true }] } } },
        { currentRunId: "4300" },
      );
      expect(absent.lines).toEqual([
        "not following the newest release tag v0.2.121: its tag is not a lightweight tag on a commit",
      ]);
      const unreadable = floor(
        { ...rerun, selections: { ...rerun.selections, 4300: new Error("HTTP 502") } },
        { currentRunId: "4300" },
      );
      expect(unreadable).toMatchObject({ value: null, lines: [expect.stringContaining("GitHub could not be read")] });
    });

    test("never takes its own run for the run that reserved an earlier tag", () => {
      const { value, reads } = floor(
        {
          routes: { ...rerun.routes, ...unpublished, [route.runs]: { workflow_runs: [{ id: 4300 }, { id: 4242 }] } },
          selections: rerun.selections,
        },
        { currentRunId: "4300" },
      );
      expect(value).toBe("0.2.120");
      expect(reads.filter((path) => path.startsWith("selection"))).toEqual(["selection 4300", "selection 4242"]);
      expect(reads).not.toContain(`repos/${repository}/actions/runs/4300`);
    });
  });

  test("tries every run whose record names the tag, and follows the first that passes", () => {
    // The release's notes name an older run of the same tag that a writer started.
    const older = {
      [route.published]: release(provenance({ runId: "4100" })),
      [`repos/${repository}/actions/runs/4100`]: run({ id: 4100, actor: { login: "writer" } }),
      [`repos/${repository}/collaborators/writer/permission`]: { permission: "write" },
    };
    const selections = { 4100: record({ runId: "4100" }), 4242: record() };
    expect(floor({ routes: older, selections })).toMatchObject({ value: "0.2.120", lines: [] });
    // When none passes, the first refusal is the reason.
    expect(floor({ routes: { ...older, [route.jobs]: { jobs: [] } }, selections }).lines).toEqual([
      "not following the newest release tag v0.2.120: its run was not started by an administrator",
    ]);
  });

  test.each([null, {}, { workflow_runs: null }])("leaves the version to main's files when the release runs are %j", (listing) => {
    const { value, lines } = floor({ routes: { ...unpublished, [route.runs]: listing } });
    expect({ value, lines }).toEqual({
      value: null,
      lines: ["not following any release tag: GitHub could not be read (the release run listing is not a list)"],
    });
  });

  test("skips a run id that is not a number", () => {
    const { value, reads } = floor({
      routes: { ...unpublished, [route.runs]: { workflow_runs: [{ id: "4242x" }, { id: -1 }, {}, null, { id: 4242 }] } },
    });
    expect(value).toBe("0.2.120");
    expect(reads.filter((path) => path.includes("/actions/runs/") && path.includes("/artifacts"))).toEqual([artifacts(4242)]);
  });

  test("reads a bounded number of runs for an older tag that no run's record names", () => {
    expect(route.runs).toBe(
      "repos/hebbianai/dure/actions/workflows/release.yml/runs?event=workflow_dispatch&branch=main" +
        "&created=%3C%3D2026-12-13T12%3A00%3A00.000Z&per_page=10",
    );
    // Ten runs, each with a record of another tag.
    const ids = Array.from({ length: 10 }, (_, index) => 5000 + index);
    const { lines, reads } = floor({
      routes: { ...unpublished, [route.runs]: { workflow_runs: ids.map((id) => ({ id })) } },
      selections: Object.fromEntries(ids.map((id) => [id, record({ runId: String(id), tag: "v0.2.119" })])),
    });
    expect(lines).toEqual([`not following the newest release tag v0.2.120: ${noRun}`]);
    expect(reads.filter((path) => path.includes("/workflows/release.yml/runs"))).toEqual([route.runs]);
    // The tags, the tag, its version, its commit, its release and the runs; then two for each run.
    expect(reads).toHaveLength(6 + 2 * ids.length);
    // A tag commit without a date leaves only the run a release names.
    const undated = floor({ routes: { ...unpublished, [route.commit]: { parents: [{ sha: "b".repeat(40) }] } } });
    expect(undated.lines).toEqual([`not following the newest release tag v0.2.120: ${noRun}`]);
    expect(undated.reads.some((path) => path.includes("/workflows/release.yml/runs"))).toBe(false);
  });

  describe("a tag whose commit names its run", () => {
    const naming = (runId, tag = "v0.2.120") => ({
      ...unpublished,
      [route.commit]: {
        commit: { committer: { date: tagDate }, message: versionCommitMessage(tag, runId) },
        parents: [{ sha: "b".repeat(40) }],
      },
    });

    test("costs that one run's reads, whether it is followed or refused", () => {
      const followed = floor({ routes: naming("4242") });
      expect(followed).toMatchObject({ value: "0.2.120", lines: [] });
      expect(followed.reads).toEqual([
        route.tags, route.tag, route.manifest, route.commit,
        artifacts(4242), "selection 4242", route.run, route.workflow, route.admin, route.jobs,
      ]);
      // Another run's record names the tag, but this commit isn't that run's.
      const refused = floor({
        routes: naming("4100"),
        selections: { 4100: record({ runId: "4100", tag: "v0.2.119" }), 4242: record() },
      });
      expect(refused).toMatchObject({ value: null, lines: [`not following the newest release tag v0.2.120: ${noRun}`] });
      expect(refused.reads).toEqual([
        route.tags, route.tag, route.manifest, route.commit, artifacts(4100), "selection 4100",
      ]);
    });

    test("is not followed on its commit's word alone", () => {
      expect(floor({ routes: { ...naming("4242"), [route.jobs]: { jobs: [] } } }).lines).toEqual([
        "not following the newest release tag v0.2.120: its run did not finish its version step",
      ]);
    });

    test("counts whatever source its run built, also when that run failed after it", () => {
      // A draft of a branch between two Betas of main: its source is on no
      // history the floor could ask about, and its run failed in its build.
      const { value, lines, reads } = floor({
        routes: {
          ...naming("4242"),
          [route.run]: run({ conclusion: "failure" }),
          [route.jobs]: { jobs: [{ name: "version", conclusion: "success" }, { name: "build", conclusion: "failure" }] },
        },
        selections: { 4242: record({ sourceRef: "a-branch", verification: "beta" }) },
      });
      expect({ value, lines }).toEqual({ value: "0.2.120", lines: [] });
      // The one history read is that of the run's workflow.
      expect(reads.filter((path) => path.includes("/compare/"))).toEqual([route.workflow]);
    });

    test("needs a run to name", () => {
      expect(versionCommitMessage("v0.2.120", "4242")).toBe("release: v0.2.120\n\nRelease-Run: 4242\n");
      expect(() => versionCommitMessage("v0.2.120", undefined)).toThrow("release_run_id_invalid");
    });
  });
});
