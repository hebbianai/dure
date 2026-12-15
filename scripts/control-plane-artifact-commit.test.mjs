import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import { commitRefusal, exactCommitSha } from "./control-plane-artifact-commit.mjs";

const SHA = "d4e3a0146c2b9f8e7a6d5c4b3a291807f6e5d4c3";
const OTHER = "0123456789abcdef0123456789abcdef01234567";
const script = new URL("./control-plane-artifact-commit.mjs", import.meta.url).pathname;

/** Runs the check as the workflow does, with a fresh GITHUB_OUTPUT file. */
function check(sha, dispatchedSha) {
  const directory = mkdtempSync(join(tmpdir(), "control-plane-artifact-commit-"));
  try {
    const output = join(directory, "output");
    writeFileSync(output, "");
    const env = { PATH: process.env.PATH, GITHUB_OUTPUT: output, GITHUB_SHA: dispatchedSha };
    if (sha !== undefined) env.SHA = sha;
    const run = spawnSync(process.execPath, [script], { env, encoding: "utf8" });
    return { status: run.status, stdout: run.stdout, stderr: run.stderr, output: readFileSync(output, "utf8") };
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

describe("the commit a control-plane macOS artifact build takes", () => {
  it("takes the full lowercase SHA the run was dispatched at", () => {
    expect(exactCommitSha(SHA)).toBe(SHA);
    expect(commitRefusal(SHA, SHA)).toBeNull();
  });

  it.each([
    ["a short SHA", SHA.slice(0, 9)],
    ["an uppercase SHA", SHA.toUpperCase()],
    ["a branch", "main"],
    ["a full ref", "refs/heads/main"],
    ["a tag", "v0.2.131"],
    ["HEAD", "HEAD"],
    ["a SHA with a newline", `${SHA}\n`],
    ["a SHA with a space", ` ${SHA}`],
    ["41 characters", `${SHA}0`],
    ["a non-hex character", `${SHA.slice(0, 39)}g`],
    ["an option", `-${SHA.slice(1)}`],
    ["a revision expression", `${SHA.slice(0, 38)}~1`],
    ["nothing", ""],
    ["no input", undefined],
  ])("refuses %s", (_, value) => {
    expect(exactCommitSha(value)).toBeNull();
    expect(commitRefusal(value, SHA)).toMatch(/full 40-character lowercase commit SHA/);
  });

  it("refuses a commit other than the one the run was dispatched at", () => {
    expect(commitRefusal(OTHER, SHA)).toBe(
      `${OTHER} is not the commit this run was dispatched at (${SHA}). Dispatch it with --ref set to the branch whose head it is.`,
    );
    expect(commitRefusal(SHA, undefined)).toMatch(/is not the commit this run was dispatched at\. /);
  });

  it("writes the output only for the dispatched commit", () => {
    expect(check(SHA, SHA)).toMatchObject({ status: 0, output: `sha=${SHA}\n` });
    expect(check(OTHER, SHA)).toMatchObject({ status: 1, output: "" });
  });

  it("never writes or prints an input that tries to add an output or a workflow command", () => {
    for (const injected of [`${SHA}\nx=y`, `${SHA}\n::warning::x`, "main\nsha=" + SHA]) {
      const run = check(injected, SHA);
      expect(run).toMatchObject({ status: 1, output: "" });
      expect(run.stdout + run.stderr).not.toContain("x=y");
      expect(run.stdout + run.stderr).not.toContain("::warning::");
      expect(run.stderr).toMatch(/^::error::The sha input must be/);
    }
  });
});

describe("control-plane-macos-artifact.yml", () => {
  const source = readFileSync(new URL("../.github/workflows/control-plane-macos-artifact.yml", import.meta.url), "utf8");
  const workflow = parse(source);
  const { build, commit, "macos-turn": turn } = workflow.jobs;
  const steps = Object.values(workflow.jobs).flatMap((job) => job.steps ?? []);

  it("is only dispatched, with one required sha input", () => {
    expect(Object.keys(workflow.on)).toEqual(["workflow_dispatch"]);
    expect(workflow.on.workflow_dispatch.inputs).toEqual({
      sha: expect.objectContaining({ required: true, type: "string" }),
    });
  });

  it("reads the input only in the check, and builds only the checked commit", () => {
    // Expression property names are case-insensitive.
    expect(source.match(/inputs\s*(\.\s*sha\b|\[)/gi)).toHaveLength(1);
    expect(source).not.toMatch(/event\.inputs|toJSON\(/i);
    const check = commit.steps.at(-1);
    expect(check.env).toEqual({ SHA: "${{ inputs.sha }}" });
    expect(check.run).toBe("node scripts/control-plane-artifact-commit.mjs");
    expect(commit.outputs.sha).toBe("${{ steps.commit.outputs.sha }}");
    expect(build.needs).toEqual(["commit", "macos-turn"]);
    expect(build.steps[0].with).toEqual({ ref: "${{ needs.commit.outputs.sha }}", "persist-credentials": false });
    expect(build.steps[1].env.SHA).toBe("${{ needs.commit.outputs.sha }}");
    expect(build.steps[1].run).toContain('"$(git rev-parse HEAD)" != "$SHA"');
  });

  it("reads contents only, with no secret and no token", () => {
    expect(source).not.toMatch(/secrets\.|github\.token|GH_TOKEN/i);
    expect(workflow.permissions).toEqual({ contents: "read" });
    expect(commit.permissions).toEqual({ contents: "read" });
    expect(build.permissions).toEqual({ contents: "read" });
    for (const step of steps.filter((step) => step.uses?.startsWith("actions/checkout@"))) {
      expect(step.with["persist-credentials"]).toBe(false);
    }
  });

  it("restores and saves no cache itself", () => {
    expect(source).not.toMatch(/SCCACHE|RUSTC_WRAPPER|ACTIONS_CACHE|cache-from|cache-to/i);
    for (const step of steps) {
      expect(step.uses ?? "").not.toMatch(/^(actions\/cache|Swatinem\/rust-cache|mozilla-actions\/sccache-action)[/@]/);
      if (step.uses?.startsWith("actions/setup-node@")) {
        expect(step.with["package-manager-cache"]).toBe(false);
        expect(step.with.cache).toBeUndefined();
      }
    }
  });

  it("keeps the binary for one day", () => {
    const upload = build.steps.at(-1);
    expect(upload.uses).toMatch(/^actions\/upload-artifact@[0-9a-f]{40}$/);
    expect(upload.with).toMatchObject({
      path: "crates/dure-app/target/debug/dure-control-plane",
      "if-no-files-found": "error",
      "retention-days": 1,
    });
  });

  it("builds on a hosted Mac only after the check and its turn", () => {
    expect(turn.uses).toBe("./.github/workflows/hosted-macos-turn.yml");
    expect(turn.needs).toBe("commit");
    expect(build["runs-on"]).toBe("macos-15");
    for (const step of steps.filter((step) => step.uses)) expect(step.uses).toMatch(/^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
  });
});
