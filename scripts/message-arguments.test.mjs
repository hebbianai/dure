import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { RUN_HELP, SPAWN_USAGE } from "../cli/lib/agent-run-help.mjs";
import { checkedIdempotencyKey, parseLaunchArgs, parseOpts, RUN_OPTIONS, SPAWN_OPTIONS, SPAWN_ACTION_OPTIONS } from "../cli/lib/cli-options.mjs";
import { classifyMessageArgs, flagTakenAsMessage, unknownMessageFlag } from "../cli/lib/message-arguments.mjs";
import { SEND_OPTIONS, SEND_INPUT_OPTIONS, CLIENT_STATUS } from "../cli/lib/send-command.mjs";
import { SEND_HELP } from "../cli/lib/send-help.mjs";
import { installHmuxStub, runSessionCli } from "./lib/dure-session-test-fixture.mjs";

const roots = [];
afterEach(() => { for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true }); });

describe("message options at the CLI boundary", () => {
  it("keeps parsed options after text and refuses them only in literal or closed message grammars", () => {
    const options = { "--project": 1, "--json": 0 };
    const args = ["hello", "--project", "fixture", "--json"];
    expect(classifyMessageArgs(args, { options })).toEqual({ outcome: "ok" });
    expect(classifyMessageArgs(args, { options, literal: true }))
      .toEqual({ outcome: "error", token: "--project" });
    expect(classifyMessageArgs(args, { options, closed: true }))
      .toEqual({ outcome: "error", token: "--project" });
  });

  it.each([
    ["notify"], ["send", "worker"], ["send", "--to-client", "worker"],
    ["send", "--to-client", "--parent"], ["send", "--to-client", "--via", "remote", "worker"],
    ["feedback"], ["run"], ["spawn"],
    ["schedule", "create"], ["schedule", "put"], ["schedules", "create"],
  ])("refuses an option after the message in %j with exit 2", (...command) => {
    const root = mkdtempSync(join(tmpdir(), "dure-message-options-"));
    roots.push(root);
    const hmux = installHmuxStub(root, []);
    for (const message of [["--", "수정 완료"], ["수정 완료", "--"]]) {
      const result = runSessionCli(root, hmux, [...command, ...message, "--json"]);
      expect(result.status, result.stderr).toBe(2);
      expect(result.stderr).toContain("--json came after the message; put options before the message or before --");
    }
  });

  it("says how a server is named where --host is given to a command that takes --backend", () => {
    const named = "Unknown flag --host: a server is named here by its backend profile, as --backend ID. "
      + "dure profiles list shows them.";
    for (const args of [["--host", "db", "run the tests"], ["--host=db", "run the tests"]]) {
      expect(parseLaunchArgs("run", args).error, args.join(" "))
        .toBe(`${named} To use it as text, put it after -- or quote it inside the prompt.`);
    }
    expect(unknownMessageFlag("--host", ["--backend", "--json"], null)).toBe(named);
    // A command with no --backend has no profile to name, nor has one that also writes
    // to another computer, as dure send does; and a near miss is still a typo.
    for (const flags of [["--json"], ["--backend", "--to-client"]]) {
      expect(unknownMessageFlag("--host", flags, "message"))
        .toBe("Unknown flag --host. To use it as text, put it after -- or quote it inside the message.");
    }
    expect(unknownMessageFlag("--bakend", ["--backend", "--json"], "message"))
      .toBe("Unknown flag --bakend. Did you mean --backend? To use it as text, put it after -- or quote it inside the message.");
  });

  it.each([
    ["send", SEND_HELP, [...Object.keys({ ...SEND_OPTIONS, ...SEND_INPUT_OPTIONS }), CLIENT_STATUS]],
    ["run", RUN_HELP, Object.keys(RUN_OPTIONS)],
  ])("names every accepted spelling in dure %s --help", (_, help, flags) => {
    const named = new Set(help.match(/(?<![\w-])--?[a-z][\w-]*/g));
    expect(flags.filter((flag) => !named.has(flag))).toEqual([]);
  });

  it("accepts every option in the help for its launch form", () => {
    // The options now follow the examples, with the legacy spawn forms last.
    const usage = RUN_HELP.split("Usage:\n")[1];
    for (const form of [usage, SPAWN_USAGE].join("\n").split(/\n\s*(?=dure (?:run|spawn)\b)/)) {
      const [, command, action] = form.match(/dure (run|spawn)(?: (preview|apply|status))?/);
      for (const flag of form.match(/(?<![\w-])--?[a-z][\w-]*/g) ?? []) {
        const args = [...(action ? [action] : []), ...(["--reporter", "--with"].includes(flag) ? ["--hand-off"] : []),
          flag, flag === "--issue" ? "123" : "value"];
        const result = parseLaunchArgs(command, args);
        if (flag === "--help" || flag === "-h") {
          expect(result.help, flag).toBe(true);
          continue;
        }
        expect(result.opts?.rest, `${command} ${args.join(" ")}`).toBeDefined();
        expect(result.opts.rest).not.toContain(flag);
      }
    }
  });

  it.each([
    ["run", [], RUN_OPTIONS],
    ["spawn", [], SPAWN_OPTIONS],
    ...Object.entries(SPAWN_ACTION_OPTIONS).map(([action, options]) => ["spawn", [action], options]),
  ])("accepts or refuses every shared parser option for %s %j", (command, prefix, options) => {
    // Include new parseOpts branches even when no launch table lists the flag.
    const shared = [...parseOpts.toString().matchAll(/["'](--?[a-z][\w-]*)["']/g)].map((match) => match[1]);
    expect(shared).toContain("--permission-mode");
    for (const flag of new Set([...shared, ...Object.keys(options)])) {
      const value = flag === "--issue" ? "123" : "value";
      const context = command === "run" && flag === "--reporter" ? ["--hand-off"] : prefix;
      if (command === "run" && flag === "--with") {
        const args = ["--hand-off", "brief", flag];
        expect(parseLaunchArgs(command, [...args, value, "tail"]).opts)
          .toMatchObject({ rest: ["brief"], workers: [value, "tail"] });
        expect(parseLaunchArgs(command, [...args, "--foreign"]).error).toContain("--with CHILD");
        continue;
      }
      const result = parseLaunchArgs(command, [...context, flag, value, "tail"]);
      if (flag === "--help" || flag === "-h") {
        expect(result.help, flag).toBe(true);
      } else if (Object.hasOwn(options, flag)) {
        const values = options[flag];
        expect(result.opts?.rest, flag).toEqual([...prefix, ...[value, "tail"].slice(values)]);
        if (flag === "--issue") {
          expect(parseLaunchArgs(command, [flag, "--foreign"]).error).toBe("--issue needs one positive issue number.");
        } else if (flag === "--reporter") {
          expect(parseLaunchArgs(command, [...context, flag, "--foreign"]).error).toContain("--reporter AGENT");
        } else if (flag === "--idempotency-key") {
          const { opts } = parseLaunchArgs(command, [...prefix, flag, "--foreign"]);
          expect(opts.idempotencyKey).toBe("");
          expect(opts.rest).toEqual([...prefix, "--foreign"]);
          expect(() => checkedIdempotencyKey(opts.idempotencyKey)).toThrow(/nonempty key/);
        } else if (values) {
          expect(parseLaunchArgs(command, [...prefix, flag, "--foreign"]).opts?.rest, flag).toEqual(prefix);
        }
      } else {
        expect(result.error, flag).toMatch(new RegExp(`^(Unknown flag ${flag}\\.|${flag} is an option of dure run)`));
      }
    }
  });

  it("names a flag anywhere in parsed message text before --", () => {
    const flag = (...args) => flagTakenAsMessage(parseOpts(args), 1);
    for (const args of [["worker", "--version"], ["worker", "--version", "--json"], ["worker", "--version", "--"],
      ["worker", "--project", "app", "--version"], ["worker", "--version", "fails"], ["worker", "fix", "--version"],
      ["worker", "--version", "--", "fails"]]) {
      expect(flag(...args), args.join(" ")).toBe("--version");
    }
    expect(flag("worker", "--project", "app", "--help", "me")).toBe("--help");
    for (const args of [["worker"], ["worker", "--", "--version"], ["worker", "--", "--help"], ["worker", "-1"],
      ["worker", "-"], ["worker", "fix --version"], ["worker", "fix", "--", "--version"], ["--worker"]]) {
      expect(flag(...args), args.join(" ")).toBeUndefined();
    }
  });

  it("skips option values and selectors, and checks only exact own argv entries", () => {
    const options = { "--file": 1, "--json": 0 };
    expect(classifyMessageArgs(["--file", "--json", "worker", "hello"], { options, leadingPositionals: 1 }))
      .toEqual({ outcome: "ok" });
    for (const args of [["use --json here"],
      ["--", "-dash", "--foreign", "--json=value"], ["--", "--json"]]) {
      expect(classifyMessageArgs(args, { options })).toEqual({ outcome: "ok" });
    }
    expect(classifyMessageArgs(["--file=path", "--json", "hello"], { options, inlineValues: true }))
      .toEqual({ outcome: "ok" });
    expect(classifyMessageArgs(["--file=path", "--json"], { options }))
      .toEqual({ outcome: "ok" });
    expect(classifyMessageArgs(["hello", "--", "--file"], { options }))
      .toEqual({ outcome: "error", token: "--file" });
  });
});
