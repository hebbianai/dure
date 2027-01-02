import { describe, expect, it } from "vitest";
import { RUNS_HELP, RUNS_OPTIONS, collectRunsCommand, parseRunsOptions } from "../cli/lib/runs-command.mjs";
import { RUNS_COMMANDS } from "../cli/lib/runs-commands-help.mjs";
import { commandGroupHelp, formatCommandRows, rowsNamed } from "../cli/lib/command-help.mjs";
import { RUNS_ACTIONS, runsUsage } from "../cli/lib/runs-usage.mjs";

/** What `dure runs ARGS` says when it can't be read; null when it is read. */
async function said(args) {
  let opts;
  try {
    opts = parseRunsOptions(args);
  } catch (error) {
    if (error.code !== "runs_request_invalid") throw error;
    return error.message;
  }
  const report = await collectRunsCommand({
    opts, resolveBackend: async () => ({ error: { code: "no_backend_in_this_test" } }),
    loadRegistry: () => ({ state: "absent", agents: [] }), environment: {}, errorOutput: () => {},
  });
  return report.error?.code === "runs_request_invalid" ? report.error.message : null;
}

describe("a dure runs command that can't be read", () => {
  it.each([
    [["--json"], "dure runs needs an action: list, show, open, resume, switch-account, move, notify, recovery, keep-awake, "
      + "follow-pr, follow-checks, lifecycle, response, rename, handover, compact, review, answer, parent, queue, scope."],
    [["restart", "worker"], "dure runs has no restart. To start an agent again with its conversation: "
      + "dure runs resume AGENT previews, and --confirm-restart does it."],
    [["stop", "worker"], "dure runs has no stop. To end an agent's session and keep the agent: dure stop AGENT."],
    [["remove", "worker"], "dure runs has no remove. To remove an agent for good: dure remove AGENT. "
      + "To end only its session: dure stop AGENT."],
    [["switch", "worker", "chat"], "dure runs has no switch. To change an agent's account: "
      + "dure runs switch-account AGENT --account ACCOUNT. Between Chat and terminal: dure runtime switch AGENT_ID chat|terminal."],
    [["toString", "worker"], "dure runs has no toString. Its actions: list, show, open, resume, switch-account, move, notify, "
      + "recovery, keep-awake, follow-pr, follow-checks, lifecycle, response, rename, handover, compact, review, answer, parent, queue, scope."],
    [["frobnicate", "worker"], "dure runs has no frobnicate. Its actions: list, show, open, resume, switch-account, move, notify, "
      + "recovery, keep-awake, follow-pr, follow-checks, lifecycle, response, rename, handover, compact, review, answer, parent, queue, scope."],
    [["show"], "dure runs show needs an agent: its name, project/name or ID."],
    [["show", "worker", "other"], "dure runs show takes one agent, not 2."],
    [["show", "work\ner"], "An agent's name or ID is 1 to 512 characters and has no control character."],
    [["list", "worker"], "dure runs list takes no agent: dure runs show AGENT shows one."],
    [["list", "--cursor", "not a cursor"], "--cursor takes the nextCursor that dure runs list --json printed."],
    [["open", "worker"], "dure runs open needs the Space for the pane: --space ID|NAME. dure spaces list prints both."],
    [["show", "worker", "--space", "desk"], "--space goes with dure runs open."],
    [["resume"], "dure runs resume needs an agent: its name, project/name or ID."],
    [["resume", "worker", "--new-agent"], "--agent and --new-agent go with dure runs resume --conversation ID --provider ID."],
    [["resume", "worker", "--provider", "claude"], "--provider goes with dure runs resume --conversation ID --provider ID."],
    [["resume", "worker", "--permission-override", "yolo"], "--permission-override takes require_approvals, auto_edit or bypass_approvals."],
    [["resume", "worker", "--timeout", "60"], "--timeout goes with --when-idle."],
    [["resume", "--conversation", "conversation-1"],
      "dure runs resume --conversation needs the provider that owns the conversation: --provider ID, as claude or codex."],
    [["resume", "worker", "--conversation", "conversation-1", "--provider", "claude"],
      "--conversation goes with dure runs resume and names no agent: dure runs resume --conversation ID --provider ID."],
    [["resume", "--conversation", "conversation-1", "--provider", "claude", "--cwd", "/srv/app"],
      "--cwd doesn't go with dure runs resume --conversation."],
    [["resume", "--conversation", "conversation-1", "--provider", "claude", "--anyway"],
      "--anyway doesn't go with dure runs resume --conversation."],
    [["resume", "--conversation", "conversation-1", "--provider", "claude", "--redact"],
      "--redact doesn't go with dure runs resume --conversation."],
    [["resume", "--conversation", "conversation-1", "--provider", "claude", "--new-agent", "--worktree", ""],
      "--path and --worktree take a folder, not an empty word."],
    [["resume", "worker", "--confirm-restart", "--share-conversations"],
      "--share-conversations goes with --confirm-restart and --account, on switch-account or resume --conversation."],
    [["move", "worker"], "dure runs move needs the project to move to: --project PROJECT."],
    [["move", "worker", "--project", "api", "--path", "/srv/api"],
      "dure runs move takes a registered project, --project PROJECT, and no --path or --cwd."],
    [["move", "worker", "--project", "api", "--confirm-restart"],
      "--confirm-restart applies a plan: preview with dure runs move AGENT --project PROJECT, then run the Apply command it returns."],
    [["move", "worker", "--project", "api", "--move-plan", "plan-1"],
      "--move-plan goes with --confirm-restart, as in the Apply command the preview returned."],
    [["switch-account", "worker"], "dure runs switch-account needs the account: --account ACCOUNT|default. dure accounts list shows them."],
    [["switch-account", "worker", "--account", "work", "--when-idle"],
      "--when-idle goes with dure runs switch-account AGENT --account ACCOUNT --confirm-restart."],
    [["switch-account", "worker", "--account", "work", "--confirm-restart", "--when-idle", "--timeout", "0"],
      "--timeout takes 1 to 86400 seconds."],
    [["switch-account", "worker", "--account", "work", "--expected-operation-id", "operation-1"],
      "--expected-operation-id and --expected-revision go together, as in the command a switch returned."],
    [["switch-account", "worker", "--account", "work", "--expected-operation-id", "operation-1", "--expected-revision", "0"],
      "--expected-operation-id and --expected-revision take the operation's ID and its revision, as in the command a switch returned."],
    // Both are right here, so the sentence is about what is missing.
    [["switch-account", "worker", "--expected-operation-id", "operation-1", "--expected-revision", "3"],
      "dure runs switch-account needs the account: --account ACCOUNT|default. dure accounts list shows them."],
    [["show", "worker", "--anyway"], "--anyway goes with dure runs switch-account."],
    [["show", "worker", "--confirm-restart"], "--confirm-restart goes with resume, switch-account and move."],
    [["notify", "worker", "loud"], 'dure runs notify takes all, attention or none, not "loud".'],
    [["keep-awake", "worker", "never"], 'dure runs keep-awake takes on or off, not "never".'],
    [["rename", "worker"], "dure runs rename needs the new name: dure runs rename AGENT NAME."],
    [["rename", "worker", "Phone", "messages"], 'dure runs rename takes the new name as one word: quote it, as "Phone messages".'],
    [["parent", "worker"], "dure runs parent needs one of --parent AGENT, --no-parent or --run-parent."],
    [["parent", "--no-parent"], "dure runs parent needs the agents to put somewhere else: their names or IDs."],
    [["parent", "worker", "--parent", "lead", "--space", "desk"],
      "dure runs parent takes no --space: only --parent AGENT, --no-parent or --run-parent, with --backend and --json."],
    [["show", "worker", "--parent", "lead"], "--parent, --no-parent and --run-parent go with dure runs parent."],
    [["review", "worker", "42", "--reader", "finch", "--anyway"],
      "dure runs review takes no --anyway: only --reader READER, with --backend and --json."],
    [["answer", "17", "yes", "--reader", "finch"], "dure runs answer takes no --reader: only --backend and --json."],
    [["show", "worker", "--reader", "finch"], "--reader goes with dure runs review."],
    [["queue", "list", "--space", "desk"],
      "dure runs queue takes no --space: only --first (with up), --backend and --json."],
    [["show", "worker", "--first"], "--first goes with dure runs queue up."],
    [["list", "--redact"], "--redact goes with dure runs show."],
    [["show", "worker", "--redact", "--json"], "--redact produces redacted text and cannot be combined with --json."],
    [["--space", "desk", "scope", "worker"], "dure runs scope takes no --space."],
    [["--space", "desk", "scope", "worker", "--revision", "1"], "dure runs scope takes no --space."],
    [["--expected-revision", "1", "scope", "set", "worker"], "Put --expected-revision after dure runs scope set."],
    [["--expected-revision", "1", "scope", "set", "worker", "--objective", "Own area"],
      "Put --expected-revision after dure runs scope set."],
    [["-p", "api", "scope", "set", "worker", "--objective", "Own area"], "dure runs scope takes no --project."],
  ])("names what is wrong with dure runs %j", async (args, problem) => {
    expect((await said(args)).split("\n")[0]).toBe(problem);
  });

  it("prints the forms of that action and not the whole help", async () => {
    const message = await said(["resume"]);
    expect(message.split("\n").slice(1)).toEqual([
      "",
      "  dure runs resume <agent> [--permission-override require_approvals|auto_edit|bypass_approvals]",
      "                   [--confirm-restart] [--backend ID] [--json]",
      "  dure runs resume --conversation ID --provider ID [--agent AGENT_ID] [--account ACCOUNT_ID|default]",
      "                   [--confirm-restart [--share-conversations]] [--backend ID] [--json]",
      "  dure runs resume --conversation ID --provider ID --new-agent [--project PROJECT | --path PATH]",
      "                   [--worktree PATH] [--name NAME] [--account ACCOUNT_ID|default]",
      "                   [--idempotency-key KEY] [--confirm-restart] [--backend ID] [--json]",
      "",
      "dure runs --help has the rest.",
    ]);
    expect(RUNS_HELP.length).toBeGreaterThan(20 * message.length);
    // An action the help lists under another name, and one it doesn't have.
    expect(await said(["follow-checks", "worker", "maybe"])).toContain("  dure runs follow-pr <agent> [on|off]");
    expect(await said(["frobnicate", "worker"])).toMatch(/^dure runs has no frobnicate\. Its actions: .*\.\n\ndure runs --help has the rest\.$/);
  });

  it("reads the options as the command keeps them too", () => {
    const words = ["resume", "worker"];
    expect(runsUsage({ rest: words, confirmRestart: true, whenIdle: true }, words).split("\n")[0])
      .toBe("--when-idle goes with dure runs switch-account AGENT --account ACCOUNT --confirm-restart.");
    expect(runsUsage({ rest: ["parent", "worker"] }, ["parent", "worker"]).split("\n")[0])
      .toBe("dure runs parent needs one of --parent AGENT, --no-parent or --run-parent.");
    // A mistake the table doesn't know gets the forms and no false reason.
    expect(runsUsage({ rest: ["show", "worker"] }, ["show", "worker"]).split("\n")[0])
      .toBe("This dure runs show can't be read.");
  });

  it.each([
    [["list"]], [["show", "worker"]], [["show", "worker", "--redact"]], [["show", "worker", "--redact", "--project", "api"]], [["open", "worker", "--space", "desk"]], [["resume", "worker", "--confirm-restart"]],
    [["move", "worker", "--project", "api"]], [["switch-account", "worker", "--account", "work"]],
    [["notify", "worker", "attention"]], [["rename", "worker", "Phone messages"]], [["parent", "worker", "--no-parent"]],
    [["queue", "list"]], [["scope", "worker"]], [["--json", "scope", "worker"]], [["--backend", "team", "scope", "history", "worker"]],
    [["resume", "--conversation", "conversation-1", "--provider", "claude"]],
  ])("reads dure runs %j", async (args) => {
    expect(await said(args)).toBeNull();
  });
});

describe("the help of one runs action", () => {
  const options = {
    list: ["cursor"], show: ["redact", "project"], notify: ["batch"], open: ["space"], review: ["reader"], parent: ["parent", "no-parent", "run-parent"], queue: ["first"],
    scope: ["expected-revision", "idempotency-key"],
    resume: ["permission-override", "confirm-restart", "conversation", "provider", "agent", "account", "share-conversations",
      "new-agent", "project", "path", "worktree", "name", "idempotency-key"],
    move: ["project", "move-plan", "confirm-restart"],
    "switch-account": ["account", "anyway", "confirm-restart", "share-conversations", "when-idle", "timeout",
      "without-background-work", "stop-processes", "expected-operation-id", "expected-revision"],
  };
  const actions = [...RUNS_ACTIONS, "parent", "queue", "scope", "review", "answer"];
  it("covers every spelling the parser reads", () => {
    // --cwd is parsed only to reject changing the workspace during recovery.
    expect(new Set(Object.keys(RUNS_OPTIONS))).toEqual(new Set(["backend", "json", "cwd", ...Object.values(options).flat()]));
    expect(Object.values(RUNS_OPTIONS).flatMap(option => option.short ?? [])).toEqual(["p"]);
  });

  it.each(actions)("prints only the forms, options and notes of %s", (action) => {
    const help = commandGroupHelp(RUNS_COMMANDS, [action, "--help"]);
    const forms = rowsNamed(RUNS_COMMANDS, action);
    expect(forms.length).toBe(({ resume: 3, move: 2, "switch-account": 2, answer: 2, queue: 5, scope: 3 })[action] ?? 1);
    expect(help.startsWith("Usage:\n" + formatCommandRows(forms) + "\n\n")).toBe(true);
    expect(help.split("\n\n")[0].match(/dure runs [a-z-]+/g)).toEqual(forms.map(() => "dure runs " + action));
    expect(help.length + 1).toBeLessThan(6400);
    expect(help.split("\n").at(-1)).toBe("dure runs --help has the rest.");
    const allowed = ["backend", "json", ...(options[action] ?? [])];
    const named = new Set(help.match(/--[a-z-]+/g));
    for (const option of allowed) expect(named).toContain("--" + option);
    for (const option of Object.values(options).flat()) {
      if (!allowed.includes(option)) expect(named).not.toContain("--" + option);
    }
    expect(help.includes("-p ")).toBe(allowed.includes("project"));
    for (const note of RUNS_COMMANDS.notes) {
      expect(help.includes(note.text)).toBe(!note.about || note.about.includes(action));
    }
  });

  it.each([
    ["list", "pullRequests[].source", "one the agent claimed"],
    ["show", "pullRequests[].source", "one the agent claimed"],
    ["switch-account", "Settings → Agents. Busy work is retained",
      "Claude's general limits alone never block a switch because extra usage may cover them.",
      "A stopped agent switches immediately and is checked even with --when-idle."],
    ["handover", "dure runs handover <agent> [--backend ID] [--json]"],
    ["compact", "dure runs compact <agent> [--backend ID] [--json]"],
    ["answer", "answer ID yes [--backend ID]", 'not-yet -- "-'],
  ])("keeps the tested details of the whole help under %s", (action, ...details) => {
    const help = commandGroupHelp(RUNS_COMMANDS, [action, "--help"]).replace(/\s+/g, " ");
    for (const detail of details) expect(help).toContain(detail);
  });

  it("accounts for every form and paragraph of the whole help", () => {
    expect(new Set(RUNS_COMMANDS.rows.map(row => row.name))).toEqual(new Set(actions));
    for (const note of RUNS_COMMANDS.notes) {
      if (!note.about) continue; // A general note appears for every action.
      expect(note.about.length).toBeGreaterThan(0);
      for (const name of note.about) expect(actions).toContain(name);
    }
    expect(RUNS_HELP).toBe(["Usage:\n" + formatCommandRows(RUNS_COMMANDS.rows),
      ...RUNS_COMMANDS.notes.map(note => note.text)].join("\n\n"));
  });
});
