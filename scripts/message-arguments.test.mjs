import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { classifyMessageArgs } from "../cli/lib/message-arguments.mjs";
import { installHmuxStub, runSessionCli } from "./lib/dure-session-test-fixture.mjs";

const roots = [];
afterEach(() => { for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true }); });

describe("message options at the CLI boundary", () => {
  it.each([
    ["notify"], ["send", "worker"], ["send", "--to-client", "worker"],
    ["send", "--to-client", "--parent"], ["send", "--to-client", "--via", "remote", "worker"],
    ["feedback"], ["channel", "post", "notes"], ["run"], ["spawn"],
    ["schedule", "create"], ["schedule", "put"], ["schedules", "create"],
  ])("refuses an option after the message in %j with exit 2", (...command) => {
    const root = mkdtempSync(join(tmpdir(), "dure-message-options-"));
    roots.push(root);
    const hmux = installHmuxStub(root, []);
    for (const separator of [[], ["--"]]) {
      const result = runSessionCli(root, hmux, [...command, ...separator, "수정 완료", "--json"]);
      expect(result.status, result.stderr).toBe(2);
      expect(result.stderr).toContain("--json came after the message; put options before the message or before --");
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
      .toEqual({ outcome: "error", token: "--json" });
    expect(classifyMessageArgs(["hello", "--", "--file"], { options }))
      .toEqual({ outcome: "error", token: "--file" });
  });
});
