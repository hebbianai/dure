import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import { BACKEND_COMMANDS } from "../cli/lib/backend-commands-help.mjs";
import { CLIENT_COMMANDS } from "../cli/lib/client-commands-help.mjs";
import { formatCommandRows } from "../cli/lib/command-help.mjs";
import { PROFILES_COMMANDS } from "../cli/lib/profiles-commands-help.mjs";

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
// answers with its own refusal and reaches nothing: a backend or profiles
// subcommand prints its own usage, a client one says what its request lacks.
const usageOf = (group, name) => group.rows.find((row) => row.name === name).usage[0];
const clientRefusal = (name) => ({ args: [name, "--no-such-option", "--json"], code: 2, says: "invalid_request" });
const GROUPS = [
  {
    group: BACKEND_COMMANDS,
    words: ["backend"],
    topLevel: "all",
    refused: (name) => ({ args: [name, "one", "two", "three"], code: 1, says: usageOf(BACKEND_COMMANDS, name) }),
  },
  {
    group: PROFILES_COMMANDS,
    words: ["profiles"],
    topLevel: "all",
    refused: (name) => ({ args: [name, "one", "two", "three"], code: 1, says: usageOf(PROFILES_COMMANDS, name) }),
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
    const { args, code, says } = refused(name);
    const result = runCli([...words, ...args]);
    expect(result.status).toBe(code);
    expect(result.stderr).toContain(says);
    expect(result.stderr).not.toContain("Unknown command");
  });

  it("refuses a subcommand it doesn't run, listing those it runs", () => {
    const result = runCli([...words, "no-such-command"]);
    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain(`Unknown command: ${group.command} no-such-command`);
    expect(result.stderr).toContain(formatCommandRows(listed));
  });
});

// Runs after every case above, in file order.
describe("help and the refusals above", () => {
  it("write nothing under the disposable HOME, DURE_HOME or Hmux discovery root", () => {
    expect(readdirSync(root)).toEqual([]);
  });
});
