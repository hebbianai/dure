import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { RUN_FLAGS, SPAWN_FLAGS } from "../cli/lib/agent-run-help.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { classifyMessageArgs, flagTakenAsMessage } from "../cli/lib/message-arguments.mjs";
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
    ["feedback"], ["channel", "post", "notes"],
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

  it("keeps launch suggestions within the options the parser consumes or handles as help", () => {
    for (const flag of new Set([...RUN_FLAGS, ...SPAWN_FLAGS])) {
      if (flag === "--help") continue;
      expect(parseOpts([flag], { run: true }).rest, flag).toEqual([]);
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
