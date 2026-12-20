// A real Codex app-server in a disposable home, with a stand-in for the model behind it: for the daily checks that ask
// a new Codex whether it still does what Dure counts on (codex-permission-settings.mjs, codex-turn-settings.mjs). No
// sign-in, and no one's settings reach it.
import { spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { createInterface } from "node:readline";
import { replyCodexResponse } from "./codex-responses-reply.mjs";

/** A Responses API that answers the next model request with `next`, and any other with a closing message. Each request
 * is kept in `state.requests` with the model and effort it asked for. */
export async function standInModel() {
  const state = { next: undefined, told: "", requests: [] };
  const server = http.createServer((request, response) => {
    let body = "";
    request.on("data", (part) => { body += part; });
    request.on("end", () => {
      const asked = JSON.parse(body || "{}");
      state.requests.push({ model: asked.model ?? null, effort: asked.reasoning?.effort ?? null });
      const scripted = !asked.tools;
      const last = asked.input?.at(-1);
      if (/_output$/u.test(last?.type ?? "")) state.told = typeof last.output === "string" ? last.output : JSON.stringify(last.output);
      const item = state.next?.(scripted) ?? { type: "message", role: "assistant", content: [{ type: "output_text", text: "Done." }] };
      state.next = undefined;
      replyCodexResponse(response, { id: "item-1", ...item });
    });
  });
  await new Promise((resolve) => { server.listen(0, "127.0.0.1", resolve); });
  return { state, port: server.address().port, close: () => server.close() };
}

/** The app-server in a home of its own: no one's settings or sign-in reach it. `settings` are more lines for the top of
 * its config.toml, such as the account's own model. Every notification it sends is kept in `notifications`. */
export async function appServer(executable, home, port, answerMs, settings = []) {
  const codexHome = path.join(home, ".codex");
  for (const folder of [codexHome, path.join(home, "tmp")]) fs.mkdirSync(folder, { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(codexHome, "config.toml"), [
    ...settings, 'model_provider = "stand-in"', "check_for_update_on_startup = false",
    "[model_providers.stand-in]", 'name = "Stand-in"', `base_url = "http://127.0.0.1:${port}/v1"`, 'wire_api = "responses"', "requires_openai_auth = false",
    "[analytics]", "enabled = false", "",
  ].join("\n"));
  const child = spawn(executable, ["app-server", "--listen", "stdio://"], {
    cwd: home, stdio: ["pipe", "pipe", "ignore"],
    env: { PATH: process.env.PATH, HOME: home, CODEX_HOME: codexHome, TMPDIR: path.join(home, "tmp"), LANG: "C.UTF-8" },
  });
  const pending = new Map();
  const waiting = new Set();
  // Each question with the paths that Codex reported before it for the same edit.
  const state = { asked: [], decision: "decline" };
  const edits = new Map();
  let sequence = 0;
  let gone;
  const exited = new Promise((resolve) => {
    const end = (reason) => { gone ??= reason; for (const one of waiting) one(); resolve(); };
    child.on("error", (error) => end(`it could not start: ${error.message}`));
    child.on("exit", () => end("it ended"));
  });
  child.stdin.on("error", () => {});
  const notes = [];
  createInterface({ input: child.stdout }).on("line", (line) => {
    let message;
    try { message = JSON.parse(line); } catch { return; }
    if (message.method && message.id !== undefined) {
      state.asked.push({ method: message.method, paths: edits.get(message.params?.itemId) ?? [] });
      child.stdin.write(`${JSON.stringify({ id: message.id, result: { decision: state.decision } })}\n`);
    } else if (message.method) {
      const item = message.method === "item/started" && message.params.item;
      if (item?.type === "fileChange") edits.set(item.id, item.changes.map((change) => change.path));
      notes.push(message);
    }
    else pending.set(message.id, message);
    for (const one of waiting) one();
  });
  const until = (find, what) => new Promise((resolve, reject) => {
    const look = () => {
      const found = find();
      if (found === undefined && gone === undefined) return;
      clearTimeout(timer);
      waiting.delete(look);
      if (found === undefined) reject(new Error(`${what}: ${gone}`)); else resolve(found);
    };
    const timer = setTimeout(() => { waiting.delete(look); reject(new Error(`${what}: no answer`)); }, answerMs);
    waiting.add(look);
    look();
  });
  const call = async (method, params) => {
    sequence += 1;
    const id = sequence;
    child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    return until(() => pending.get(id), method);
  };
  const close = async () => {
    child.stdin.end();
    const late = [["SIGTERM", 3_000], ["SIGKILL", 6_000]].map(([signal, ms]) => setTimeout(() => child.kill(signal), ms));
    await exited;
    for (const timer of late) clearTimeout(timer);
  };
  try {
    await call("initialize", { clientInfo: { name: "dure-check", title: "Dure", version: "1" }, capabilities: { experimentalApi: false, requestAttestation: false } });
  } catch (error) {
    await close();
    throw error;
  }
  child.stdin.write(`${JSON.stringify({ method: "initialized" })}\n`);
  return {
    state, call, codexHome, notifications: notes,
    turnEnded: (turnId) => until(() => notes.find(({ method, params }) => method === "turn/completed" && params.turn.id === turnId), "turn/completed"),
    close,
  };
}
