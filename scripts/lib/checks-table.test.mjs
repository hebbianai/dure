import { describe, expect, it } from "vitest";
import {
  checksTable,
  checksTableProblems,
  pullRequestWorkflows,
  suiteMarkers,
  workflowJobs,
} from "./checks-table.mjs";

const suiteScripts = {
  frontend: "verify:push:frontend",
  shared: "verify:push:shared",
  desktop: "verify:push:desktop",
  compat: "verify:push:compat",
  phone: "verify:push:phone",
};
const packageScripts = {
  "verify:push:frontend": "pnpm lint && pnpm typecheck && node scripts/with-storage.mjs",
  lint: "biome check",
  typecheck: "tsc",
  "verify:push:shared": "cargo test --manifest-path shared/Cargo.toml",
  "verify:push:desktop": "pnpm typecheck && node scripts/with-storage.mjs cargo test --manifest-path src-tauri/Cargo.toml",
  "verify:push:compat": "pnpm compat:clippy",
  "compat:clippy": "cargo clippy --manifest-path hmux/Cargo.toml --target aarch64-apple-ios",
  "verify:push:phone": "corepack pnpm phone:test && node ./scripts/phone-check.mjs",
  "phone:test": "cargo test --locked --manifest-path phone/Cargo.toml",
};
const plan = {
  rustJobScopes: { runSharedChecks: ["shared"], runDesktopChecks: ["desktop", "compat"] },
  hostedMacosJobs: ["runSharedChecks", "runDesktopChecks"],
  partlyMacosJobs: ["runSharedChecks"],
  linuxLintedJobs: ["runDesktopChecks"],
};
const publicWorkflow = `name: Public repository
on:
  pull_request:
  merge_group:
jobs:
  plan:
    name: Select public checks
  documentation:
    name: Documentation checks
  frontend:
    name: Frontend checks (shard \${{ matrix.shard }})
    if: \${{ needs.plan.outputs.run_code_checks == 'true' }}
    steps:
      - run: pnpm lint
  linux-lints:
    name: "Rust lints on Linux"
    if: >-
      \${{ needs.plan.outputs.run_linux_lints == 'true' &&
      !cancelled() }}
  shared:
    name: Shared protocol (\${{ matrix.os }})
    if: \${{ needs.plan.outputs.run_shared_checks == 'true' }}
    steps:
      - run: pnpm verify:push:shared
  desktop:
    name: Desktop checks
    if: \${{ needs.plan.outputs.run_desktop_checks == 'true' }}
    steps:
      - run: pnpm verify:push:desktop
  advisories:
    name: Dependency advisories
    uses: ./.github/workflows/audit.yml
`;
const audit = `on:
  workflow_call:
jobs:
  audit:
    steps:
      - run: cargo audit --file phone/Cargo.lock
`;
const nightly = `on:
  schedule:
    - cron: "0 3 * * *"
jobs:
  phone:
    steps:
      - run: pnpm verify:push:phone
`;
const workflows = {
  ".github/workflows/public.yml": publicWorkflow,
  ".github/workflows/audit.yml": audit,
  ".github/workflows/nightly.yml": nightly,
};

const guide = (rows, after = "The desktop checks leave out `verify:push:compat`, which `pnpm gate:scope` may list.") => `## Checks

| Suites \`pnpm gate:scope\` lists | Job of the public checks | On your pull request | Say in the pull request |
| --- | --- | --- | --- |
${rows.join("\n")}

${after}

## Next
`;
const goodRows = [
  "| None | Documentation checks | Runs | That you previewed the Markdown |",
  "| `verify:push:frontend` | Frontend checks | Runs | The commands you ran |",
  "| `verify:push:shared` | Shared protocol | Runs on Linux and Windows; on macOS in the merge queue | The commands you ran |",
  "| `verify:push:desktop`, `verify:push:compat` | Desktop checks, Rust lints on Linux | The lints run; the desktop checks run in the merge queue | The commit |",
  "| `verify:push:phone` | None | Don't run | That you ran it |",
];
const FRONTEND = 1;
const SHARED = 2;
const DESKTOP = 3;
const PHONE = 4;

const problems = (overrides = {}) =>
  checksTableProblems({
    file: "GUIDE.md",
    markdown: guide(goodRows),
    suiteScripts,
    packageScripts,
    plan,
    publicWorkflow,
    workflows,
    ...overrides,
  });
const withRows = (changes) => guide(goodRows.map((line, at) => changes[at] ?? line));
const withPublicStep = (command) => ({
  ...workflows,
  ".github/workflows/public.yml": publicWorkflow.replace(
    "      - run: pnpm verify:push:desktop",
    `      - run: pnpm verify:push:desktop\n      - run: ${command}`,
  ),
});

describe("checksTable", () => {
  it("reads each row's suites, jobs and where they run, and the suites named after it", () => {
    expect(checksTable(guide(goodRows.slice(PHONE)))).toEqual({
      rows: [{ suites: ["verify:push:phone"], jobs: [], where: "Don't run" }],
      leftOut: ["verify:push:compat"],
    });
    expect(checksTable(guide(goodRows)).rows[DESKTOP]).toEqual({
      suites: ["verify:push:desktop", "verify:push:compat"],
      jobs: ["Desktop checks", "Rust lints on Linux"],
      where: "The lints run; the desktop checks run in the merge queue",
    });
  });

  it("finds no table without its header", () => {
    expect(checksTable("| Suites | Job |\n| --- | --- |\n")).toBeNull();
  });
});

describe("workflowJobs", () => {
  it("names jobs without their matrix suffix, by the plan outputs their condition reads", () => {
    const { names, byOutput } = workflowJobs(publicWorkflow);
    expect([...names]).toEqual([
      "Select public checks",
      "Documentation checks",
      "Frontend checks",
      "Rust lints on Linux",
      "Shared protocol",
      "Desktop checks",
      "Dependency advisories",
    ]);
    expect(Object.fromEntries([...byOutput].map(([key, jobs]) => [key, [...jobs]]))).toEqual({
      runCodeChecks: ["Frontend checks"],
      runLinuxLints: ["Rust lints on Linux"],
      runSharedChecks: ["Shared protocol"],
      runDesktopChecks: ["Desktop checks"],
    });
  });
});

describe("pullRequestWorkflows", () => {
  it("takes the workflows pull requests and the merge queue run, with the reusable ones they call", () => {
    expect(pullRequestWorkflows(workflows)).toEqual([
      ".github/workflows/audit.yml",
      ".github/workflows/public.yml",
    ]);
  });

  it("reads `on:` inline, as a mapping at any indentation and as a sequence", () => {
    const runFor = (on) => pullRequestWorkflows({ "w.yml": `${on}\njobs:\n` });
    expect(runFor("on: [push, pull_request]")).toEqual(["w.yml"]);
    expect(runFor("on: {pull_request_target: {branches: [main]}}")).toEqual(["w.yml"]);
    expect(runFor("on: push # pull_request later")).toEqual([]);
    expect(runFor("on:\n    merge_group:\n    push:")).toEqual(["w.yml"]);
    expect(runFor("on:\n  - push\n  - pull_request")).toEqual(["w.yml"]);
    expect(runFor("on:\n- workflow_run")).toEqual(["w.yml"]);
    expect(runFor("on:\n  push:\n    branches:\n      - pull_request")).toEqual([]);
  });

  it("follows a quoted call of a reusable workflow", () => {
    expect(
      pullRequestWorkflows({
        "a.yml": 'on: pull_request\njobs:\n  b:\n    uses: "./.github/workflows/b.yml"\n',
        ".github/workflows/b.yml": "on: workflow_call\njobs:\n",
      }),
    ).toEqual([".github/workflows/b.yml", "a.yml"]);
  });
});

describe("suiteMarkers", () => {
  it("keeps the scripts, files and crates only that suite reaches", () => {
    expect(suiteMarkers(suiteScripts, packageScripts)).toEqual(
      new Map([
        ["frontend", { scripts: ["verify:push:frontend", "lint"], files: [], crates: [] }],
        ["shared", { scripts: ["verify:push:shared"], files: [], crates: ["shared"] }],
        ["desktop", { scripts: ["verify:push:desktop"], files: [], crates: ["src-tauri"] }],
        ["compat", { scripts: ["verify:push:compat", "compat:clippy"], files: [], crates: ["hmux"] }],
        [
          "phone",
          { scripts: ["verify:push:phone", "phone:test"], files: ["scripts/phone-check.mjs"], crates: ["phone"] },
        ],
      ]),
    );
  });
});

describe("checksTableProblems", () => {
  it("accepts a table that matches the plan and the workflows", () => {
    expect(problems()).toEqual([]);
  });

  it("names a guide without the table", () => {
    expect(problems({ markdown: "## Checks\n" })).toEqual([
      'GUIDE.md: found no checks table (its first column is "Suites `pnpm gate:scope` lists").',
    ]);
  });

  it("names a suite without a row, one in two rows and one gate:scope doesn't list", () => {
    expect(problems({ markdown: withRows({ [PHONE]: "| `verify:push:phones` | None | Don't run | x |" }) })).toEqual([
      "GUIDE.md: the checks table lists `verify:push:phone` in 0 rows instead of one.",
      "GUIDE.md: the checks table lists `verify:push:phones`, which is not a suite `pnpm gate:scope` lists.",
    ]);
    expect(
      problems({ markdown: withRows({ [FRONTEND]: "| `verify:push:frontend`, `verify:push:phone` | Frontend checks | Runs | x |" }) }),
    ).toEqual(["GUIDE.md: the checks table lists `verify:push:phone` in 2 rows instead of one."]);
  });

  it("names a job the public checks don't have", () => {
    expect(problems({ markdown: withRows({ 0: "| None | Docs checks | Runs | x |" }) })).toEqual([
      "GUIDE.md: the checks table names the job Docs checks, which the public checks don't have.",
    ]);
  });

  it("names each suite whose selected jobs differ from its row's, with the Linux lints", () => {
    expect(
      problems({
        markdown: withRows({
          [DESKTOP]: "| `verify:push:desktop`, `verify:push:compat` | Desktop checks | The desktop checks run in the merge queue | x |",
        }),
      }),
    ).toEqual([
      "GUIDE.md: the checks table gives `verify:push:desktop`, `verify:push:compat` the jobs Desktop checks, but they select Desktop checks, Rust lints on Linux.",
    ]);
    expect(problems({ markdown: withRows({ [FRONTEND]: "| `verify:push:frontend` | Desktop checks | Runs | x |" }) })).toEqual([
      "GUIDE.md: the checks table gives `verify:push:frontend` the jobs Desktop checks, but it selects only the jobs every code change runs: Frontend checks.",
    ]);
  });

  it("names a suite without a Rust job moved into another job's row", () => {
    expect(
      problems({
        markdown: withRows({
          [SHARED]: "| `verify:push:shared`, `verify:push:phone` | Shared protocol | Runs on Linux and Windows; on macOS in the merge queue | x |",
          [PHONE]: "",
        }).replace("\n\n\n", "\n\n"),
      }),
    ).toEqual([
      "GUIDE.md: the checks table gives `verify:push:phone` the jobs Shared protocol, but it selects only the jobs every code change runs: Frontend checks.",
    ]);
  });

  it("holds where a row says its jobs run to the merge queue and the platforms", () => {
    const where = (row, text) => problems({ markdown: withRows({ [row]: goodRows[row].replace(/\| [^|]+ \| ([^|]+) \|$/, `| ${text} | $1 |`) }) });
    expect(where(DESKTOP, "Runs")).toEqual([
      "GUIDE.md: the checks table doesn't say that the merge queue runs a job that `verify:push:desktop`, `verify:push:compat` select.",
    ]);
    expect(where(FRONTEND, "In the merge queue")).toEqual([
      "GUIDE.md: the checks table says that the merge queue runs a job that `verify:push:frontend` selects, but none of those jobs needs a hosted macOS runner.",
    ]);
    expect(where(SHARED, "Runs in the merge queue")).toEqual([
      "GUIDE.md: the checks table doesn't say that a job that `verify:push:shared` selects runs on Linux and Windows for the pull request.",
    ]);
    expect(where(DESKTOP, "Runs on Linux and Windows; on macOS in the merge queue")).toEqual([
      "GUIDE.md: the checks table says that a job that `verify:push:desktop`, `verify:push:compat` select runs on Linux and Windows for the pull request, but it runs only on macOS.",
    ]);
    expect(where(PHONE, "Runs")).toEqual([
      'GUIDE.md: the checks table gives `verify:push:phone` no job but doesn\'t say "Don\'t run".',
    ]);
    expect(where(FRONTEND, "Don't run")).toEqual([
      'GUIDE.md: the checks table gives `verify:push:frontend` the jobs Frontend checks but says "Don\'t run".',
    ]);
  });

  it("fails a suite without a job once the plan gives it one", () => {
    const withPhoneJob = publicWorkflow.replace(
      "  advisories:",
      [
        "  phone:",
        "    name: Phone checks",
        "    if: ${{ needs.plan.outputs.run_phone_checks == 'true' }}",
        "    steps:",
        "      - run: cargo check --manifest-path phone/Cargo.toml --target aarch64-apple-ios",
        "  advisories:",
      ].join("\n"),
    );
    expect(
      problems({
        plan: {
          ...plan,
          rustJobScopes: { ...plan.rustJobScopes, runPhoneChecks: ["phone"] },
          hostedMacosJobs: [...plan.hostedMacosJobs, "runPhoneChecks"],
        },
        publicWorkflow: withPhoneJob,
        workflows: { ...workflows, ".github/workflows/public.yml": withPhoneJob },
      }),
    ).toEqual([
      "GUIDE.md: the checks table gives `verify:push:phone` no job, but it selects Phone checks.",
      "GUIDE.md: the checks table doesn't say that the merge queue runs a job that `verify:push:phone` selects.",
      "GUIDE.md: the checks table says no job runs `verify:push:phone`, but .github/workflows/public.yml, which runs for pull requests, names phone.",
    ]);
  });

  it("names a plan output that no job of the public checks reads", () => {
    expect(problems({ plan: { ...plan, rustJobScopes: { ...plan.rustJobScopes, runPhoneChecks: ["phone"] } } })).toEqual([
      "GUIDE.md: no job of the public checks runs on the plan's runPhoneChecks.",
    ]);
  });

  it("fails a suite without a job once a workflow that pull requests run names its crate, scripts or files", () => {
    const ownWorkflow = [
      "on:",
      "  pull_request:",
      '    paths: ["phone/**"]',
      "jobs:",
      "  ios:",
      "    steps:",
      "      - working-directory: ./phone",
      "        run: cargo check --target aarch64-apple-ios",
    ].join("\n");
    const claim = "GUIDE.md: the checks table says no job runs `verify:push:phone`, but";
    expect(problems({ workflows: { ...workflows, ".github/workflows/ios.yml": ownWorkflow } })).toEqual([
      `${claim} .github/workflows/ios.yml, which runs for pull requests, names phone.`,
    ]);
    const calledAudit = audit.replace("cargo audit --file phone/Cargo.lock", "pnpm phone:test");
    expect(problems({ workflows: { ...workflows, ".github/workflows/audit.yml": calledAudit } })).toEqual([
      `${claim} .github/workflows/audit.yml, which runs for pull requests, names phone:test.`,
    ]);
    expect(problems({ workflows: withPublicStep('cargo check --manifest-path "${{ github.workspace }}/phone/Cargo.toml"') })).toEqual([
      `${claim} .github/workflows/public.yml, which runs for pull requests, names phone.`,
    ]);
    expect(problems({ workflows: withPublicStep("node scripts/phone-check.mjs") })).toEqual([
      `${claim} .github/workflows/public.yml, which runs for pull requests, names scripts/phone-check.mjs.`,
    ]);
  });

  it("follows the package scripts and script files a workflow runs to the suite's crates", () => {
    const claim = "GUIDE.md: the checks table says no job runs `verify:push:phone`, but .github/workflows/public.yml, which runs for pull requests,";
    expect(
      problems({
        workflows: withPublicStep("pnpm phone:ios"),
        packageScripts: { ...packageScripts, "phone:ios": "cargo check --manifest-path phone/Cargo.toml --target aarch64-apple-ios" },
      }),
    ).toEqual([`${claim} runs \`pnpm phone:ios\`, which names phone.`]);
    const readFile = (path) =>
      ({ "scripts/ci-phone.sh": "cd phone && cargo check\n", "scripts/phone.test.mjs": "cd phone\n" })[path] ?? null;
    expect(problems({ workflows: withPublicStep("sh scripts/ci-phone.sh"), readFile })).toEqual([
      `${claim} runs scripts/ci-phone.sh, which names phone.`,
    ]);
    expect(problems({ workflows: withPublicStep("pnpm exec vitest run scripts/phone.test.mjs"), readFile })).toEqual([]);
  });

  it("counts only whole names: another script, another crate or the crate's lockfile is no sign", () => {
    expect(
      problems({
        workflows: withPublicStep("pnpm verify:push:phone-web phone:web && ls other/phone phone-app phone.md phone/Cargo.lock"),
        packageScripts: { ...packageScripts, "verify:push:phone-web": "vite build" },
      }),
    ).toEqual([]);
  });

  it("checks the suites the paragraph after the table says the jobs leave out", () => {
    expect(problems({ workflows: withPublicStep("pnpm compat:clippy") })).toEqual([
      "GUIDE.md: the paragraph after the checks table says the jobs leave out `verify:push:compat`, but .github/workflows/public.yml, which runs for pull requests, names compat:clippy.",
    ]);
    expect(problems({ markdown: guide(goodRows, "The jobs leave out `verify:push:compats`.") })).toEqual([
      "GUIDE.md: the paragraph after the checks table names `verify:push:compats`, which is not a suite `pnpm gate:scope` lists.",
    ]);
  });

  it("says when it can't tell whether a workflow runs a suite without a job", () => {
    const { "verify:push:phone": _, ...withoutPhone } = packageScripts;
    expect(problems({ packageScripts: withoutPhone })).toEqual([
      "GUIDE.md: the checks table says no job runs `verify:push:phone`, but no package script, file or crate is that suite's alone, so the check can't tell.",
    ]);
  });
});
