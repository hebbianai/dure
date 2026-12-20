import { spawnSync } from "node:child_process";
import { describe, expect, it } from "vitest";
import { askForMacosChecks, rerunFailedJobs, WORKFLOWS } from "./fork-pr.mjs";
import { MACOS_LABEL } from "./lib/pull-request-macos-checks.mjs";

const repository = "hebbianai/dure";
const head = "a".repeat(40);
const script = new URL("./fork-pr.mjs", import.meta.url).pathname;

// A GitHub with one run per workflow (or none), each cancelled at once unless
// it never stops.
function fakeGitHub(runs, { pushedOnCancel = null, stops = true } = {}) {
  const calls = [];
  const state = { head, runs: structuredClone(runs) };
  const byId = (id) => Object.values(state.runs).find((run) => run?.id === id);
  const api = (route) => {
    if (route === `repos/${repository}/pulls/1999`) return { head: { sha: state.head } };
    const listed = route.match(/^repos\/hebbianai\/dure\/actions\/workflows\/([\w.-]+)\/runs\?event=pull_request&head_sha=(\w+)&per_page=1$/);
    if (listed) {
      expect(listed[2]).toBe(head);
      return { workflow_runs: state.runs[listed[1]] ? [state.runs[listed[1]]] : [] };
    }
    const one = route.match(/^repos\/hebbianai\/dure\/actions\/runs\/(\d+)$/);
    if (one) return byId(Number(one[1]));
    throw new Error(`unexpected route ${route}`);
  };
  const gh = (args) => {
    calls.push(args.join(" "));
    if (args[1] === "cancel") {
      if (stops) byId(Number(args[2])).status = "completed";
      if (pushedOnCancel) state.head = pushedOnCancel;
    }
  };
  return { calls, context: { api, gh, repository, pullRequest: "1999", sleep: async () => {} } };
}
const run = (id, status, conclusion = null) => ({ id, status, conclusion, html_url: `https://github.com/run/${id}` });

describe("asking for the macOS checks of a pull request", () => {
  it("sets the label, then starts each run again, cancelling one that still goes", async () => {
    expect(WORKFLOWS).toEqual(["public-repository.yml", "windows-desktop.yml"]);
    const github = fakeGitHub({ "public-repository.yml": run(1, "in_progress"), "windows-desktop.yml": run(2, "completed", "success") });
    const lines = await askForMacosChecks(github.context);
    expect(github.calls).toEqual([
      `api --method POST repos/${repository}/issues/1999/labels -f labels[]=${MACOS_LABEL}`,
      `run cancel 1 --repo ${repository}`,
      `run rerun 1 --repo ${repository}`,
      // Not --failed: a rerun of the failed jobs keeps the run's plan.
      `run rerun 2 --repo ${repository}`,
    ]);
    expect(lines).toEqual([
      `Set the label "${MACOS_LABEL}".`,
      "public-repository.yml: started https://github.com/run/1 again, so that it reads the label.",
      "windows-desktop.yml: started https://github.com/run/2 again, so that it reads the label.",
    ]);
  });

  it("leaves the runs of a newer push alone, and says when a workflow has no run", async () => {
    const github = fakeGitHub({ "public-repository.yml": run(1, "queued") }, { pushedOnCancel: "c".repeat(40) });
    const lines = await askForMacosChecks(github.context);
    expect(github.calls).toEqual([
      `api --method POST repos/${repository}/issues/1999/labels -f labels[]=${MACOS_LABEL}`,
      `run cancel 1 --repo ${repository}`,
    ]);
    expect(lines[1]).toBe("public-repository.yml: a newer push has started its own checks, which read the label.");
    expect(lines[2]).toBe(`windows-desktop.yml: no run of the head ${head}, so nothing to start again.`);
  });

  it("says so when a run does not stop, and starts nothing then", async () => {
    const github = fakeGitHub({ "public-repository.yml": run(1, "in_progress") }, { stops: false });
    await expect(askForMacosChecks(github.context)).rejects.toThrow("run 1 did not stop in time; start it again by hand");
    expect(github.calls.at(-1)).toBe(`run cancel 1 --repo ${repository}`);
  });
});

describe("rerunning the failed jobs of a pull request", () => {
  it("reruns only finished runs that failed", () => {
    const failed = fakeGitHub({ "public-repository.yml": run(1, "completed", "failure"), "windows-desktop.yml": run(2, "completed", "success") });
    expect(rerunFailedJobs(failed.context)).toEqual([
      "public-repository.yml: reran the failed jobs of https://github.com/run/1.",
      "windows-desktop.yml: https://github.com/run/2 passed.",
    ]);
    expect(failed.calls).toEqual([`run rerun 1 --repo ${repository} --failed`]);
    const going = fakeGitHub({ "public-repository.yml": run(1, "in_progress") });
    expect(rerunFailedJobs(going.context)).toEqual([
      "public-repository.yml: https://github.com/run/1 is still running; run this again once it ends.",
      `windows-desktop.yml: no run of the head ${head}.`,
    ]);
    expect(going.calls).toEqual([]);
  });
});

describe("the command", () => {
  it.each([[[]], [["1999"]], [["1999", "--approve"]], [["main", "--macos"]], [["1999", "--macos", "--rerun-failed"]]])(
    "refuses %j before it reads anything",
    (args) => {
      // No gh on PATH: anything that reached GitHub would fail differently.
      const result = spawnSync(process.execPath, [script, ...args], { encoding: "utf8", env: { PATH: "/nonexistent" } });
      expect(result.status).toBe(1);
      expect(result.stderr).toContain("Usage: node scripts/fork-pr.mjs <pull request number> --macos|--rerun-failed");
    },
  );
});
