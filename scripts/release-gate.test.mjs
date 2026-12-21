import { existsSync, readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import { parse } from "yaml";
import { moduleImportClosure } from "./lib/module-import-closure.mjs";
import {
  ciEvidenceGaps,
  exactCiEvidenceRuns,
  exactSuccessfulCiRuns,
  isReleaseTooling,
  normalizeFullCommitSha,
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

  test("names exactly the public workflow's required result, frontend and script jobs", () => {
    const { jobs } = parse(readFileSync(".github/workflows/public-repository.yml", "utf8"));
    const ids = (matches) =>
      Object.entries(jobs)
        .filter(([, job]) => matches(job.name))
        .map(([id]) => id)
        .sort();
    expect(ids((name) => name === RELEASE_CI_REQUIRED_JOB)).toEqual(["public-repository"]);
    expect(RELEASE_CI_EVIDENCE_JOB_PREFIXES.map((prefix) => ids((name) => name.startsWith(prefix)))).toEqual([
      ["frontend", "frontend-types"],
      ["scripts-grouped", "scripts-vitest"],
    ]);
  });
});

describe("release tooling: what a Beta's workflow commit runs (#2866)", () => {
  test("is every workflow, every script but tests, Cargo's configuration, the pins and what the launch check reads", () => {
    for (const path of [
      ".github/workflows/release.yml",
      ".github/workflows/linux-desktop-build.yml",
      "scripts/release-public.mjs",
      "scripts/lib/release-gate.mjs",
      "scripts/manage-hosted-signing-keychain.sh",
      "scripts/qa/macos-release-launch-check.sh",
      "package.json",
      "pnpm-lock.yaml",
      ".node-version",
      "rust-toolchain.toml",
      ".cargo/config.toml",
      "Cargo.toml",
      "src-tauri/macos-release.entitlements",
      "src-tauri/tauri.beta.conf.json",
      "cli/lib/older-readers.mjs",
    ]) {
      expect(isReleaseTooling(path), path).toBe(true);
    }
    for (const path of [
      "scripts/release-public.test.mjs",
      "scripts/lib/release-gate.test.ts",
      "src/App.tsx",
      "crates/dure-app/src/lib.rs",
      "hmux/Cargo.toml",
      "cli/lib/accounts-command.mjs",
      "docs/release.md",
      "src-tauri/tauri.conf.json",
      "hmux/.cargo/config.toml",
    ]) {
      expect(isReleaseTooling(path), path).toBe(false);
    }
  });

  // The scripts release.yml and the workflows it calls name, with those their
  // shell scripts name, and everything those load: whatever lies outside
  // scripts/ must be on the list, or a change to it would run unchecked.
  test("names every file the release workflows' scripts load from outside scripts/", () => {
    const named = (text) => [...text.matchAll(/scripts\/[\w./-]+\.(?:mjs|cjs|js|sh)\b/g)].map(([path]) => path);
    const workflows = new Set();
    const scripts = new Set();
    const pending = [".github/workflows/release.yml"];
    while (pending.length > 0) {
      const file = pending.pop();
      const text = readFileSync(file, "utf8");
      if (file.startsWith(".github/")) {
        workflows.add(file);
        for (const [, called] of text.matchAll(/uses: \.\/(\.github\/workflows\/[\w.-]+\.ya?ml)/g)) {
          if (!workflows.has(called)) pending.push(called);
        }
      }
      for (const path of named(text)) {
        if (scripts.has(path)) continue;
        scripts.add(path);
        // A workflow may name a shell script only when it is there.
        if (path.endsWith(".sh") && existsSync(path)) pending.push(path);
      }
    }
    const modules = [...scripts].filter((path) => !path.endsWith(".sh"));
    const { importers, missing } = moduleImportClosure(process.cwd(), modules);
    expect(missing).toEqual([]);
    expect(workflows.size).toBeGreaterThan(1);
    expect([...importers.keys()]).toContain("scripts/lib/release-gate.mjs");
    expect([...importers.keys()].filter((path) => !isReleaseTooling(path))).toEqual([]);
  });
});
