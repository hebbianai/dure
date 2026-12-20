import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import { parse } from "yaml";
import {
  betaRangeGaps,
  ciEvidenceGaps,
  exactCiEvidenceRuns,
  exactSuccessfulCiRuns,
  normalizeFullCommitSha,
  queueCheckGaps,
  queueCheckRuns,
  RELEASE_CI_EVIDENCE_JOB_PREFIXES,
  RELEASE_CI_REQUIRED_JOB,
} from "./lib/release-gate.mjs";

const BASE = "a".repeat(40);
const OTHER = "b".repeat(40);

describe("release exact-base gate", () => {
  test("accepts only full immutable commit identities", () => {
    expect(normalizeFullCommitSha(BASE.toUpperCase())).toBe(BASE);
    expect(() => normalizeFullCommitSha("main")).toThrow(/full 40-character/);
    expect(() => normalizeFullCommitSha(BASE.slice(0, 12))).toThrow(/full 40-character/);
    expect(() => normalizeFullCommitSha(` ${BASE}`)).toThrow(/full 40-character/);
  });

  test("accepts only a successful completed run for the exact SHA", () => {
    const green = {
      databaseId: 7,
      headSha: BASE,
      event: "push",
      headBranch: "main",
      status: "completed",
      conclusion: "success",
      url: "https://example.test/run/7",
    };
    expect(
      exactSuccessfulCiRuns(BASE, [
        { ...green, headSha: OTHER },
        { ...green, status: "in_progress", conclusion: "" },
        green,
      ]),
    ).toEqual([green]);
  });

  test("does not substitute a green descendant for a missing or non-green exact run", () => {
    const runs = [
      { headSha: OTHER, event: "push", headBranch: "main", status: "completed", conclusion: "success" },
      { headSha: BASE, event: "push", headBranch: "main", status: "completed", conclusion: "cancelled" },
    ];
    expect(exactSuccessfulCiRuns(BASE, runs)).toEqual([]);
    expect(exactSuccessfulCiRuns(BASE, [])).toEqual([]);
  });

  test("keeps every successful exact run as a candidate for job evidence", () => {
    const run = (databaseId, overrides = {}) => ({
      databaseId,
      headSha: BASE,
      event: "push",
      headBranch: "main",
      status: "completed",
      conclusion: "success",
      ...overrides,
    });
    const runs = [run(1), run(2, { headSha: OTHER }), run(3, { conclusion: "failure" }), run(4)];
    expect(exactSuccessfulCiRuns(BASE, runs).map(({ databaseId }) => databaseId)).toEqual([1, 4]);
  });

  test("never takes a pull request run at the exact SHA as evidence", () => {
    // A pull request run checked a merge commit, planned from the PR base.
    const run = (databaseId, event, headBranch) => ({
      databaseId,
      headSha: BASE,
      event,
      headBranch,
      status: "completed",
      conclusion: "success",
    });
    const pullRequest = run(1, "pull_request", "feature");
    expect(exactSuccessfulCiRuns(BASE, [pullRequest])).toEqual([]);
    expect(exactSuccessfulCiRuns(BASE, [run(2, "pull_request", "main")])).toEqual([]);
    expect(exactSuccessfulCiRuns(BASE, [{ ...pullRequest, event: undefined }])).toEqual([]);
    // A push to main, a dispatch on main and the release's exact-tag dispatch are evidence.
    const evidence = [run(3, "push", "main"), run(4, "workflow_dispatch", "main"), run(5, "workflow_dispatch", "v0.2.73")];
    expect(exactSuccessfulCiRuns(BASE, [pullRequest, ...evidence])).toEqual(evidence);
  });

  test("adds the merge queue's runs only beside a push or dispatch run of the commit", () => {
    const run = (databaseId, overrides = {}) => ({
      databaseId,
      headSha: BASE,
      event: "merge_group",
      headBranch: `gh-readonly-queue/main/pr-1574-${OTHER}`,
      status: "completed",
      conclusion: "success",
      ...overrides,
    });
    const runs = [
      run(1),
      run(2, { headSha: OTHER }),
      run(3, { conclusion: "failure" }),
      run(4, { status: "in_progress", conclusion: "" }),
      run(5, { headBranch: `gh-readonly-queue/release/pr-1574-${OTHER}` }),
      run(6, { headBranch: `gh-readonly-queue/main/pr-1574-${OTHER.slice(0, 12)}` }),
      run(7, { event: "pull_request" }),
      run(8, { event: "push", headBranch: "main" }),
    ];
    expect(exactSuccessfulCiRuns(BASE, runs)).toEqual([runs[7]]);
    expect(exactCiEvidenceRuns(BASE, runs)).toEqual([runs[7], runs[0]]);
    // Each queue run checked only its own change, so alone it proves nothing.
    expect(exactCiEvidenceRuns(BASE, runs.slice(0, 7))).toEqual([]);
    // A Beta takes it as the check of that change (#2866).
    expect(queueCheckRuns(BASE, runs)).toEqual([runs[0]]);
    expect(queueCheckRuns(BASE, runs.slice(1, 7))).toEqual([]);
  });
});

describe("release CI job evidence", () => {
  // A full public run: the frontend and script suites are matrix jobs.
  const names = [
    "Select public checks",
    "Documentation checks",
    "Frontend checks (shard 1)",
    "Frontend checks (shard 2)",
    "Frontend checks (shard 3)",
    "Script checks (vitest)",
    "Script checks (frontend authority)",
    "Script checks (launch and processes)",
    "Script checks (deadlines)",
    "Mobile web checks",
    "Shared protocol (ubuntu-24.04)",
    "Hmux checks",
    "App core checks",
    "Desktop checks",
    "Relay checks",
    "Public repository checks",
  ];
  const codeJobs = names.filter((name) => /^(?:Frontend|Script) checks/.test(name));
  const listing = (conclusions = {}, jobNames = names) => {
    const jobs = jobNames.map((name) => ({
      name,
      status: "completed",
      conclusion: Object.hasOwn(conclusions, name) ? conclusions[name] : "success",
    }));
    return { total_count: jobs.length, jobs };
  };

  test("accepts a run whose required result and every code suite job succeeded", () => {
    expect(ciEvidenceGaps(listing())).toEqual([]);
    // Mobile web and the Rust workspace jobs are not release evidence on their own.
    expect(
      ciEvidenceGaps(
        listing({
          "Mobile web checks": "skipped",
          "Hmux checks": "skipped",
          "App core checks": "skipped",
          "Desktop checks": "skipped",
          "Relay checks": "skipped",
        }),
      ),
    ).toEqual([]);
  });

  test("refuses a successful run whose plan skipped the code suites", () => {
    const skipped = Object.fromEntries(codeJobs.map((name) => [name, "skipped"]));
    expect(ciEvidenceGaps(listing(skipped))).toEqual(codeJobs.map((name) => `${name} skipped`));
    expect(ciEvidenceGaps(listing({ "Public repository checks": "skipped" }))).toEqual([
      "Public repository checks skipped",
    ]);
  });

  test("requires every shard and script job to succeed", () => {
    expect(ciEvidenceGaps(listing({ "Frontend checks (shard 2)": "skipped" }))).toEqual([
      "Frontend checks (shard 2) skipped",
    ]);
    expect(
      ciEvidenceGaps(listing({ "Script checks (deadlines)": "failure" })),
    ).toEqual(["Script checks (deadlines) failure"]);
    expect(ciEvidenceGaps(listing({ "Script checks (vitest)": null }))).toEqual([
      "Script checks (vitest) unfinished",
    ]);
  });

  test("refuses missing suites, a missing or duplicated result and incomplete listings", () => {
    const without = (prefix) => names.filter((name) => !name.startsWith(prefix));
    expect(ciEvidenceGaps(listing({}, without("Frontend checks")))).toEqual([
      "Frontend checks missing",
    ]);
    expect(ciEvidenceGaps(listing({}, without("Script checks")))).toEqual(["Script checks missing"]);
    expect(ciEvidenceGaps(listing({}, without("Public repository checks")))).toEqual([
      "Public repository checks missing",
    ]);
    expect(ciEvidenceGaps(listing({}, [...names, "Public repository checks"]))).toEqual([
      "Public repository checks ambiguous",
    ]);
    const complete = listing();
    for (const incomplete of [
      { ...complete, total_count: complete.jobs.length + 1 },
      { total_count: 0 },
      null,
    ]) {
      expect(ciEvidenceGaps(incomplete)).toEqual(["job listing incomplete"]);
    }
  });

  test("takes a queue run's required result as the check of its change, with or without code suites", () => {
    const skipped = Object.fromEntries(codeJobs.map((name) => [name, "skipped"]));
    expect(queueCheckGaps(listing())).toEqual([]);
    expect(queueCheckGaps(listing(skipped))).toEqual([]);
    expect(queueCheckGaps(listing({ "Public repository checks": "failure" }))).toEqual([
      "Public repository checks failure",
    ]);
    expect(queueCheckGaps(listing({}, names.filter((name) => name !== "Public repository checks")))).toEqual([
      "Public repository checks missing",
    ]);
    expect(queueCheckGaps({ total_count: 3, jobs: [] })).toEqual(["job listing incomplete"]);
  });

  test("names exactly the public workflow's required result, frontend and script jobs", () => {
    const { jobs } = parse(readFileSync(".github/workflows/public-repository.yml", "utf8"));
    const ids = (matches) =>
      Object.entries(jobs)
        .filter(([, job]) => matches(job.name))
        .map(([id]) => id)
        .sort();
    expect(ids((name) => name === RELEASE_CI_REQUIRED_JOB)).toEqual(["public-repository"]);
    expect(RELEASE_CI_EVIDENCE_JOB_PREFIXES.map((prefix) => ids((name) => name.startsWith(prefix)))).toEqual([
      ["frontend"],
      ["scripts-grouped", "scripts-vitest"],
    ]);
  });
});

describe("a Beta's commits since the version it follows (#2866)", () => {
  const [newest, middle, oldest] = ["c", "d", "e"].map((letter) => letter.repeat(40));
  const gaps = (full, queue) => {
    const read = [];
    const result = betaRangeGaps([newest, middle, oldest], {
      fullGaps: (sha) => (read.push(`full ${sha[0]}`), full.includes(sha) ? [] : ["no successful run"]),
      queueGaps: (sha) => (read.push(`queue ${sha[0]}`), queue.includes(sha) ? [] : ["no successful queue run"]),
    });
    return { result, read };
  };

  test("ships when the merge queue checked every change, whatever main's own runs say", () => {
    expect(gaps([], [newest, middle, oldest]).result).toEqual([]);
  });

  test("stops at a commit main's run found checked with every suite, below which nothing is read", () => {
    const { result, read } = gaps([middle], [newest]);
    expect(result).toEqual([]);
    expect(read).toEqual(["full c", "queue c", "full d"]);
  });

  test("names each change neither the queue nor a later full run checked", () => {
    expect(gaps([], [middle]).result).toEqual([
      `${"c".repeat(10)}: no successful queue run, no successful run`,
      `${"e".repeat(10)}: no successful queue run, no successful run`,
    ]);
    // A full run above it covers a change put on main outside the queue.
    expect(gaps([newest], []).result).toEqual([]);
  });
});
