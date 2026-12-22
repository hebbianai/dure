import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import { BACKEND_COMMANDS } from "../cli/lib/backend-commands-help.mjs";
import { CLIENT_COMMANDS } from "../cli/lib/client-commands-help.mjs";
import { formatCommandRows } from "../cli/lib/command-help.mjs";
import { INTEGRATION_COMMANDS } from "../cli/lib/integration-commands-help.mjs";
import { ORCH_COMMANDS } from "../cli/lib/orchestration-commands-help.mjs";
import { PERF_COMMANDS } from "../cli/lib/perf-commands-help.mjs";
import { PROFILES_COMMANDS } from "../cli/lib/profiles-commands-help.mjs";
import { PROJECTS_COMMANDS } from "../cli/lib/projects-commands-help.mjs";
import { PROVIDER_DEFAULTS_COMMANDS } from "../cli/lib/provider-defaults-commands-help.mjs";
import { SCHEDULE_COMMANDS } from "../cli/lib/schedule-commands-help.mjs";
import { SESSIONS_COMMANDS } from "../cli/lib/sessions-commands-help.mjs";
import { SKILLS_COMMANDS } from "../cli/lib/skills-commands-help.mjs";
import { SPACES_COMMANDS } from "../cli/lib/spaces-commands-help.mjs";
import { WORKFLOW_COMMANDS } from "../cli/lib/workflow-commands-help.mjs";

const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
// A disposable HOME and DURE_HOME, and none of this agent's own DURE_ or
// HMUX_ settings: help reaches no app, backend or Hmux.
const root = mkdtempSync(join(tmpdir(), "dure-command-group-help-"));
const environment = {
  ...Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(DURE|HMUX)_/.test(name))),
  HOME: root,
  USERPROFILE: root,
  DURE_HOME: join(root, ".dure"),
  HMUX_DISCOVERY_ROOT: join(root, "hmux"),
};

afterAll(() => rmSync(root, { recursive: true, force: true }));

function runCli(args) {
  return spawnSync(process.execPath, [cliPath, ...args], { encoding: "utf8", env: environment, timeout: 30_000 });
}

const topLevelHelp = runCli(["--help"]);

// Each group as it is run, whether `dure --help` lists all of its rows or
// some, and a call of each subcommand with arguments it refuses, so it
// answers with its own refusal and reaches nothing: most subcommands print
// their own usage on stderr, a client one says what its request lacks, and
// events-canary prints its JSON refusal on stdout.
const usageOf = (group, name) => group.rows.find((row) => row.name === name).usage[0];
const usageRefusal = (group, code = () => 1) => (name) => ({
  args: [name, "one", "two", "three"],
  code: code(name),
  says: usageOf(group, name),
});
const clientRefusal = (name) => ({ args: [name, "--no-such-option", "--json"], code: 2, says: "invalid_request" });
const orchRefusal = usageRefusal(ORCH_COMMANDS, (name) => (name === "invoke" || name === "tool" ? 2 : 1));
const GROUPS = [
  { group: BACKEND_COMMANDS, words: ["backend"], topLevel: "all", refused: usageRefusal(BACKEND_COMMANDS) },
  { group: PROFILES_COMMANDS, words: ["profiles"], topLevel: "all", refused: usageRefusal(PROFILES_COMMANDS) },
  {
    group: ORCH_COMMANDS,
    words: ["orchestration"],
    topLevel: "all",
    refused: (name) =>
      name === "events-canary"
        ? { args: [name, "one"], code: 2, says: "event_canary_arguments_invalid", stream: "stdout" }
        : orchRefusal(name),
  },
  { group: SPACES_COMMANDS, words: ["spaces"], topLevel: "all", refused: usageRefusal(SPACES_COMMANDS) },
  { group: SESSIONS_COMMANDS, words: ["sessions"], topLevel: "all", refused: usageRefusal(SESSIONS_COMMANDS) },
  { group: SKILLS_COMMANDS, words: ["skills"], topLevel: "all", refused: usageRefusal(SKILLS_COMMANDS, () => 2) },
  {
    group: INTEGRATION_COMMANDS,
    words: ["integration"],
    topLevel: "all",
    refused: (name) =>
      name === "launch"
        ? { args: [name, "--provider", "nosuch"], code: 1, says: "launch-delivered orchestration integration" }
        : usageRefusal(INTEGRATION_COMMANDS)(name),
  },
  { group: WORKFLOW_COMMANDS, words: ["workflow"], topLevel: "all", refused: usageRefusal(WORKFLOW_COMMANDS) },
  { group: PROJECTS_COMMANDS, words: ["projects"], topLevel: "all", refused: usageRefusal(PROJECTS_COMMANDS) },
  { group: SCHEDULE_COMMANDS, words: ["schedule"], topLevel: "all", refused: usageRefusal(SCHEDULE_COMMANDS) },
  { group: PERF_COMMANDS, words: ["perf"], topLevel: "all", refused: usageRefusal(PERF_COMMANDS) },
  {
    group: PROVIDER_DEFAULTS_COMMANDS,
    words: ["provider-defaults"],
    topLevel: "all",
    refused: usageRefusal(PROVIDER_DEFAULTS_COMMANDS),
  },
  { group: CLIENT_COMMANDS, words: ["client"], topLevel: "all", refused: clientRefusal },
  ...Object.entries(CLIENT_COMMANDS.groups).map(([word, group]) => ({
    group,
    words: ["client", word],
    topLevel: word === "host" ? "all" : "some",
    refused: clientRefusal,
  })),
];

/** How many lines of `dure --help` start with the row's first usage line. */
const topLevelMentions = (row) =>
  topLevelHelp.stdout.split("\n").filter((line) => line === `  ${row.usage[0]}` || line.startsWith(`  ${row.usage[0]}  `)).length;

describe.each(GROUPS)("$group.command", ({ group, words, topLevel, refused }) => {
  const listed = group.rows.filter((row) => !row.unlisted);
  const names = [...new Set(group.rows.map((row) => row.name))];

  it("lists each subcommand it runs with the lines dure --help gives it, and leaves unlisted ones out", () => {
    for (const args of [["--help"], ["help"], []]) {
      const result = runCli([...words, ...args]);
      expect(result.status, result.stderr).toBe(0);
      expect(result.stdout.startsWith(`${group.title}\n\nUsage:\n${formatCommandRows(listed)}\n`)).toBe(true);
    }
    expect(topLevelHelp.status).toBe(0);
    for (const row of listed) {
      // Each mention in dure --help is the row's own lines, once.
      const mentions = topLevelMentions(row);
      expect(topLevelHelp.stdout.split(formatCommandRows([row])).length - 1, row.usage[0]).toBe(mentions);
      expect(mentions, row.usage[0]).toBe(topLevel === "all" ? 1 : Math.min(mentions, 1));
    }
    for (const row of group.rows.filter((row) => row.unlisted)) {
      expect(topLevelHelp.stdout).not.toContain(row.usage[0]);
      expect(runCli([...words, "--help"]).stdout).not.toContain(row.usage[0]);
    }
  });

  it.skipIf(!group.groups)("lists every child group's rows, and each note once", () => {
    const { stdout } = runCli([...words, "--help"]);
    const children = Object.values(group.groups ?? {});
    for (const child of children) expect(stdout).toContain(formatCommandRows(child.rows.filter((row) => !row.unlisted)));
    for (const note of new Set([group, ...children].flatMap((each) => each.notes ?? []))) {
      expect(stdout.split(note.text), note.text.slice(0, 60)).toHaveLength(2);
    }
  });

  it.each(names)("%s --help prints its own usage and description", (name) => {
    const rows = group.rows.filter((row) => row.name === name);
    for (const args of [[name, "--help"], [name, "-h"], ["help", name]]) {
      const result = runCli([...words, ...args]);
      expect(result.status, result.stderr).toBe(0);
      expect(result.stdout.startsWith(`Usage:\n${formatCommandRows(rows)}\n`)).toBe(true);
      expect(result.stdout).not.toContain(group.title);
    }
  });

  // A subcommand the table lists but the group doesn't run is refused as unknown.
  it.each(names)("%s runs as its own command", (name) => {
    const { args, code, says, stream = "stderr" } = refused(name);
    const result = runCli([...words, ...args]);
    expect(result.status).toBe(code);
    expect(result[stream]).toContain(says);
    expect(`${result.stdout}${result.stderr}`).not.toContain("Unknown command");
  });

  it("refuses a subcommand it doesn't run, listing those it runs", () => {
    const result = runCli([...words, "no-such-command"]);
    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain(`Unknown command: ${group.command} no-such-command`);
    expect(result.stderr).toContain(formatCommandRows(listed));
  });
});

describe("dure orch", () => {
  it("is dure orchestration, its help and its refusals", () => {
    for (const args of [["--help"], ["status", "--help"], ["help", "tool"], ["no-such-command"]]) {
      const short = runCli(["orch", ...args]);
      const long = runCli(["orchestration", ...args]);
      expect(short.stdout + short.stderr, args.join(" ")).toBe(long.stdout + long.stderr);
      expect(short.status, args.join(" ")).toBe(long.status);
    }
  });

  // The CLI's options may come before the subcommand, as they could before the table.
  it.each([
    { name: "status", args: ["--json", "status", "extra"], code: 1, stream: "stderr", says: usageOf(ORCH_COMMANDS, "status") },
    { name: "invoke", args: ["--backend", "nosuch", "invoke"], code: 2, stream: "stderr", says: usageOf(ORCH_COMMANDS, "invoke") },
    { name: "tool", args: ["--json", "tool"], code: 2, stream: "stderr", says: '"code":"orchestration_usage_invalid"' },
    { name: "events-canary", args: ["--json", "events-canary"], code: 2, stream: "stdout", says: "event_canary_arguments_invalid" },
  ])("runs $name with options before it", ({ args, code, stream, says }) => {
    const result = runCli(["orch", ...args]);
    expect(result.status).toBe(code);
    expect(result[stream]).toContain(says);
    expect(`${result.stdout}${result.stderr}`).not.toContain("Unknown command");
  });

  it.each(["send", "inbox", "check", "ask", "task", "gate", "reset", "dispatch"])(
    "refuses %s, retired with the file mailbox, as retired rather than unknown",
    (name) => {
      const result = runCli(["orch", name]);
      expect(result.status).toBe(1);
      expect(result.stderr).toContain(`orchestration subcommand '${name}' was retired with the file mailbox`);
      expect(result.stderr).not.toContain("Unknown command");
    },
  );
});

// Runs after every case above, in file order.
describe("option-followed --help and dure help <group> (#2100)", () => {
  it("never lets a value-taking option swallow --help or -h", () => {
    for (const args of [
      ["skills", "install", "dure", "--provider", "--help"],
      ["skills", "install", "dure", "--provider", "-h"],
      ["projects", "register", "demo", "--path", "--help"],
      ["integration", "install", "--provider", "--help"],
      ["schedule", "create", "--cron", "--help"],
      ["perf", "report", "--projection", "--help"],
      ["run", "--provider", "--help"],
      ["run", "--cloud", "--env", "--help"],
      ["run", "review this", "--help"],
      ["spawn", "review this", "--provider", "-h"],
    ]) {
      const result = runCli(args);
      expect(result.status, `${args.join(" ")}: ${result.stderr}`).toBe(0);
      expect(result.stdout).toContain("Usage:");
    }
  });

  it("answers dure help <group> and dure help <group> <sub> from the command tables", () => {
    for (const [helpArgs, directArgs] of [
      [["help", "backend"], ["backend", "--help"]],
      [["help", "backend", "repin"], ["backend", "repin", "--help"]],
      [["help", "orch"], ["orchestration", "--help"]],
      [["help", "orch", "status"], ["orchestration", "status", "--help"]],
      [["help", "profiles"], ["profiles", "--help"]],
      [["help", "skills", "install"], ["skills", "install", "--help"]],
      [["help", "integration"], ["integration", "--help"]],
      [["help", "workflow", "delegate"], ["workflow", "delegate", "--help"]],
      [["help", "projects", "register"], ["projects", "register", "--help"]],
      [["help", "schedule", "create"], ["schedule", "create", "--help"]],
      [["help", "perf"], ["perf", "--help"]],
      [["help", "perf", "report"], ["perf", "report", "--help"]],
      [["help", "perf", "summary"], ["perf", "summary", "--help"]],
    ]) {
      const fromHelp = runCli(helpArgs);
      const direct = runCli(directArgs);
      expect(fromHelp.status, helpArgs.join(" ")).toBe(0);
      expect(fromHelp.stdout, helpArgs.join(" ")).toBe(direct.stdout);
    }
  });
});

describe("help and the refusals above", () => {
  it("write nothing under the disposable HOME, DURE_HOME or Hmux discovery root", () => {
    expect(readdirSync(root)).toEqual([]);
  });
});
