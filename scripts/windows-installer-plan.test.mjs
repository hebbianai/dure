import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import { MACOS_LABEL } from "./lib/pull-request-macos-checks.mjs";
import { windowsInstallerReason } from "./windows-installer-plan.mjs";

const repository = "hebbianai/dure";
const script = resolve(fileURLToPath(new URL("windows-installer-plan.mjs", import.meta.url)));

function reason({ labels = [], fail = false }) {
  const requested = [];
  const result = windowsInstallerReason({
    repository,
    pullRequest: 7,
    api: (route) => {
      requested.push(route);
      if (fail) throw new Error("gh: Server Error (HTTP 502)");
      if (route === `repos/${repository}/issues/7`) return { state: "open", labels: labels.map((name) => ({ name })) };
      if (route.startsWith(`repos/${repository}/labels/`)) throw new Error("gh: Not Found (HTTP 404)");
      throw new Error(`unexpected request ${route}`);
    },
  });
  return { result, requested };
}

describe("the Windows installer on a pull request", () => {
  it("is built only when somebody asks for everything that needs a Mac, whatever the pull request changes", () => {
    const { result, requested } = reason({ labels: [MACOS_LABEL] });
    expect(result).toContain(MACOS_LABEL);
    expect(reason({ labels: ["area:remote"] }).result).toBeNull();
    // It never reads the changed files.
    expect([...requested, ...reason({}).requested].filter((route) => route.includes("/files"))).toEqual([]);
  });

  it("is built when the labels can't be read", () => {
    expect(reason({ fail: true }).result).toContain("HTTP 502");
  });
});

describe("the command", () => {
  const folder = mkdtempSync(join(tmpdir(), "dure-windows-plan-"));
  afterAll(() => rmSync(folder, { recursive: true, force: true }));
  const run = (labels, pullRequest = "7") => {
    const names = JSON.stringify(labels.map((name) => ({ name })));
    writeFileSync(
      join(folder, "gh"),
      `#!/bin/sh\ncase "$2" in\n*/issues/7) echo '{"state":"open","labels":${names}}';;\n*/labels/*) echo "gh: Not Found (HTTP 404)" >&2; exit 1;;\n*) echo "unexpected $2" >&2; exit 1;;\nesac\n`,
    );
    chmodSync(join(folder, "gh"), 0o755);
    const output = join(folder, "output");
    writeFileSync(output, "");
    const env = { ...process.env, PATH: `${folder}:${process.env.PATH}`, GITHUB_OUTPUT: output, GITHUB_REPOSITORY: repository, PULL_REQUEST: pullRequest, GITHUB_STEP_SUMMARY: "" };
    if (pullRequest === null) delete env.PULL_REQUEST;
    const result = spawnSync(process.execPath, [script], { env, encoding: "utf8" });
    return { ...result, output: readFileSync(output, "utf8") };
  };

  it("writes the decision and says how to start a build", () => {
    expect(run([MACOS_LABEL])).toMatchObject({ status: 0, output: "build=true\n" });
    const left = run([]);
    expect(left).toMatchObject({ status: 0, output: "build=false\n" });
    expect(left.stdout).toContain(`only with the label "${MACOS_LABEL}"`);
    expect(left.stdout).toContain("gh workflow run windows-desktop.yml --ref");
  });

  it("builds in a run without a pull request, and refuses a broken one", () => {
    expect(run([], "")).toMatchObject({ status: 0, output: "build=true\n" });
    for (const broken of ["0", "main", undefined]) expect(run([], broken ?? null), String(broken)).toMatchObject({ status: 1, output: "" });
  });
});
