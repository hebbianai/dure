import { describe, expect, it } from "vitest";
import { scheduleSetProblem, scheduleUsageProblem } from "../cli/lib/schedule-usage.mjs";

const OPTIONS = ["--agent", "--cron", "--name", "--json", "--project"];
const create = (opts, context = {}) => scheduleUsageProblem({ rest: ["create"], cron: "0 9 * * *", ...opts },
  { action: "put", sub: "create", prompt: "do it", positionalPrompt: "do it", sendsToAgent: false, options: OPTIONS, ...context });
const other = (action, sub, rest, context = {}) => scheduleUsageProblem({ rest: [sub, ...rest] },
  { action, sub, scheduleId: rest[0], positionalPrompt: "", prompt: "", sendsToAgent: false, ...context });

describe("what dure schedule says about a new schedule", () => {
  it("checks only a new schedule's explicit skip mode", () => {
    expect(create({ provider: "pi", skipPermissions: true })).toContain("Pi");
    expect(create({ provider: "pi" })).toBeNull();
  });

  it("says nothing about one it can save", () => {
    for (const opts of [{}, { projectSpecified: true, project: "dure", provider: "codex" }, { pathSpecified: true, path: "/work/dure" },
      { worktreeSpecified: true, worktree: false }, { baseCommit: "abc123" }, { model: "model-6", effort: "high" },
      { credentialReference: "account-1", credentialGeneration: "generation-1" }]) {
      expect(create(opts), JSON.stringify(opts)).toBeNull();
    }
    expect(create({ agentSpecified: true, agent: "worker" }, { sendsToAgent: true })).toBeNull();
  });

  it.each([
    [{ prompt: "do it" }, {}, "Give the prompt once: with --prompt or as text."],
    [{ agentSpecified: true, agent: "" }, { sendsToAgent: true }, "--agent needs an agent's name or ID; dure ls shows them."],
    [{ agentSpecified: true, agent: "worker", provider: "codex" }, { sendsToAgent: true },
      "--agent sends the prompt to an agent that exists, so it takes no --provider: that describes a new one."],
    [{ agentSpecified: true, agent: "--cron", cron: undefined }, { sendsToAgent: true }, "--agent needs a value: --cron came right after it."],
    [{ name: "--json" }, {}, "--name needs a value: --json came right after it."],
    [{ backend: "--cron", cron: undefined }, {}, "--backend needs a value: --cron came right after it."],
    [{ credentialReference: "--cron", cron: undefined }, {}, "--credential-reference needs a value: --cron came right after it."],
    [{ agentSpecified: true, agent: "worker", projectSpecified: true, project: "dure", worktreeSpecified: true, worktree: false, model: "model-6" },
      { sendsToAgent: true },
      "--agent sends the prompt to an agent that exists, so it takes no --project, --no-worktree or --model: those describe a new one."],
    [{ worktreeSpecified: true, worktree: false, baseCommit: "abc123" }, {},
      "--no-worktree runs in the project's folder, so it takes no --base-commit."],
    [{ projectSpecified: true, project: "dure", pathSpecified: true, path: "/work/dure" }, {}, "--project and --path both select the project: give one."],
    [{ projectSpecified: true, project: "" }, {}, "--project needs a project's name or ID; dure projects list shows them."],
    [{ pathSpecified: true, path: "" }, {}, "--path needs a directory."],
    [{ credentialReference: "account-1" }, {}, "--credential-reference and --credential-generation go together: give both or neither."],
    [{ cron: undefined }, {}, '--cron "M H D M W" is needed: it says when the schedule runs.'],
    [{}, { prompt: "", positionalPrompt: "" }, "Give the prompt: as text, or with --prompt."],
  ])("names what is wrong with %j", (opts, context, problem) => {
    expect(create(opts, context)).toBe(problem);
  });

  it("names a wrong option before a missing time or prompt", () => {
    expect(create({ cron: undefined, pathSpecified: true, path: "" }, { prompt: "", positionalPrompt: "" })).toBe("--path needs a directory.");
  });
});

describe("what dure schedule says about the other commands", () => {
  it("says nothing about a command it can run", () => {
    expect(other("list", "list", [])).toBeNull();
    expect(other("show", "show", ["nightly"])).toBeNull();
    expect(other("delete", "delete", ["nightly"], { expectedRevision: 2 })).toBeNull();
    expect(other("run_once", "run-once", ["nightly"], { expectedRevision: 2 })).toBeNull();
    expect(other("occurrences", "runs", [])).toBeNull();
    expect(other("occurrences", "runs", ["nightly"])).toBeNull();
    expect(other("inspect", "inspect", ["run-key"])).toBeNull();
  });

  it("names the ID, the revision or the key that is missing", () => {
    expect(other("list", "list", ["nightly"])).toBe("dure schedule list takes only options.");
    expect(other("show", "show", [])).toBe("dure schedule show needs one schedule ID; dure schedule list shows them.");
    expect(other("delete", "delete", ["nightly", "weekly"], { expectedRevision: 2 }))
      .toBe("dure schedule delete needs one schedule ID; dure schedule list shows them.");
    expect(other("run_once", "run-once", [])).toBe("dure schedule run-once needs one schedule ID; dure schedule list shows them.");
    for (const expectedRevision of [undefined, 0, 1.5, Number.NaN]) {
      expect(other("delete", "delete", ["nightly"], { expectedRevision }), String(expectedRevision))
        .toBe("--expected-revision N is needed, a whole number from 1: dure schedule show nightly prints the revision.");
    }
    expect(scheduleUsageProblem({ rest: ["run-once", "nightly"], backendSpecified: true, backend: "devbox" },
      { action: "run_once", sub: "run-once", scheduleId: "nightly" }))
      .toBe("--expected-revision N is needed, a whole number from 1: dure schedule show nightly --backend devbox prints the revision.");
    expect(other("occurrences", "runs", ["nightly", "weekly"])).toBe("dure schedule runs takes one schedule ID at most.");
    expect(other("inspect", "inspect", [])).toBe("dure schedule inspect needs one run key; dure schedule runs shows them.");
    // An option that only create takes is named after what the command itself is missing.
    expect(scheduleUsageProblem({ rest: ["show"], credentialReference: "account-1" }, { action: "show", sub: "show" }))
      .toBe("dure schedule show needs one schedule ID; dure schedule list shows them.");
    expect(scheduleUsageProblem({ rest: ["list"], credentialGeneration: "generation-1" }, { action: "list", sub: "list" }))
      .toBe("dure schedule list takes no --credential-generation.");
  });
});

describe("what dure schedule set says", () => {
  const set = (opts, context = {}) => scheduleSetProblem({ rest: ["set", "nightly"], ...opts },
    { scheduleId: "nightly", expectedRevision: 2, changes: { enabled: false }, ...context });

  it("says nothing about a change it can make", () => {
    expect(set({ disabled: true })).toBeNull();
    expect(set({ cron: "0 8 * * *" }, { changes: { expression: "0 8 * * *" } })).toBeNull();
  });

  it("names what is missing or contradictory", () => {
    expect(scheduleSetProblem({ rest: ["set"] }, { expectedRevision: 2, changes: { enabled: true } }))
      .toBe("dure schedule set needs one schedule ID; dure schedule list shows them.");
    expect(scheduleSetProblem({ rest: ["set", "nightly", "new prompt"] }, { scheduleId: "nightly", expectedRevision: 2, changes: { enabled: true } }))
      .toBe("dure schedule set takes one schedule ID; give a new prompt with --prompt TEXT.");
    // The revision that followed an option without its value is no prompt.
    expect(scheduleSetProblem({ rest: ["set", "nightly", "2"], cron: "--expected-revision" },
      { scheduleId: "nightly", changes: { expression: "--expected-revision" }, options: ["--cron", "--expected-revision"] }))
      .toBe("--cron needs a value: --expected-revision came right after it.");
    for (const expectedRevision of [undefined, 0, 1.5, Number.NaN]) {
      expect(set({}, { expectedRevision }), String(expectedRevision))
        .toBe("--expected-revision N is needed, a whole number from 1: dure schedule show nightly prints the revision.");
    }
    expect(set({ enabled: true, disabled: true })).toBe("--enabled and --disabled say opposite things: give one.");
    expect(set({}, { changes: {} })).toBe("Say what to change: --enabled, --disabled, --cron, --timezone, --name, --prompt, --model or --effort.");
  });
});
