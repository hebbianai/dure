import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { RUN_OPTIONS_HINT, runParentProblem, runUsageProblem, spawnReuseProblem } from "../cli/lib/run-usage.mjs";

const cli = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const lists = { mergePolicies: ["auto", "review"], sendDeliveries: ["inbox"], notifyModes: ["all", "attention", "none"] };
const problem = (opts, context = {}) => runUsageProblem(opts, { prompt: "task", positionalPrompt: "task", ...lists, ...context });
const TASK = "as text, with --prompt-file PATH, or with - on standard input.";

const cleanups = [];
afterEach(() => {
  while (cleanups.length) cleanups.pop()();
});

describe("what dure run says about options it can't take", () => {
  it("says nothing about a start it can make", () => {
    for (const opts of [
      {},
      { projectSpecified: true, project: "dure", account: "default" },
      { pathSpecified: true, path: "/work/dure", spaceSpecified: true, space: "Build" },
      { worktreeSpecified: true, worktree: "fix-12", branch: "fix/12", baseCommit: "abc123", setupCommand: "pnpm install" },
      { worktreeSpecified: true, worktree: false },
      { lead: true, mergePolicy: "review" },
      { runtime: "terminal", sendDelivery: "inbox" },
      { runtime: "chat" },
      { parent: "session-1", parentWorkspace: "workspace-1" },
      { noParent: true },
      { model: "provider/model-6[1m]", effort: "high", notify: "attention", permissionOverride: "auto_edit" },
      { skipPermissions: true },
    ]) expect(problem(opts), JSON.stringify(opts)).toBeNull();
    expect(problem({ listEnvironments: true }, { prompt: "" })).toBeNull();
    // A bare `dure spawn` may start without a task.
    expect(problem({}, { prompt: "", legacySpawn: true })).toBeNull();
  });

  it.each([
    [{ account: "" }, "--account needs an account ID, or default."],
    [{ listEnvironments: true }, "--list-environments only lists them: leave out the task, --env and --lead."],
    [{ mergePolicy: "review" }, "--merge-policy needs --lead."],
    [{ lead: true, mergePolicy: "manual" }, "--merge-policy is auto or review."],
    [{ projectSpecified: true, project: "" }, "--project needs a project's name or ID; dure projects list shows them."],
    [{ pathSpecified: true, path: "" }, "--path needs a directory."],
    [{ projectSpecified: true, project: "dure", pathSpecified: true, path: "/work" }, "--project and --path both select the project: give one."],
    [{ spaceSpecified: true, space: "" }, "--space needs a Space's ID or name; dure spaces list shows them."],
    [{ worktreeSpecified: true, worktree: "" }, "--worktree needs a name."],
    [{ worktreeSpecified: true, worktree: "Fix_12!" },
      "--worktree takes a name of 1 to 64 lowercase letters, digits, dots, underscores or hyphens, beginning and ending with a letter or digit."],
    [{ branch: "fix/12" }, "--branch only goes with --worktree NAME."],
    [{ worktreeSpecified: true, worktree: false, baseCommit: "abc123" }, "--base-commit only goes with --worktree NAME."],
    [{ baseCommit: "abc123", branch: "fix/12" }, "--base-commit and --branch only go with --worktree NAME."],
    [{ setupCommand: "pnpm install" }, "--setup-command runs in a new worktree: add --worktree NAME."],
    [{ worktreeSpecified: true, worktree: "fix-12", setupCommand: "" }, "--setup-command needs a command."],
    [{ runtime: "fast" }, "--runtime is chat or terminal."],
    // A Chat agent takes neither, whatever else is wrong with them: one refusal, not two.
    [{ setupCommand: "pnpm install", runtime: "chat" }, "--setup-command needs a terminal session: leave out --runtime chat."],
    [{ sendDelivery: "terminal", runtime: "chat" }, "--send-delivery needs a terminal session: leave out --runtime chat."],
    [{ sendDelivery: "terminal" }, "--send-delivery is inbox."],
    [{ worktreeSpecified: true, worktree: "fix-12", baseCommit: "" }, "--base-commit needs a commit."],
    [{ worktreeSpecified: true, worktree: "fix-12", branch: "" }, "--branch needs a name."],
    [{ windowLabel: "main" }, "--window-label belongs to dure spawn --reuse."],
    [{ parent: "" }, "--parent needs an agent's name, Agent ID or Session ID."],
    [{ parentWorkspace: "workspace-1" }, "--parent-workspace needs a workspace ID, and --parent SESSION_ID beside it."],
    [{ parent: "session-1", parentWorkspace: "" }, "--parent-workspace needs a workspace ID, and --parent SESSION_ID beside it."],
    [{ noParent: true, parent: "lead" }, "--no-parent goes without --parent and --parent-workspace: give one or the other."],
    [{ noParent: true, parentWorkspace: "workspace-1" }, "--no-parent goes without --parent and --parent-workspace: give one or the other."],
    [{ model: "model 6" },
      "--model takes a model's name: it begins with a letter or digit, then letters, digits and . _ [ ] / : - without spaces, at most 256 characters."],
    [{ model: "--effort" },
      "--model takes a model's name: it begins with a letter or digit, then letters, digits and . _ [ ] / : - without spaces, at most 256 characters."],
    [{ effort: "provider/high" },
      "--effort takes one word: it begins with a letter or digit, then letters, digits and . _ - without spaces, at most 64 characters."],
    [{ notify: "some" }, "--notify is all, attention or none."],
    [{ skipPermissions: true, permissionOverride: "auto_edit" }, "--skip-permissions and --permission-override both choose the approvals: give one."],
    [{ permissionOverride: "everything" }, "--permission-override is require_approvals, auto_edit or bypass_approvals."],
  ])("names the one that is wrong: %j", (opts, said) => {
    expect(problem(opts)).toBe(said);
  });

  it("asks for the task only when no option is wrong", () => {
    expect(problem({}, { prompt: "" })).toBe(`Give the task: ${TASK}`);
    expect(problem({ lead: true }, { prompt: "" })).toBe(`--lead needs the goal: ${TASK}`);
    expect(problem({ lead: true, mergePolicy: "manual" }, { prompt: "" })).toBe("--merge-policy is auto or review.");
  });

  it("names what a bare dure spawn alone can get wrong", () => {
    const spawn = { legacySpawn: true, positionalPrompt: "task" };
    expect(problem({ prompt: "task" }, spawn)).toBe("Give the task once: with --prompt or as text.");
    expect(problem({ agent: "codex", provider: "claude" }, spawn)).toBe("--agent and --provider name different providers: give one.");
    expect(problem({ agent: "codex", provider: "codex" }, spawn)).toBeNull();
  });

  it("checks only typed overrides before run, spawn and preview start work", () => {
    const home = mkdtempSync(join(tmpdir(), "dure-permissions-"));
    cleanups.push(() => rmSync(home, { recursive: true, force: true }));
    const message = "Goose runs commands without asking, unless you changed that in Goose. Leave out --permission-override to start it that way.";
    expect(problem({ provider: "goose", handOff: true })).toBeNull();
    expect(problem({ provider: "goose", permissionOverride: "require_approvals" })).toBe(message);
    expect(problem({ provider: "hermes", permissionOverride: "require_approvals" }))
      .toContain("first run: dure provider-defaults set hermes require_approvals.");
    for (const args of [
      ["run", "--provider", "goose"], ["spawn", "--agent", "goose"],
      ["spawn", "--reuse", "--project", "p", "--name", "existing", "--provider", "goose"],
      ["schedule", "create", "--provider", "goose", "--cron", "0 * * * *"],
      ["provider-defaults", "set", "goose"],
      ["spawn", "preview", "--provider", "goose", "--project", "p", "--name", "worker", "--no-worktree", "--idempotency-key", "key"],
    ]) {
      const task = args[0] === "run" ? ["task"] : args[0] === "provider-defaults" ? [] : ["--prompt", "task"];
      const result = spawnSync(process.execPath, [cli, ...args, "--permission-override", "require_approvals", ...task], {
        encoding: "utf8", env: { PATH: process.env.PATH, HOME: home, DURE_HOME: join(home, "dure"), HMUX_DISCOVERY_ROOT: join(home, "hmux") },
      });
      if (args.includes("--reuse")) {
        expect(result.stderr).toContain("dure spawn --reuse continues an agent that exists, so it takes no --permission-override.");
      } else if (args[0] === "provider-defaults") {
        expect(result.stderr).toContain("Usage: dure provider-defaults set <provider-id> require_approvals|bypass_approvals");
      } else {
        expect(result.stderr, args.join(" ")).toContain(message);
      }
      expect(result.stderr).not.toContain("Retry key:");
      expect(result.status).not.toBe(0);
    }
  });

  it("answers a wrong start with the problem and where the options are, not with the help", () => {
    const home = mkdtempSync(join(tmpdir(), "dure-run-usage-"));
    cleanups.push(() => rmSync(home, { recursive: true, force: true }));
    const result = spawnSync(process.execPath, [cli, "run", "--project", "dure", "--path", "/work/dure", "task"], {
      encoding: "utf8",
      env: { PATH: process.env.PATH, HOME: home, DURE_HOME: join(home, "dure"), HMUX_DISCOVERY_ROOT: join(home, "hmux"), DURE_APP_CHANNEL: "stable" },
    });
    expect(result.status).toBe(1);
    expect(result.stdout).toBe("");
    expect(result.stderr).toBe(`--project and --path both select the project: give one.\n${RUN_OPTIONS_HINT}\n`);
  });
});

describe("what a start says about its parent flags", () => {
  it("takes an agent, a Session with its workspace, or none", () => {
    for (const opts of [{}, { parent: "lead" }, { parent: "session-1", parentWorkspace: "workspace-1" }, { noParent: true }]) {
      expect(runParentProblem(opts), JSON.stringify(opts)).toBeNull();
    }
    expect(runParentProblem({ parentWorkspace: "workspace-1" })).toContain("--parent SESSION_ID");
  });
});

describe("what dure spawn --reuse says about options it can't take", () => {
  const reuse = (opts, positionalPrompt = "") => spawnReuseProblem({ project: "dure", name: "codex-1", ...opts }, { positionalPrompt });

  it("says nothing about an agent it can continue", () => {
    for (const opts of [{}, { prompt: "continue" }, { agent: "codex", provider: "codex" }, { windowLabel: "main", idempotencyKey: "reuse-1" }]) {
      expect(reuse(opts), JSON.stringify(opts)).toBeNull();
    }
    expect(reuse({}, "continue")).toBeNull();
  });

  it("names what is missing, given twice or only for a new agent", () => {
    expect(spawnReuseProblem({ name: "codex-1" }, { positionalPrompt: "" })).toBe("dure spawn --reuse needs --project PROJECT and --name AGENT.");
    expect(spawnReuseProblem({ project: "dure" }, { positionalPrompt: "" })).toBe("dure spawn --reuse needs --project PROJECT and --name AGENT.");
    expect(reuse({ prompt: "continue" }, "continue")).toBe("Give the prompt once: with --prompt or as text.");
    expect(reuse({ agent: "codex", provider: "claude" })).toBe("--agent and --provider name different providers: give one.");
    expect(reuse({ model: "model-6" })).toBe("dure spawn --reuse continues an agent that exists, so it takes no --model.");
    expect(reuse({ spaceSpecified: true, sendDelivery: "inbox", noParent: true }))
      .toBe("dure spawn --reuse continues an agent that exists, so it takes no --space, --send-delivery or --no-parent.");
    for (const [opts, flag] of [
      [{ pathSpecified: true }, "--path"], [{ worktreeSpecified: true }, "--worktree"], [{ worktreeSpecified: true, worktree: false }, "--no-worktree"], [{ baseCommit: "abc123" }, "--base-commit"],
      [{ branch: "fix/12" }, "--branch"], [{ skipPermissions: true }, "--skip-permissions"],
      [{ permissionOverride: "auto_edit" }, "--permission-override"], [{ setupCommand: "pnpm install" }, "--setup-command"],
      [{ runtime: "chat" }, "--runtime"], [{ backendSpecified: true }, "--backend"], [{ account: "work" }, "--account"],
      [{ noRecovery: true }, "--no-recovery"], [{ ephemeral: true }, "--ephemeral"], [{ effort: "high" }, "--effort"],
      [{ parent: "lead" }, "--parent"], [{ parentWorkspace: "workspace-1" }, "--parent-workspace"],
    ]) expect(reuse(opts)).toBe(`dure spawn --reuse continues an agent that exists, so it takes no ${flag}.`);
  });
});
