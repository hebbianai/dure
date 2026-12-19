import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import { afterAll, describe, expect, it } from "vitest";
import { parse } from "yaml";
import { AUDIT_DEFINITION, auditOrigin, originSummary, parseFailedAudits } from "./dependency-advisory-origin.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const workflow = (file) => parse(readFileSync(resolve(repositoryRoot, ".github/workflows", file), "utf8"));
const advisories = workflow("dependency-advisories.yml");
const { audit } = advisories.jobs;
const cargoStep = audit.steps.find(({ name }) => name === "Audit the shipped Cargo lockfiles");
const npmStep = audit.steps.find(({ name }) => name === "Audit the shipped npm packages");
const originStep = audit.steps.at(-1);
const originScript = resolve(repositoryRoot, "scripts/dependency-advisory-origin.mjs");
const folders = [];
afterAll(() => {
  for (const folder of folders) rmSync(folder, { recursive: true, force: true });
});
const scratch = () => {
  const folder = mkdtempSync(join(tmpdir(), "dure-advisories-"));
  folders.push(folder);
  return folder;
};
// GitHub expressions read a missing property as null.
const evaluate = (condition, context) =>
  runInNewContext(
    String(condition).replace(/^\$\{\{\s*|\s*\}\}$/g, "").replace(/([\w\]])\.(?=[A-Za-z_])/g, "$1?."),
    { always: () => true, failure: () => false, cancelled: () => false, needs: {}, ...context },
  );

describe("the Dependency advisories check", () => {
  it("is the audit that the public checks and the nightly audit of main both call", () => {
    expect(Object.keys(advisories.on)).toEqual(["workflow_call"]);
    const publicChecks = workflow("public-repository.yml").jobs["dependency-advisories"];
    expect(publicChecks).toMatchObject({
      name: "Dependency advisories",
      needs: "plan",
      if: "${{ needs.plan.outputs.run_code_checks == 'true' }}",
      uses: "./.github/workflows/dependency-advisories.yml",
    });
    expect(workflow("dependency-advisories-of-main.yml").jobs.audit.uses).toBe("./.github/workflows/dependency-advisories.yml");
    expect(audit["timeout-minutes"]).toBeGreaterThan(0);
    expect(JSON.stringify(audit.permissions ?? advisories.permissions)).not.toContain("write");
  });

  it.each(["dependency-advisories.yml", "dependency-advisories-of-main.yml", "report-failed-night.yml"])(
    "%s pins every action, persists no checkout credentials and bounds every job",
    (file) => {
      for (const [name, job] of Object.entries(workflow(file).jobs)) {
        if (job.uses) {
          expect(job.uses, name).toMatch(/^\.\/\.github\/workflows\/[\w-]+\.yml$/);
          continue;
        }
        expect(job["timeout-minutes"], name).toBeGreaterThan(0);
        expect(job["timeout-minutes"], name).toBeLessThanOrEqual(10);
        for (const step of job.steps.filter((step) => step.uses)) {
          expect(step.uses).toMatch(/^[\w.-]+(?:\/[\w.-]+)+@[0-9a-f]{40}$/);
          if (step.uses.startsWith("actions/checkout@")) expect(step.with["persist-credentials"], file).toBe(false);
        }
      }
    },
  );

  it("records each failed audit, and fails only after it audited every tree", () => {
    const run = (step, fail) => {
      const folder = scratch();
      const bin = join(folder, "bin");
      mkdirSync(bin);
      const audited = join(folder, "audited");
      // Each fake tool notes the tree it audits, then fails for one and passes the others.
      writeFileSync(join(bin, "cargo-audit"), `#!/bin/sh\necho "$3" >> "${audited}"\n[ "$3" != "${fail}" ]\n`, { mode: 0o755 });
      writeFileSync(join(bin, "node"), `#!/bin/sh\necho "$2" >> "${audited}"\n[ "$2" != "${fail}" ]\n`, { mode: 0o755 });
      const result = spawnSync("bash", ["-eo", "pipefail", "-c", step.run], {
        env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, RUNNER_TEMP: folder },
        encoding: "utf8",
      });
      const read = (path) => (existsSync(path) ? readFileSync(path, "utf8") : "");
      return { status: result.status, recorded: read(join(folder, "failed-audits")), audited: read(audited).trim().split("\n") };
    };
    const lockfiles = ["src-tauri/Cargo.lock", "crates/dure-app/Cargo.lock", "hmux/Cargo.lock", "mobile/src-tauri/Cargo.lock"];
    // A failure in the middle still lets the trees after it be audited.
    expect(run(cargoStep, "hmux/Cargo.lock")).toEqual({ status: 1, recorded: "cargo hmux/Cargo.lock\n", audited: lockfiles });
    expect(run(cargoStep, "none")).toEqual({ status: 0, recorded: "", audited: lockfiles });
    expect(run(npmStep, "mobile")).toEqual({
      status: 1,
      recorded: "npm mobile\n",
      audited: [".", "mobile", "crates/dure-app/control-plane/provider-drivers/claude"],
    });
    // What the steps record, the last one reads.
    const recorded = parseFailedAudits("cargo hmux/Cargo.lock\nnpm mobile\n");
    expect(recorded).toEqual([{ kind: "cargo", tree: "hmux/Cargo.lock" }, { kind: "npm", tree: "mobile" }]);
    expect(originStep.run).toBe('node scripts/dependency-advisory-origin.mjs "$RUNNER_TEMP/failed-audits"');
  });

  it("audits again when the advisory database could not be fetched, three times in all", () => {
    const run = (failedFetches) => {
      const folder = scratch();
      const bin = join(folder, "bin");
      mkdirSync(bin);
      const audited = join(folder, "audited");
      const message = "error: couldn't fetch advisory database: git operation failed: An IO error occurred";
      writeFileSync(
        join(bin, "cargo-audit"),
        `#!/bin/sh\necho "$3" >> "${audited}"\n[ "$(wc -l < "${audited}")" -gt ${failedFetches} ] || { echo "${message}" >&2; exit 1; }\n`,
        { mode: 0o755 },
      );
      writeFileSync(join(bin, "sleep"), "#!/bin/sh\n", { mode: 0o755 });
      // GitHub's default shell for a step that names none.
      const result = spawnSync("bash", ["-e", "-c", cargoStep.run], {
        env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, RUNNER_TEMP: folder },
        encoding: "utf8",
      });
      const recorded = join(folder, "failed-audits");
      return {
        status: result.status,
        shown: result.stdout.split(message).length - 1,
        recorded: existsSync(recorded) ? readFileSync(recorded, "utf8").trim().split("\n") : [],
        audited: readFileSync(audited, "utf8").trim().split("\n"),
      };
    };
    const [first, ...others] = ["src-tauri", "crates/dure-app", "hmux", "mobile/src-tauri"].map((tree) => `${tree}/Cargo.lock`);
    expect(run(1)).toEqual({ status: 0, shown: 1, recorded: [], audited: [first, first, ...others] });
    expect(run(3)).toEqual({ status: 0, shown: 3, recorded: [], audited: [first, first, first, first, ...others] });
    // GitHub stays away: the check fails, and the later lockfiles don't wait again.
    expect(run(99)).toEqual({
      status: 1,
      shown: 7,
      recorded: [first, ...others].map((lockfile) => `cargo ${lockfile}`),
      audited: [first, first, first, first, ...others],
    });
  });

  it("says why only on a failed pull request run, which has a merge commit to compare", () => {
    const says = (event_name, failed) => evaluate(originStep.if, { github: { event_name }, failure: () => failed });
    expect(says("pull_request", true)).toBe(true);
    expect(says("pull_request", false)).toBe(false);
    for (const event of ["merge_group", "push", "workflow_dispatch", "schedule"]) expect(says(event, true), event).toBe(false);
    expect(audit.steps[0].with).toMatchObject({ "fetch-depth": 2, "persist-credentials": false });
  });
});

describe("where a failed audit comes from", () => {
  const failed = parseFailedAudits("cargo src-tauri/Cargo.lock\nnpm .\nnpm mobile\n");

  it("comes from main when the pull request changes nothing the audit reads", () => {
    const origin = auditOrigin({ failed: failed.slice(0, 1), changed: ["src/app.ts", "hmux/Cargo.lock"] });
    expect(origin).toEqual({ fromMain: failed.slice(0, 1), fromChange: [] });
    const summary = originSummary(origin);
    expect(summary).toContain("**Not from this pull request:**");
    expect(summary).toContain("`src-tauri/Cargo.lock`");
    expect(summary).toContain("main gives the same result");
    expect(summary).toContain('git commit --allow-empty -m "ci: rerun"');
  });

  it("may come from the pull request when it changes the lockfile or the manifests next to it", () => {
    expect(auditOrigin({ failed, changed: ["src-tauri/Cargo.lock"] })).toEqual({
      fromMain: failed.slice(1),
      fromChange: failed.slice(0, 1),
    });
    // The root tree's package.json is not the phone app's.
    expect(auditOrigin({ failed, changed: ["package.json"] })).toEqual({
      fromMain: [failed[0], failed[2]],
      fromChange: [failed[1]],
    });
    expect(auditOrigin({ failed, changed: ["mobile/pnpm-lock.yaml"] }).fromChange).toEqual([failed[2]]);
    const summary = originSummary(auditOrigin({ failed: failed.slice(1, 2), changed: ["pnpm-lock.yaml"] }));
    expect(summary).toContain("This pull request changes what the audit of `pnpm-lock.yaml` reads.");
    expect(summary).not.toContain("Not from this pull request");
  });

  it("says nothing when the pull request changes the audit itself", () => {
    for (const path of AUDIT_DEFINITION) {
      expect(auditOrigin({ failed, changed: [path] }), path).toBeNull();
      expect(originSummary(auditOrigin({ failed, changed: [path] }))).toBeNull();
    }
    expect(AUDIT_DEFINITION).toEqual(
      expect.arrayContaining([".github/workflows/dependency-advisories.yml", "scripts/audit-shipped-npm-packages.mjs"]),
    );
    // The job's Node, whose corepack runs the npm audit.
    expect(audit.steps.find((step) => step.uses?.startsWith("actions/setup-node@")).with["node-version-file"]).toBe(".node-version");
    expect(AUDIT_DEFINITION).toContain(".node-version");
    expect(npmStep.run).toContain("node scripts/audit-shipped-npm-packages.mjs");
  });

  it("refuses a record it can't read", () => {
    expect(() => parseFailedAudits("pip requirements.txt\n")).toThrow("unexpected failed audit");
    expect(() => parseFailedAudits("cargo a b\n")).toThrow("unexpected failed audit");
    expect(parseFailedAudits("\n")).toEqual([]);
  });
});

describe("the origin on a pull request's merge commit", () => {
  const environment = withoutLocalGitOverrides();
  const fixture = ({ change, merge = true }) => {
    const cwd = scratch();
    let written = 0;
    const git = (...args) =>
      execFileSync("git", ["-C", cwd, "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false", ...args], {
        env: environment,
        stdio: ["ignore", "pipe", "pipe"],
      });
    const write = (path) => {
      mkdirSync(dirname(join(cwd, path)), { recursive: true });
      writeFileSync(join(cwd, path), `${path} ${(written += 1)}\n`);
    };
    git("init", "-q", "-b", "main");
    git("config", "user.email", "ci@example.invalid");
    git("config", "user.name", "CI");
    for (const path of ["src/app.ts", "hmux/Cargo.lock"]) write(path);
    git("add", ".");
    git("commit", "-q", "-m", "main");
    git("switch", "-q", "-c", "topic");
    write(change);
    git("add", ".");
    git("commit", "-q", "-m", "topic");
    git("switch", "-q", "main");
    write("README.md");
    git("add", ".");
    git("commit", "-q", "-m", "main moves on");
    if (merge) git("merge", "-q", "--no-ff", "-m", "merge", "topic");
    return cwd;
  };
  const run = (cwd, recorded = "cargo hmux/Cargo.lock\n") => {
    const files = scratch();
    const failedFile = join(files, "failed-audits");
    if (recorded !== null) writeFileSync(failedFile, recorded);
    const summary = join(files, "summary.md");
    const result = spawnSync(process.execPath, [originScript, failedFile], {
      cwd,
      env: { ...environment, GITHUB_STEP_SUMMARY: summary },
      encoding: "utf8",
    });
    return { ...result, summary: existsSync(summary) ? readFileSync(summary, "utf8") : "" };
  };

  it("compares the merge commit with the main it was merged with", () => {
    const fromMain = run(fixture({ change: "src/app.ts" }));
    expect(fromMain.status, fromMain.stderr).toBe(0);
    expect(fromMain.summary).toContain("`hmux/Cargo.lock`");
    expect(fromMain.summary).toContain("Not from this pull request");
    const own = run(fixture({ change: "hmux/Cargo.lock" }));
    expect(own.summary).toContain("This pull request changes what the audit of `hmux/Cargo.lock` reads.");
  });

  it("claims nothing without a merge commit or a failed audit", () => {
    const plain = run(fixture({ change: "src/app.ts", merge: false }));
    expect(plain.status, plain.stderr).toBe(0);
    expect(plain.stdout).toContain("Could not compare this pull request with main");
    expect(plain.summary).toBe("");
    const none = run(fixture({ change: "src/app.ts" }), null);
    expect(none.stdout).toContain("No audit failed");
    expect(none.summary).toBe("");
  });
});

describe("the nightly audit of main", () => {
  const nightly = workflow("dependency-advisories-of-main.yml");
  const repository = "hebbianai/dure";

  it("runs every night and on request, in this repository", () => {
    expect(nightly.on.schedule).toEqual([{ cron: "41 21 * * *" }]);
    expect(Object.keys(nightly.on).sort()).toEqual(["schedule", "workflow_dispatch"]);
    const audits = (github) => evaluate(nightly.jobs.audit.if, { github });
    expect(audits({ event_name: "schedule", repository })).toBe(true);
    expect(audits({ event_name: "workflow_dispatch", repository: "someone/dure" })).toBe(true);
    expect(audits({ event_name: "schedule", repository: "someone/dure" })).toBe(false);
  });

  it("keeps one issue open while a night fails", () => {
    const { report } = nightly.jobs;
    expect(report).toMatchObject({
      needs: "audit",
      permissions: { contents: "read", issues: "write" },
      uses: "./.github/workflows/report-failed-night.yml",
    });
    expect(report.with.title).toBe("The nightly dependency audit of main failed");
    expect(report.with.body).toContain("/actions/runs/${{ github.run_id }}");
    expect(report.with.body).toContain(".github/workflows/dependency-advisories.yml");
    const reports = (github, result) => evaluate(report.if, { github: { repository, ...github }, needs: { audit: { result } } });
    for (const result of ["failure", "cancelled"]) expect(reports({ event_name: "schedule" }, result), result).toBe(true);
    expect(reports({ event_name: "schedule" }, "success")).toBe(false);
    expect(reports({ event_name: "workflow_dispatch" }, "failure")).toBe(false);
    expect(reports({ event_name: "schedule", repository: "someone/dure" }, "failure")).toBe(false);
  });
});

describe("the audited lockfiles", () => {
  const dependabot = parse(readFileSync(resolve(repositoryRoot, ".github/dependabot.yml"), "utf8"));
  const updates = (ecosystem) =>
    dependabot.updates.filter((update) => update["package-ecosystem"] === ecosystem);
  const directories = (ecosystem) =>
    updates(ecosystem).flatMap((update) => update.directories ?? [update.directory]);

  it("audits every shipped Cargo lockfile that Dependabot keeps updated", () => {
    const audit = cargoStep.run;
    const workspaces = [...audit.matchAll(/(\S+)\/Cargo\.lock/g)].map(([, workspace]) => workspace);
    expect(workspaces).toEqual(["src-tauri", "crates/dure-app", "hmux", "mobile/src-tauri"]);
    for (const workspace of workspaces) {
      expect(existsSync(resolve(repositoryRoot, workspace, "Cargo.lock")), workspace).toBe(true);
    }
    // Every lockfile is audited before the job fails, and failures fail it.
    expect(audit).toMatch(/\|\| \{ status=1;/);
    expect(audit.trim().endsWith('exit "$status"')).toBe(true);
    expect(directories("cargo")).toEqual(
      expect.arrayContaining(workspaces.map((workspace) => `/${workspace}`)),
    );
  });

  it("audits every npm tree that ships or builds the product", () => {
    const step = npmStep;
    const trees = [...step.run.matchAll(/^audit (\S+)/gm)].map(([, tree]) => tree);
    expect(trees).toEqual([".", "mobile", "crates/dure-app/control-plane/provider-drivers/claude"]);
    // A failed Cargo audit must not hide what this one finds.
    expect(step.if).toBe("${{ !cancelled() }}");
    expect(step.run).toMatch(/\|\| \{ status=1;/);
    expect(step.run.trim().endsWith('exit "$status"')).toBe(true);
    // Every other tracked tree is named here with why it needs no audit.
    const unshipped = ["tools/media-capture/compositor/remotion"]; // renders release media
    const lockfiles = execFileSync("git", [
      "ls-files", "*pnpm-lock.yaml", "*package-lock.json", "*npm-shrinkwrap.json", "*yarn.lock",
    ], {
      cwd: repositoryRoot,
      encoding: "utf8",
      env: withoutLocalGitOverrides(),
    });
    expect([...trees, ...unshipped].sort()).toEqual(
      lockfiles.trim().split("\n").map((lockfile) => dirname(lockfile)).sort(),
    );
    expect(directories("npm")).toEqual(
      expect.arrayContaining(trees.map((tree) => (tree === "." ? "/" : `/${tree}`))),
    );
  });

  it("finds no npm package in the CLI or the push service, which have no tree to audit", () => {
    const cli = JSON.parse(readFileSync(resolve(repositoryRoot, "cli/package.json"), "utf8"));
    for (const kind of ["dependencies", "optionalDependencies", "bundledDependencies"]) {
      expect(cli[kind], kind).toBeUndefined();
    }
    const dockerfile = readFileSync(
      resolve(repositoryRoot, "mobile/push-service/Dockerfile"),
      "utf8",
    );
    const sources = [...dockerfile.matchAll(/mobile\/\S+\.(?:mjs|ts)(?=\s)/g)].map(String);
    expect(sources).toEqual(
      expect.arrayContaining(["mobile/push-service/main.mjs", "mobile/src/locales/en.ts"]),
    );
    for (const source of sources) {
      const imports = readFileSync(resolve(repositoryRoot, source), "utf8").matchAll(
        /(?:^(?:import|export)\s(?:[^"';]*\sfrom\s)?|\bimport\s*\(\s*)["']([^"']+)["']/gm,
      );
      for (const [, specifier] of imports) {
        expect(specifier, source).toMatch(/^(?:node:|\.{1,2}\/)/);
      }
    }
  });

  it("keeps every Cargo lockfile under one Dependabot update", () => {
    // The workspaces path-depend on one another, so a bump that refreshes
    // only some lockfiles leaves the others failing `--locked` builds.
    const lockfiles = execFileSync("git", ["ls-files", "*Cargo.lock"], {
      cwd: repositoryRoot,
      encoding: "utf8",
      env: withoutLocalGitOverrides(),
    })
      .trim()
      .split("\n")
      .map((lockfile) => `/${dirname(lockfile)}`);
    expect(updates("cargo")).toHaveLength(1);
    expect([...directories("cargo")].sort()).toEqual(lockfiles.sort());
  });

  it("schedules grouped weekly updates for every npm and Cargo tree", () => {
    for (const ecosystem of ["npm", "cargo"]) {
      expect(updates(ecosystem).length).toBeGreaterThan(0);
      for (const update of updates(ecosystem)) {
        expect(update.schedule.interval).toBe("weekly");
        expect(Object.keys(update.groups ?? {}).length).toBeGreaterThan(0);
      }
    }
    for (const update of updates("npm")) {
      expect(update.groups["npm-minor-and-patch"]["update-types"]).toEqual(["minor", "patch"]);
      // Mobile type-checks against the desktop's generated protobuf code.
      expect(update.groups.bufbuild.patterns).toEqual(["@bufbuild/*"]);
    }
    // One pull request per dependency, spanning every Cargo workspace.
    for (const update of updates("cargo")) {
      expect(Object.values(update.groups)).toEqual([{ "group-by": "dependency-name" }]);
    }
    const npm = directories("npm");
    expect(npm).toEqual(expect.arrayContaining(["/", "/cli", "/mobile"]));
    for (const directory of npm) {
      expect(existsSync(resolve(repositoryRoot, `.${directory}`, "package.json")), directory).toBe(true);
    }
  });
});
