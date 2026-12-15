import { describe, expect, it } from "vitest";
import {
  checksTable,
  checksTableProblems,
  startedWorkflows,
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

// The public workflow is read from `workflows` too, as check-contributor-docs passes it.
const problems = (overrides = {}) =>
  checksTableProblems({
    file: "GUIDE.md",
    markdown: guide(goodRows),
    suiteScripts,
    packageScripts,
    plan,
    workflows,
    ...overrides,
    publicWorkflow: overrides.publicWorkflow ?? (overrides.workflows ?? workflows)[".github/workflows/public.yml"],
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

  it("reads past a comment at the start of a line, and names a job without `name:` by its ID", () => {
    const yaml = "on: pull_request\njobs:\n# The phone has no job yet.\n  first:\n    name: First\n\n  second:\n    steps: []\n";
    expect([...workflowJobs(yaml).names]).toEqual(["First", "second"]);
  });
});

describe("startedWorkflows", () => {
  it("takes the workflows that pull requests and the merge queue start", () => {
    expect(startedWorkflows(workflows)).toEqual([".github/workflows/public.yml"]);
  });

  it("reads `on:` inline, as a mapping at any indentation and as a sequence", () => {
    const runFor = (on) => startedWorkflows({ "w.yml": `${on}\njobs:\n` });
    expect(runFor("on: [push, pull_request]")).toEqual(["w.yml"]);
    expect(runFor("on: {pull_request_target: {branches: [main]}}")).toEqual(["w.yml"]);
    expect(runFor("on: push # pull_request later")).toEqual([]);
    expect(runFor("on:\n    merge_group:\n    push:")).toEqual(["w.yml"]);
    expect(runFor("on:\n  - push\n  - pull_request")).toEqual(["w.yml"]);
    expect(runFor("on:\n- workflow_run")).toEqual(["w.yml"]);
    expect(runFor("on:\n  push:\n    branches:\n      - pull_request")).toEqual([]);
  });
});

describe("suiteMarkers", () => {
  const byName = new Map(Object.entries(suiteScripts).map(([scope, script]) => [script, scope]));
  const ios = { manifest: "hmux/Cargo.toml", toolchain: null, target: "aarch64-apple-ios", packages: [] };

  it("keeps the scripts, files, crates and cargo commands for a toolchain or a target only that suite reaches", () => {
    expect(suiteMarkers(byName, packageScripts)).toEqual(
      new Map([
        ["verify:push:frontend", { scripts: ["verify:push:frontend", "lint"], files: [], crates: [], commands: [] }],
        ["verify:push:shared", { scripts: ["verify:push:shared"], files: [], crates: ["shared"], commands: [] }],
        ["verify:push:desktop", { scripts: ["verify:push:desktop"], files: [], crates: ["src-tauri"], commands: [] }],
        [
          "verify:push:compat",
          { scripts: ["verify:push:compat", "compat:clippy"], files: [], crates: ["hmux"], commands: [ios] },
        ],
        [
          "verify:push:phone",
          {
            scripts: ["verify:push:phone", "phone:test"],
            files: ["scripts/phone-check.mjs"],
            crates: ["phone"],
            commands: [],
          },
        ],
      ]),
    );
  });

  it("shares what a script of the same scope reaches, and drops a cargo command another scope runs", () => {
    const markers = suiteMarkers(new Map([...byName, ["verify:push:frontend:all", "frontend"]]), {
      ...packageScripts,
      "verify:push:frontend:all": "pnpm lint && pnpm build",
      "verify:push:desktop": `${packageScripts["verify:push:desktop"]} && cargo clippy --manifest-path hmux/Cargo.toml --target aarch64-apple-ios`,
    });
    expect(markers.get("verify:push:frontend:all").scripts).toEqual(["verify:push:frontend:all", "lint"]);
    expect(markers.get("verify:push:compat").commands).toEqual([]);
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
    ).toEqual([
      "GUIDE.md: the checks table lists `verify:push:phone` in 2 rows instead of one.",
      "GUIDE.md: the checks table gives `verify:push:phone` the jobs Frontend checks, but none of them builds phone.",
    ]);
  });

  it("names a job that no workflow pull requests run has", () => {
    expect(problems({ markdown: withRows({ 0: "| None | Docs checks | Runs | x |" }) })).toEqual([
      "GUIDE.md: the checks table names the job Docs checks, which no workflow that pull requests run has.",
    ]);
  });

  it("gives a change without suites only jobs the plan doesn't select", () => {
    expect(problems({ markdown: withRows({ 0: "| None | Documentation checks, Frontend checks | Runs | x |" }) })).toEqual([
      "GUIDE.md: the checks table gives a change without suites the job Frontend checks, which runs only on the plan's runCodeChecks.",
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
      "GUIDE.md: the checks table gives `verify:push:frontend` the jobs Desktop checks, but Desktop checks doesn't run it.",
      "GUIDE.md: the checks table doesn't say that the merge queue runs a job that `verify:push:frontend` selects.",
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
      "GUIDE.md: the checks table gives `verify:push:phone` the jobs Shared protocol, but Shared protocol doesn't run it.",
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
    expect(where(DESKTOP, "Runs, and again in the merge queue")).toEqual([
      "GUIDE.md: the checks table says that the pull request runs the jobs that `verify:push:desktop`, `verify:push:compat` select, but Desktop checks runs only in the merge queue.",
    ]);
    expect(where(FRONTEND, "Runs on Linux and Windows")).toEqual([
      "GUIDE.md: the checks table says that a job that `verify:push:frontend` selects runs on Linux and Windows for the pull request, but none of those jobs leaves a macOS part to the merge queue.",
    ]);
    expect(where(FRONTEND, "On every push")).toEqual([
      "GUIDE.md: the checks table doesn't say that the pull request runs the jobs that `verify:push:frontend` selects.",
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
      "GUIDE.md: the checks table says no job runs `verify:push:phone`, but .github/workflows/public.yml, which runs for pull requests, names phone.",
    ]);
  });

  it("takes a plan job's name with parentheses as GitHub shows it", () => {
    const withPhoneJob = publicWorkflow.replace(
      "  advisories:",
      "  phone:\n    name: Phone build (iOS)\n    if: ${{ needs.plan.outputs.run_phone_checks == 'true' }}\n    steps:\n      - run: cargo check --manifest-path phone/Cargo.toml\n  advisories:",
    );
    expect(
      problems({
        plan: { ...plan, rustJobScopes: { ...plan.rustJobScopes, runPhoneChecks: ["phone"] }, hostedMacosJobs: [...plan.hostedMacosJobs, "runPhoneChecks"] },
        workflows: { ...workflows, ".github/workflows/public.yml": withPhoneJob },
        markdown: withRows({ [PHONE]: "| `verify:push:phone` | Phone build (iOS) | The phone build runs in the merge queue | x |" }),
      }),
    ).toEqual([]);
  });

  it("takes the platforms of a partly macOS job from its matrix", () => {
    const withPhoneJob = publicWorkflow.replace(
      "  advisories:",
      [
        "  phone:",
        "    name: Phone Rust checks (${{ matrix.os }})",
        "    if: ${{ needs.plan.outputs.run_phone_checks == 'true' }}",
        "    strategy:",
        "      matrix:",
        "        os: [ubuntu-24.04, macos-15]",
        "        exclude:",
        "          - os: ${{ needs.plan.outputs.run_macos_turn == 'true' && 'none' || 'macos-15' }}",
        "    steps:",
        "      - run: pnpm verify:push:phone",
        "  advisories:",
      ].join("\n"),
    );
    const phonePlan = {
      ...plan,
      rustJobScopes: { ...plan.rustJobScopes, runPhoneChecks: ["phone"] },
      hostedMacosJobs: [...plan.hostedMacosJobs, "runPhoneChecks"],
      partlyMacosJobs: [...plan.partlyMacosJobs, "runPhoneChecks"],
    };
    const phoneRow = (where) =>
      problems({
        plan: phonePlan,
        workflows: { ...workflows, ".github/workflows/public.yml": withPhoneJob },
        markdown: withRows({ [PHONE]: `| \`verify:push:phone\` | Phone Rust checks | ${where} | x |` }),
      });
    expect(phoneRow("Runs on Linux; on macOS in the merge queue")).toEqual([]);
    expect(phoneRow("Runs on Linux and Windows; on macOS in the merge queue")).toEqual([
      "GUIDE.md: the checks table says that a job that `verify:push:phone` selects runs on Windows for the pull request, but none of those jobs does.",
    ]);
    expect(phoneRow("Runs; on macOS in the merge queue")).toEqual([
      "GUIDE.md: the checks table doesn't say that a job that `verify:push:phone` selects runs on Linux for the pull request.",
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
      `${claim} .github/workflows/public.yml, which runs for pull requests, runs .github/workflows/audit.yml, which names phone:test.`,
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
    ).toEqual([
      `${claim} runs \`pnpm phone:ios\`, which names phone.`,
    ]);
    const readFile = (path) =>
      ({ "scripts/ci-phone.sh": "cd phone && cargo check\n", "scripts/phone.test.mjs": "cd phone\n" })[path] ?? null;
    expect(problems({ workflows: withPublicStep("sh scripts/ci-phone.sh"), readFile })).toEqual([
      `${claim} runs scripts/ci-phone.sh, which names phone.`,
    ]);
    expect(problems({ workflows: withPublicStep("pnpm exec vitest run scripts/phone.test.mjs"), readFile })).toEqual([]);
  });

  it("follows a shell script's commands, and counts a JavaScript file only as run", () => {
    const claim = "GUIDE.md: the checks table says no job runs `verify:push:phone`, but .github/workflows/public.yml, which runs for pull requests,";
    const files = {
      "scripts/ci-phone.sh": "set -eu\ncorepack pnpm verify:push:phone\n",
      "scripts/ci-ios.sh": "corepack pnpm phone:ios\n",
      "scripts/proof.mjs": 'console.error("Run pnpm phone:ios or pnpm verify:push:phone to build one.");\n',
    };
    const readFile = (path) => files[path] ?? null;
    const phoneIos = { ...packageScripts, "phone:ios": "cargo check --manifest-path phone/Cargo.toml --target aarch64-apple-ios" };
    expect(problems({ workflows: withPublicStep("sh scripts/ci-phone.sh"), readFile })).toEqual([
      `${claim} runs scripts/ci-phone.sh, which names verify:push:phone.`,
    ]);
    expect(problems({ workflows: withPublicStep("sh ./scripts/ci-ios.sh"), readFile, packageScripts: phoneIos })).toEqual([
      `${claim} runs scripts/ci-ios.sh, which runs \`pnpm phone:ios\`, which names phone.`,
    ]);
    expect(problems({ workflows: withPublicStep("node scripts/proof.mjs"), readFile, packageScripts: phoneIos })).toEqual([]);
    expect(
      problems({ workflows: withPublicStep("sh scripts/lints.sh"), readFile: (path) => (path === "scripts/lints.sh" ? "pnpm compat:clippy\n" : null) }),
    ).toEqual([
      "GUIDE.md: the paragraph after the checks table says the jobs leave out `verify:push:compat`, but .github/workflows/public.yml, which runs for pull requests, runs scripts/lints.sh, which names compat:clippy.",
    ]);
  });

  it("finds a suite's cargo command copied into a workflow when its crate is shared", () => {
    const sharedHmux = {
      ...packageScripts,
      "verify:push:desktop": `${packageScripts["verify:push:desktop"]} && cargo test --manifest-path hmux/Cargo.toml`,
    };
    const paragraph = "GUIDE.md: the paragraph after the checks table says the jobs leave out `verify:push:compat`, but .github/workflows/public.yml, which runs for pull requests,";
    expect(
      problems({ packageScripts: sharedHmux, workflows: withPublicStep("cargo clippy --locked --manifest-path ./hmux/Cargo.toml -p client --target aarch64-apple-ios") }),
    ).toEqual([`${paragraph} runs cargo on hmux/Cargo.toml for aarch64-apple-ios.`]);
    expect(
      problems({ packageScripts: sharedHmux, workflows: withPublicStep("cargo check --manifest-path phone/Cargo.toml --target aarch64-apple-ios && cargo test --manifest-path hmux/Cargo.toml") }),
    ).toEqual([
      "GUIDE.md: the checks table says no job runs `verify:push:phone`, but .github/workflows/public.yml, which runs for pull requests, names phone.",
    ]);
  });

  it("takes a truthful row for a job in a workflow of its own, and holds it to where that workflow runs", () => {
    const ownWorkflow = (on) => `on:\n  ${on}:\njobs:\n  ios:\n    name: Phone for iOS\n    steps:\n      - run: cargo check --manifest-path phone/Cargo.toml --target aarch64-apple-ios\n`;
    const phoneRow = (where) => withRows({ [PHONE]: `| \`verify:push:phone\` | Phone for iOS | ${where} | The commands you ran |` });
    expect(problems({ markdown: phoneRow("Runs"), workflows: { ...workflows, ".github/workflows/ios.yml": ownWorkflow("pull_request") } })).toEqual([]);
    expect(problems({ markdown: phoneRow("Runs"), workflows: { ...workflows, ".github/workflows/ios.yml": ownWorkflow("merge_group") } })).toEqual([
      "GUIDE.md: the checks table doesn't say that the merge queue runs a job that `verify:push:phone` selects.",
    ]);
    expect(problems({ markdown: phoneRow("Runs") })).toEqual([
      "GUIDE.md: the checks table names the job Phone for iOS, which no workflow that pull requests run has.",
    ]);
  });

  it("asks for a row for what gate:scope lists when a change selects every scope", () => {
    const everyScopeScripts = { frontend: "verify:push:frontend:all", phone: null };
    const all = { ...packageScripts, "verify:push:frontend:all": "pnpm lint && pnpm build" };
    expect(problems({ everyScopeScripts, packageScripts: all })).toEqual([
      "GUIDE.md: the checks table lists `verify:push:frontend:all` in 0 rows instead of one.",
    ]);
    const withAll = withRows({ [FRONTEND]: "| `verify:push:frontend`, `verify:push:frontend:all` | Frontend checks | Runs | x |" });
    expect(problems({ everyScopeScripts, packageScripts: all, markdown: withAll })).toEqual([]);
  });

  it("doesn't take a step's name for the script it names when it asks which jobs run a suite", () => {
    expect(problems({ workflows: withPublicStep("echo ok\n        name: Format and lint the desktop code") })).toEqual([]);
  });

  it("doesn't count a comment that names a crate", () => {
    expect(problems({ workflows: withPublicStep("echo ok # the phone/ crate has no job yet") })).toEqual([]);
    expect(problems({ workflows: withPublicStep("echo ok\n      # phone runs on the VM") })).toEqual([]);
  });

  it("doesn't count what echo or printf prints, a step's name or a path filter", () => {
    const readFile = (path) => (path === "scripts/note.sh" ? "printf 'Run pnpm phone:test on a Mac\\n' >&2\n" : null);
    expect(problems({ workflows: withPublicStep('echo "::notice::Also run pnpm verify:push:phone (phone/) on the VM"') })).toEqual([]);
    expect(problems({ workflows: withPublicStep("sh scripts/note.sh"), readFile })).toEqual([]);
    expect(problems({ workflows: withPublicStep("echo ok\n        name: Build phone/ for iOS") })).toEqual([]);
    const filtered = publicWorkflow.replace("  pull_request:\n", "  pull_request:\n    paths:\n      - phone/**\n      - scripts/phone-check.mjs\n");
    expect(problems({ workflows: { ...workflows, ".github/workflows/public.yml": filtered } })).toEqual([]);
  });

  it("reads a workflow's own env and defaults as part of each job", () => {
    const own = (header) =>
      `on:\n  pull_request:\n${header}jobs:\n  ios:\n    name: Phone for iOS\n    steps:\n      - run: cargo check --target aarch64-apple-ios\n`;
    const defaults = "defaults:\n  run:\n    working-directory: phone\n";
    const phoneRow = withRows({ [PHONE]: "| `verify:push:phone` | Phone for iOS | Runs | x |" });
    expect(problems({ workflows: { ...workflows, ".github/workflows/ios.yml": own(defaults) }, markdown: phoneRow })).toEqual([]);
    expect(problems({ workflows: { ...workflows, ".github/workflows/ios.yml": own("") }, markdown: phoneRow })).toEqual([
      "GUIDE.md: the checks table gives `verify:push:phone` the jobs Phone for iOS, but Phone for iOS doesn't run it.",
    ]);
  });

  it("keeps a row true when another job also runs its suite, and holds only the jobs it names", () => {
    expect(problems({ workflows: withPublicStep("pnpm lint") })).toEqual([]);
    expect(
      problems({ workflows: withPublicStep("pnpm lint"), markdown: withRows({ [FRONTEND]: "| `verify:push:frontend` | Frontend checks, Desktop checks | Runs | x |" }) }),
    ).toEqual([
      "GUIDE.md: the checks table doesn't say that the merge queue runs a job that `verify:push:frontend` selects.",
    ]);
  });

  it("counts a job that runs one of the suite's files, unread, and still asks for its crate", () => {
    const own = "on: pull_request\njobs:\n  ios:\n    name: Phone for iOS\n    steps:\n      - run: node scripts/phone-check.mjs\n";
    expect(
      problems({
        workflows: { ...workflows, ".github/workflows/ios.yml": own },
        markdown: withRows({ [PHONE]: "| `verify:push:phone` | Phone for iOS | Runs | x |" }),
      }),
    ).toEqual(["GUIDE.md: the checks table gives `verify:push:phone` the jobs Phone for iOS, but none of them builds phone."]);
  });

  it("asks for all the jobs every code change runs, not some of them", () => {
    const twoCodeJobs = publicWorkflow.replace(
      "  linux-lints:",
      "  scripts:\n    name: Script checks\n    if: ${{ needs.plan.outputs.run_code_checks == 'true' }}\n  linux-lints:",
    );
    expect(problems({ workflows: { ...workflows, ".github/workflows/public.yml": twoCodeJobs } })).toEqual([
      "GUIDE.md: the checks table gives `verify:push:frontend` the jobs Frontend checks, but it selects only the jobs every code change runs: Frontend checks, Script checks.",
    ]);
  });

  it("lets a job of a workflow that runs both for the pull request and in the queue say either", () => {
    const both = "on:\n  pull_request:\n  merge_group:\njobs:\n  ios:\n    name: Phone for iOS (arm64)\n    if: github.event_name == 'merge_group'\n    steps:\n      - run: cargo check --manifest-path phone/Cargo.toml\n";
    const ownWorkflows = { ...workflows, ".github/workflows/ios.yml": both };
    for (const [job, where] of [["Phone for iOS (arm64)", "In the merge queue"], ["Phone for iOS", "Runs"]]) {
      expect(problems({ workflows: ownWorkflows, markdown: withRows({ [PHONE]: `| \`verify:push:phone\` | ${job} | ${where} | x |` }) })).toEqual([]);
    }
  });

  it("matches a cargo command by its packages, its `rustup run` toolchain and its continued lines", () => {
    const sharedHmux = {
      ...packageScripts,
      "compat:clippy": "cargo +1.80.0 clippy --manifest-path hmux/Cargo.toml -p client --target aarch64-apple-ios",
      "verify:push:desktop": `${packageScripts["verify:push:desktop"]} && cargo test --manifest-path hmux/Cargo.toml`,
    };
    const paragraph = "GUIDE.md: the paragraph after the checks table says the jobs leave out `verify:push:compat`, but .github/workflows/public.yml, which runs for pull requests,";
    const copied = (command) => problems({ packageScripts: sharedHmux, workflows: withPublicStep(command) });
    expect(copied("cargo +1.80.0 clippy --manifest-path hmux/Cargo.toml -p server --target aarch64-apple-ios")).toEqual([]);
    expect(copied('cargo +1.80.0 clippy --manifest-path "$repo_root/hmux/Cargo.toml" -p client --target aarch64-apple-ios')).toEqual([
      `${paragraph} runs cargo +1.80.0 on hmux/Cargo.toml for aarch64-apple-ios.`,
    ]);
    expect(copied("cargo +1.80.0 clippy --manifest-path hmux/Cargo.toml --workspace --target aarch64-apple-ios")).toEqual([
      `${paragraph} runs cargo +1.80.0 on hmux/Cargo.toml for aarch64-apple-ios.`,
    ]);
    expect(copied("rustup run 1.80.0 cargo clippy --manifest-path hmux/Cargo.toml --package client --target aarch64-apple-ios")).toEqual([
      `${paragraph} runs cargo +1.80.0 on hmux/Cargo.toml for aarch64-apple-ios.`,
    ]);
    expect(copied("|\n          cargo +1.80.0 clippy --manifest-path hmux/Cargo.toml \\\n            -p client --target aarch64-apple-ios")).toEqual([
      `${paragraph} runs cargo +1.80.0 on hmux/Cargo.toml for aarch64-apple-ios.`,
    ]);
  });

  it("follows a script and finds a crate given by their path from a variable or the workspace", () => {
    const readFile = (path) => (path === "scripts/ci-phone.sh" ? "corepack pnpm verify:push:phone\n" : null);
    const claim = "GUIDE.md: the checks table says no job runs `verify:push:phone`, but .github/workflows/public.yml, which runs for pull requests,";
    for (const root of ["${{ github.workspace }}", "$GITHUB_WORKSPACE", "$repo_root", "$(git rev-parse --show-toplevel)"]) {
      expect(problems({ workflows: withPublicStep(`sh "${root}/scripts/ci-phone.sh"`), readFile })).toEqual([
        `${claim} runs scripts/ci-phone.sh, which names verify:push:phone.`,
      ]);
      expect(problems({ workflows: withPublicStep(`cargo check --manifest-path "${root}/phone/Cargo.toml"`) })).toEqual([
        `${claim} names phone.`,
      ]);
    }
  });

  it("lets the paragraph name a suite that a job of its row runs in part", () => {
    const own = (steps) => `on: pull_request\njobs:\n  ios:\n    name: Phone for iOS\n    steps:\n${steps}`;
    const markdown = guide(
      goodRows.map((line, at) => (at === PHONE ? "| `verify:push:phone` | Phone for iOS | Runs | x |" : line)),
      "The desktop checks leave out `verify:push:compat`, and the iOS job leaves out the tests of `verify:push:phone`.",
    );
    const build = "      - run: cargo check --manifest-path phone/Cargo.toml --target aarch64-apple-ios\n";
    expect(problems({ markdown, workflows: { ...workflows, ".github/workflows/ios.yml": own(build) } })).toEqual([]);
    expect(problems({ markdown, workflows: { ...workflows, ".github/workflows/ios.yml": own(`${build}      - run: pnpm phone:test\n`) } })).toEqual([
      "GUIDE.md: the paragraph after the checks table says the jobs leave out `verify:push:phone`, but .github/workflows/ios.yml, which runs for pull requests, names phone:test.",
    ]);
  });

  it("follows a quoted call of a reusable workflow", () => {
    const quoted = publicWorkflow.replace("uses: ./.github/workflows/audit.yml", 'uses: "./.github/workflows/audit.yml"');
    const calledAudit = audit.replace("cargo audit --file phone/Cargo.lock", "pnpm phone:test");
    expect(problems({ workflows: { ...workflows, ".github/workflows/public.yml": quoted, ".github/workflows/audit.yml": calledAudit } })).toEqual([
      "GUIDE.md: the checks table says no job runs `verify:push:phone`, but .github/workflows/public.yml, which runs for pull requests, runs .github/workflows/audit.yml, which names phone:test.",
    ]);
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
