import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { codexTurnSettingsProblems } from "./qa/codex-turn-settings.mjs";

const roots = [];
afterEach(() => { for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true }); });

/** A stand-in for Codex's app-server. Each turn runs at what its `turn/start` names, unless `obeys` is false, when it
 * runs at the thread's model alone. It confirms the turn by `thread/settings/updated` (`confirms`: "match", "wrong",
 * "first" for the first turn alone, or "never") and records it in its rollout unless `records` is false. With `writesConfig` a turn's model lands in the
 * account's config.toml. */
function standInCodex({ obeys = true, confirms = "match", records = true, writesConfig = false } = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-codex-turn-settings-"));
  roots.push(root);
  const executable = join(root, "codex");
  writeFileSync(executable, `#!${process.execPath}
const fs = require("node:fs"), path = require("node:path"), http = require("node:http"), readline = require("node:readline");
const send = (message) => console.log(JSON.stringify(message));
const config = path.join(process.env.CODEX_HOME, "config.toml");
const rollout = path.join(process.env.CODEX_HOME, "sessions", "2026", "12", "20", "rollout-2026-12-20-thread-1.jsonl");
let thread = {}, current = {}, turns = 0;
readline.createInterface({ input: process.stdin }).on("line", async (line) => {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) return;
  if (method === "thread/start") { thread = { model: params.model ?? null, effort: null }; current = { ...thread }; return send({ id, result: { thread: { id: "thread-1" } } }); }
  if (method !== "turn/start") return send({ id, result: {} });
  if (${obeys}) current = { model: params.model ?? current.model, effort: params.effort ?? current.effort };
  const turn = { id: "turn-" + (turns += 1) };
  send({ id, result: { turn } });
  if (${JSON.stringify(confirms)} !== "never" && (${JSON.stringify(confirms)} !== "first" || turns === 1)) send({ method: "thread/settings/updated", params: { threadId: "thread-1", threadSettings: ${JSON.stringify(confirms)} === "wrong" ? { model: "gpt-other", effort: "minimal" } : current } });
  if (${records}) { fs.mkdirSync(path.dirname(rollout), { recursive: true }); fs.appendFileSync(rollout, JSON.stringify({ type: "turn_context", payload: current }) + "\\n"); }
  if (${writesConfig}) fs.appendFileSync(config, "model = " + JSON.stringify(current.model) + "\\n");
  const port = /127\\.0\\.0\\.1:(\\d+)/.exec(fs.readFileSync(config, "utf8"))[1];
  await new Promise((resolve) => http.request({ port, method: "POST", path: "/v1/responses" }, (response) => { response.resume(); response.on("end", resolve); })
    .end(JSON.stringify({ model: current.model, reasoning: current.effort ? { effort: current.effort } : undefined, tools: [] })));
  send({ method: "turn/completed", params: { turn } });
});
process.stdin.on("end", () => process.exit(0));
`);
  chmodSync(executable, 0o755);
  return { executable, root: join(root, "check") };
}

describe("the check of a real Codex's turn settings (#2718)", () => {
  it("passes a Codex that runs each turn at what it names, confirms it and leaves the account's config alone", async () => {
    const { executable, root } = standInCodex();
    expect(await codexTurnSettingsProblems(executable, root)).toEqual([]);
  });

  it("passes a Codex that confirms a turn only in its rollout, as 0.128 does", async () => {
    const { executable, root } = standInCodex({ confirms: "never" });
    expect(await codexTurnSettingsProblems(executable, root)).toEqual([]);
  });

  it("fails a Codex that keeps the thread's model and effort when a turn names others", async () => {
    const { executable, root } = standInCodex({ obeys: false });
    expect(await codexTurnSettingsProblems(executable, root)).toEqual([
      "The Chat's first turn asked the model for gpt-5.5 at no effort, not the gpt-5.5 at low it named",
      "The Chat's first turn was confirmed by thread/settings/updated as gpt-5.5 at no effort, not gpt-5.5 at low",
      "The Chat's first turn is recorded in Codex's rollout as gpt-5.5 at no effort, not gpt-5.5 at low",
      "A turn after a pick of another model and effort asked the model for gpt-5.5 at no effort, not the gpt-5.4 at high it named",
      "A turn after a pick of another model and effort was confirmed by thread/settings/updated as gpt-5.5 at no effort, not gpt-5.4 at high",
      "A turn after a pick of another model and effort is recorded in Codex's rollout as gpt-5.5 at no effort, not gpt-5.4 at high",
    ]);
  });

  it("fails a Codex that confirms a pick as something else", async () => {
    const { executable, root } = standInCodex({ confirms: "wrong" });
    expect(await codexTurnSettingsProblems(executable, root)).toEqual([
      "The Chat's first turn was confirmed by thread/settings/updated as gpt-other at minimal, not gpt-5.5 at low",
      "A turn after a pick of another model and effort was confirmed by thread/settings/updated as gpt-other at minimal, not gpt-5.4 at high",
    ]);
  });

  it("fails a Codex that stops confirming a pick by thread/settings/updated", async () => {
    const { executable, root } = standInCodex({ confirms: "first" });
    expect(await codexTurnSettingsProblems(executable, root)).toEqual([
      "A turn after a pick of another model and effort was not confirmed by thread/settings/updated, which Codex sent for the turn before it",
    ]);
  });

  it("fails a Codex that records no turn in its rollout", async () => {
    const { executable, root } = standInCodex({ records: false });
    expect(await codexTurnSettingsProblems(executable, root)).toEqual([
      "The Chat's first turn left no turn_context in Codex's rollout, by which Dure confirms a pick",
      "A turn after a pick of another model and effort left no turn_context in Codex's rollout, by which Dure confirms a pick",
    ]);
  });

  it("fails a Codex that saves a turn's model to the account's config", async () => {
    const { executable, root } = standInCodex({ writesConfig: true });
    expect(await codexTurnSettingsProblems(executable, root)).toEqual([
      "A turn's model and effort changed the account's config.toml, which a pick for one Chat must leave alone",
    ]);
  });
});
