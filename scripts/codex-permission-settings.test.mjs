import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { codexPermissionProblems } from "./qa/codex-permission-settings.mjs";

const roots = [];
afterEach(() => { for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true }); });

/** A stand-in for the Codex CLI that takes `policies`, and asks before a patch unless `asks` is false. */
function standInCodex({ policies = ["untrusted", "on-request", "never"], asks = true } = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-codex-settings-"));
  roots.push(root);
  const executable = join(root, "codex");
  writeFileSync(executable, `#!${process.execPath}
const fs = require("node:fs"), path = require("node:path"), http = require("node:http"), readline = require("node:readline");
const policies = ${JSON.stringify(policies)}, args = process.argv.slice(2), policy = args[args.indexOf("--ask-for-approval") + 1];
if (args[0] !== "app-server") {
  if (args.includes("--ask-for-approval") && !policies.includes(policy)) { console.error("error: invalid value '" + policy + "' for '--ask-for-approval <APPROVAL_POLICY>'"); process.exit(2); }
  process.exit(1);
}
const send = (message) => console.log(JSON.stringify(message));
let turns = 0, answered;
readline.createInterface({ input: process.stdin }).on("line", async (line) => {
  const { id, method, params, result } = JSON.parse(line);
  if (!method) return answered(result.decision);
  if (id === undefined) return;
  if (params.approvalPolicy && !policies.includes(params.approvalPolicy)) return send({ id, error: { code: -32600, message: "Invalid request: unknown variant \`" + params.approvalPolicy + "\`" } });
  if (method === "thread/start") return send({ id, result: { thread: { id: "thread-1" } } });
  if (method !== "turn/start") return send({ id, result: {} });
  const turn = { id: "turn-" + (turns += 1) };
  send({ id, result: { turn } });
  const port = /127\\.0\\.0\\.1:(\\d+)/.exec(fs.readFileSync(path.join(process.env.CODEX_HOME, "config.toml"), "utf8"))[1];
  const reply = await new Promise((resolve) => http.request({ port, method: "POST", path: "/v1/responses" }, (response) => { let text = ""; response.on("data", (part) => { text += part; }); response.on("end", () => resolve(text)); }).end(JSON.stringify({ tools: [] })));
  const item = reply.split("\\n").filter((one) => one.startsWith("data: ")).map((one) => JSON.parse(one.slice(6)).item).find(Boolean);
  if (item.name === "apply_patch") {
    const [, change, file] = /(Add|Update|Delete) File: (.+)/.exec(item.input);
    let decision = "accept";
    if (${asks}) { send({ id: 900 + turns, method: "item/fileChange/requestApproval", params: {} }); decision = await new Promise((resolve) => { answered = resolve; }); }
    if (decision === "accept") { if (change === "Delete") fs.rmSync(file); else fs.writeFileSync(file, "new\\n"); }
  }
  send({ method: "turn/completed", params: { turn } });
});
process.stdin.on("end", () => process.exit(0));
`);
  chmodSync(executable, 0o755);
  return { executable, root: join(root, "check") };
}

describe("the check of a real Codex's permission settings (#2569)", () => {
  it("passes a Codex that takes every mode and asks before a patch leaves the workspace", async () => {
    const { executable, root } = standInCodex();
    expect(await codexPermissionProblems(executable, root)).toEqual([]);
  });

  it("names the mode and the value a Codex no longer takes, for a Chat, a running Chat and a terminal", async () => {
    const { executable, root } = standInCodex({ policies: ["untrusted", "never"] });
    expect(await codexPermissionProblems(executable, root)).toEqual([
      "auto_edit: a Chat doesn't start: Invalid request: unknown variant `on-request`",
      "auto_edit: a running Chat can't change to it: Invalid request: unknown variant `on-request`",
      "auto_edit: a terminal agent doesn't start: invalid value 'on-request' for '--ask-for-approval <APPROVAL_POLICY>'",
    ]);
  });

  it("fails unless a patch outside the workspace asks first", async () => {
    const { executable, root } = standInCodex({ asks: false });
    const problems = await codexPermissionProblems(executable, root);
    for (const change of ["add", "change", "delete"]) {
      expect(problems).toContain(`auto_edit: to ${change} a file outside the workspace didn't ask first`);
      expect(problems).toContain(`auto_edit: to ${change} a file outside the workspace left the wrong file after "decline"`);
      expect(problems).not.toContain(`auto_edit: to ${change} a file outside the workspace left the wrong file after "accept"`);
    }
  });

  it("says so when Codex can't be started", async () => {
    const { root } = standInCodex();
    const [problem] = await codexPermissionProblems(join(root, "no-such-codex"), root);
    expect(problem).toMatch(/^The check could not finish: initialize: it could not start: /u);
  });
});
