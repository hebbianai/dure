import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";
import { parse } from "yaml";
import { commitRefusal, exactCommitSha } from "./control-plane-artifact-commit.mjs";

const SHA = "d4e3a0146c2b9f8e7a6d5c4b3a291807f6e5d4c3";
const atBranchHead = () => ["agent/some-branch"];

describe("the commit a control-plane macOS artifact build takes", () => {
  it("takes a full lowercase SHA at the head of a branch", () => {
    expect(exactCommitSha(SHA)).toBe(SHA);
    expect(commitRefusal(SHA, atBranchHead)).toBeNull();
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
  ])("refuses %s without asking GitHub", (_, value) => {
    const branchesWithHead = vi.fn(atBranchHead);
    expect(exactCommitSha(value)).toBeNull();
    expect(commitRefusal(value, branchesWithHead)).toMatch(/full 40-character lowercase commit SHA/);
    expect(branchesWithHead).not.toHaveBeenCalled();
  });

  it("refuses a commit that no branch of the repository has as its head", () => {
    expect(commitRefusal(SHA, () => [])).toBe(`${SHA} is not the head of any branch of this repository.`);
  });

  it("refuses when GitHub can't say", () => {
    const unreadable = () => {
      throw new Error("HTTP 404");
    };
    expect(commitRefusal(SHA, unreadable)).toMatch(/could not list the branches/);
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
    expect(source.match(/inputs\.sha/g)).toHaveLength(1);
    const check = commit.steps.at(-1);
    expect(check.env.SHA).toBe("${{ inputs.sha }}");
    expect(check.run).toBe("node scripts/control-plane-artifact-commit.mjs");
    expect(commit.outputs.sha).toBe("${{ steps.commit.outputs.sha }}");
    expect(build.needs).toEqual(["commit", "macos-turn"]);
    expect(build.steps[0].with).toEqual({ ref: "${{ needs.commit.outputs.sha }}", "persist-credentials": false });
    expect(build.steps[1].env.SHA).toBe("${{ needs.commit.outputs.sha }}");
    expect(build.steps[1].run).toContain('"$(git rev-parse HEAD)" != "$SHA"');
  });

  it("reads contents only, and no secret", () => {
    expect(source).not.toMatch(/secrets\./);
    expect(workflow.permissions).toEqual({ contents: "read" });
    expect(commit.permissions).toEqual({ contents: "read" });
    expect(build.permissions).toEqual({ contents: "read" });
    for (const step of steps.filter((step) => step.uses?.startsWith("actions/checkout@"))) {
      expect(step.with["persist-credentials"]).toBe(false);
    }
  });

  it("restores and saves no cache", () => {
    for (const step of steps) {
      expect(step.uses ?? "").not.toMatch(/^(actions\/cache|Swatinem\/rust-cache)[/@]/);
      if (step.uses?.startsWith("actions/setup-node@")) expect(step.with["package-manager-cache"]).toBe(false);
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

  it("builds on a hosted Mac only after its turn, and only from main", () => {
    expect(turn.uses).toBe("./.github/workflows/hosted-macos-turn.yml");
    expect(turn.needs).toBe("commit");
    expect(build["runs-on"]).toBe("macos-15");
    expect(commit.if).toBe("github.ref == 'refs/heads/main'");
    expect(build.if).toBe("github.ref == 'refs/heads/main'");
    for (const step of steps.filter((step) => step.uses)) expect(step.uses).toMatch(/^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
  });
});
