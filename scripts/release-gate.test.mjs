import { existsSync, readFileSync, statSync } from "node:fs";
import { posix } from "node:path";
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
  RELEASE_TOOLING_PINS,
  RELEASE_TOOLING_WORKFLOW_FILES,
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
  test("matches the release workflows, their scripts and helpers, Cargo's configuration, and the root pins — not unrelated QA/dev scripts or workflows", () => {
    for (const path of [
      ".github/workflows/release.yml",
      ".github/workflows/linux-desktop-build.yml",
      ".github/workflows/release-launch-check.yml",
      ".github/workflows/hosted-macos-turn.yml",
      "scripts/release-public.mjs",
      "scripts/lib/release-gate.mjs",
      "scripts/manage-hosted-signing-keychain.sh",
      "scripts/qa/macos-release-launch-check.sh",
      "scripts/qa/macos-release-session-check.mjs",
      "scripts/qa/macos-package-smoke.sh",
      "scripts/qa/macos-process-windows.swift",
      "scripts/qa/linux-package-smoke.sh",
      "scripts/qa/fake-provider/claude",
      "scripts/qa/fake-provider/dure-qa-fake-provider-common.sh",
      "scripts/native/keychain-access-probe.c",
      "scripts/native/keychain-access-probe.m",
      "scripts/lib/release-cargo-workspaces.json",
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
      "scripts/fixtures/public-release-cli.mjs",
      "scripts/qa/fixtures/claude-background-work.json",
      "scripts/qa/work-versions.fixture.tsx",
      "scripts/qa/work-versions.fixture.html",
      "scripts/architecture-fitness-baseline.json",
      "scripts/qa/lib/ui-capture-plan.mjs",
      "scripts/qa/chat-turn-failure-client.mjs",
      "scripts/lib/architecture-fitness.mjs",
      "scripts/check-architecture-fitness.mjs",
      "scripts/new-control-plane-test.mjs",
      "scripts/full-verification-cache.mjs",
      ".github/workflows/full-verification-of-main.yml",
      ".github/workflows/claude-code-dialogs.yml",
      ".github/workflows/windows-desktop.yml",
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

  // Exact bidirectional parity: every file the release workflows execute or
  // import must be listed (fail closed), and no stale or unrelated files may
  // remain in RELEASE_TOOLING_WORKFLOW_FILES.
  test("matches the exact release workflow call graph, scripts, helpers, and transitive imports", () => {
    const { workflows, scripts, modules, missing } = releaseWorkflowFiles();
    expect(missing).toEqual([]);
    expect(workflows.size).toBeGreaterThan(1);
    expect(scripts).toContain("scripts/qa/macos-package-smoke.sh");
    expect(scripts).toContain("scripts/qa/macos-process-windows.swift");
    expect([...modules.keys()]).toContain("scripts/lib/release-gate.mjs");
    expect([...modules.keys()]).toContain("scripts/native/keychain-access-probe.c");
    expect([...modules.keys()]).toContain("scripts/native/keychain-access-probe.m");

    const actual = [...new Set([...workflows, ...scripts, ...modules.keys()])].sort();
    const listed = [...RELEASE_TOOLING_WORKFLOW_FILES];
    expect(new Set(listed).size).toBe(listed.length);
    expect(listed).toEqual([...listed].sort());
    expect(actual.filter((path) => !isReleaseTooling(path))).toEqual([]);
    expect(listed).toEqual(actual);

    expect(new Set(RELEASE_TOOLING_PINS).size).toBe(RELEASE_TOOLING_PINS.length);
    expect([...RELEASE_TOOLING_PINS]).toEqual([...RELEASE_TOOLING_PINS].sort());
    for (const requiredPin of [
      ".node-version",
      "package.json",
      "pnpm-lock.yaml",
      "rust-toolchain.toml",
      "src-tauri/macos-release.entitlements",
      "src-tauri/tauri.beta.conf.json",
    ]) {
      expect(existsSync(requiredPin), requiredPin).toBe(true);
      expect(RELEASE_TOOLING_PINS).toContain(requiredPin);
    }
  });
});

/**
 * The release workflows (release.yml and those it calls), the files they name
 * under scripts/, with those their shell scripts name or load from their own
 * folder, and the modules all of them import.
 */
let walked;
function releaseWorkflowFiles() {
  walked ??= walkReleaseWorkflows();
  return walked;
}

function walkReleaseWorkflows() {
  const isFile = (path) => existsSync(path) && statSync(path).isFile();
  // Scripts by their extension, there or not, and any other file that is there.
  const named = (text) => [
    ...[...text.matchAll(/scripts\/[\w./-]+\.(?:mjs|cjs|js|sh)\b/g)].map(([path]) => path),
    ...[...text.matchAll(/scripts\/[\w./-]+[\w-]/g)].map(([path]) => path).filter(isFile),
  ];
  const nearby = (file, text) =>
    [...text.matchAll(/\$\{?[A-Za-z_]\w*\}?\/([\w./-]+[\w-])/g)].map(([, relative]) =>
      posix.normalize(posix.join(posix.dirname(file), relative)),
    );
  const isShell = (path) =>
    isFile(path) && (path.endsWith(".sh") || /^#!.*\b(?:ba|z)?sh\b/.test(readFileSync(path, "utf8").split("\n", 1)[0]));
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
    for (const path of [...named(text), ...(isShell(file) ? nearby(file, text).filter(isFile) : [])]) {
      if (scripts.has(path)) continue;
      scripts.add(path);
      // A workflow may name a shell script only when it is there.
      if (isShell(path)) pending.push(path);
    }
  }
  const { importers, missing } = moduleImportClosure(
    process.cwd(),
    [...scripts].filter((path) => /\.[cm]?js$/.test(path)),
  );
  return { workflows, scripts, modules: importers, missing };
}
