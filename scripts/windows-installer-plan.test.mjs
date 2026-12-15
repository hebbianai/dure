import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import { parse } from "yaml";
import { MACOS_LABEL } from "./lib/pull-request-macos-checks.mjs";
import { windowsInstallerReason } from "./windows-installer-plan.mjs";

const repository = "hebbianai/dure";
const script = resolve(fileURLToPath(new URL("windows-installer-plan.mjs", import.meta.url)));

function reason({ pages = [[]], labels = [], fail = false }) {
  const requested = [];
  const result = windowsInstallerReason({
    repository,
    pullRequest: 7,
    api: (route) => {
      requested.push(route);
      if (route === `repos/${repository}/issues/7`) return { state: "open", labels: labels.map((name) => ({ name })) };
      if (route.startsWith(`repos/${repository}/labels/`)) throw new Error("gh: Not Found (HTTP 404)");
      if (fail) throw new Error("gh: Server Error (HTTP 502)");
      const page = pages[Number(route.match(/&page=(\d+)$/)[1]) - 1];
      return page === undefined ? [] : page;
    },
  });
  return { result, requested };
}
const files = (...names) => names.map((filename) => ({ filename }));

describe("the Windows installer on a pull request", () => {
  it("is built for a change particular to Windows, also behind the first page and in a rename", () => {
    const many = files(...Array.from({ length: 100 }, (_, index) => `src/file-${index}.ts`));
    expect(reason({ pages: [files("src/app.ts", "src-tauri/src/lib.rs")] }).result).toBeNull();
    expect(reason({ pages: [many, files("src-tauri/src/windows_hmux.rs")] }).result).toBe("it changes src-tauri/src/windows_hmux.rs");
    expect(reason({ pages: [many, []] }).result).toBeNull();
    expect(reason({ pages: [[{ filename: "src-tauri/src/other.rs", previous_filename: "src-tauri/src/windows.rs" }]] }).result).toBe(
      "it changes src-tauri/src/windows.rs",
    );
  });

  it("is built when somebody asks for everything that needs a Mac, without reading the files", () => {
    const { result, requested } = reason({ labels: [MACOS_LABEL] });
    expect(result).toContain(MACOS_LABEL);
    expect(requested.filter((route) => route.includes("/files"))).toEqual([]);
  });

  it("is built when the changes can't be read in full", () => {
    expect(reason({ fail: true }).result).toContain("HTTP 502");
    expect(reason({ pages: [null] }).result).toContain("could not be read");
    const full = files(...Array.from({ length: 100 }, () => "src/app.ts"));
    expect(reason({ pages: Array.from({ length: 40 }, () => full) }).result).toContain("could not be read");
  });
});

describe("the command", () => {
  const folder = mkdtempSync(join(tmpdir(), "dure-windows-plan-"));
  afterAll(() => rmSync(folder, { recursive: true, force: true }));
  const run = (path, pullRequest = "7", fromFork = null) => {
    writeFileSync(
      join(folder, "gh"),
      `#!/bin/sh\ncase "$2" in\n*/issues/7) echo '{"state":"open","labels":[]}';;\n*/labels/*) echo "gh: Not Found (HTTP 404)" >&2; exit 1;;\n*) echo '[{"filename":"${path}"}]';;\nesac\n`,
    );
    chmodSync(join(folder, "gh"), 0o755);
    const output = join(folder, "output");
    writeFileSync(output, "");
    const env = { ...process.env, PATH: `${folder}:${process.env.PATH}`, GITHUB_OUTPUT: output, GITHUB_REPOSITORY: repository, PULL_REQUEST: pullRequest, GITHUB_STEP_SUMMARY: "" };
    if (pullRequest === null) delete env.PULL_REQUEST;
    if (fromFork !== null) env.CI_FROM_FORK = fromFork;
    const result = spawnSync(process.execPath, [script], { env, encoding: "utf8" });
    return { ...result, output: readFileSync(output, "utf8") };
  };

  it("writes the decision and says how to start a build", () => {
    expect(run("src-tauri/src/windows.rs")).toMatchObject({ status: 0, output: "build=true\n" });
    const left = run("src/app.ts");
    expect(left).toMatchObject({ status: 0, output: "build=false\n" });
    expect(left.stdout).toContain("gh workflow run windows-desktop.yml --ref");
    expect(left.stdout).toContain(`set the label \`${MACOS_LABEL}\`, then push again or re-run all jobs`);
  });

  it("tells a fork's author to ask a maintainer, who can label and rerun", () => {
    // The workflow tells the plan whether the pull request comes from another repository.
    const windows = parse(readFileSync(resolve(fileURLToPath(new URL("../.github/workflows/windows-desktop.yml", import.meta.url))), "utf8"));
    expect(windows.jobs.plan.steps.at(-1)).toMatchObject({
      run: "node scripts/windows-installer-plan.mjs",
      env: { CI_FROM_FORK: "${{ github.event.pull_request.head.repo.full_name != github.repository }}" },
    });
    const fork = run("src/app.ts", "7", "true");
    expect(fork).toMatchObject({ status: 0, output: "build=false\n" });
    expect(fork.stdout).toContain("ask a maintainer in a comment");
    expect(fork.stdout).toContain(`\`${MACOS_LABEL}\`, then re-run all jobs of this run`);
    expect(fork.stdout).not.toContain("gh workflow run");
    expect(run("src/app.ts", "7", "false").stdout).toContain("gh workflow run windows-desktop.yml --ref");
  });

  it("builds in a run without a pull request, and refuses a broken one", () => {
    expect(run("src/app.ts", "")).toMatchObject({ status: 0, output: "build=true\n" });
    for (const broken of ["0", "main", undefined]) expect(run("src/app.ts", broken ?? null), String(broken)).toMatchObject({ status: 1, output: "" });
  });
});
