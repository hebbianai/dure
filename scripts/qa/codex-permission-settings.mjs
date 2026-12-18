#!/usr/bin/env node
// Asks a real Codex whether it still takes what Dure sends for each permission mode, and whether auto-edit asks before a
// patch adds, changes or deletes a file outside the workspace (#2569). The list it sends is the one Dure's own tests hold
// the code to, so a value that a new Codex drops fails here and not at a person's launch. No sign-in and no model: a
// stand-in answers Codex's model requests.
//
// usage: codex-permission-settings.mjs [codex executable]   (default: `codex` on PATH)
import { execFile, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const SETTINGS = path.join(repository, "crates/dure-app/testdata/codex-permission-settings-v1.json");
const ANSWER_MS = 20_000;

/** A Responses API that answers the next model request with `next`, and any other with a closing message. */
async function standInModel() {
  const state = { next: undefined };
  const server = http.createServer((request, response) => {
    let body = "";
    request.on("data", (part) => { body += part; });
    request.on("end", () => {
      const scripted = !JSON.parse(body || "{}").tools;
      const item = state.next?.(scripted) ?? { type: "message", role: "assistant", content: [{ type: "output_text", text: "Done." }] };
      state.next = undefined;
      response.writeHead(200, { "content-type": "text/event-stream" });
      for (const [type, data] of [
        ["response.created", { response: { id: "response-1" } }],
        ["response.output_item.done", { item: { id: "item-1", ...item } }],
        ["response.completed", { response: { id: "response-1", usage: { input_tokens: 1, output_tokens: 1, total_tokens: 2 } } }],
      ]) response.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
      response.end();
    });
  });
  await new Promise((resolve) => { server.listen(0, "127.0.0.1", resolve); });
  return { state, port: server.address().port, close: () => server.close() };
}

/** The app-server in a home of its own: no one's settings or sign-in reach it. */
async function appServer(executable, home, port) {
  const codexHome = path.join(home, ".codex");
  for (const folder of [codexHome, path.join(home, "tmp")]) fs.mkdirSync(folder, { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(codexHome, "config.toml"), [
    'model_provider = "stand-in"', "check_for_update_on_startup = false",
    "[model_providers.stand-in]", 'name = "Stand-in"', `base_url = "http://127.0.0.1:${port}/v1"`, 'wire_api = "responses"', "requires_openai_auth = false",
    "[analytics]", "enabled = false", "",
  ].join("\n"));
  const child = spawn(executable, ["app-server", "--listen", "stdio://"], {
    cwd: home, stdio: ["pipe", "pipe", "ignore"],
    env: { PATH: process.env.PATH, HOME: home, CODEX_HOME: codexHome, TMPDIR: path.join(home, "tmp"), LANG: "C.UTF-8" },
  });
  const pending = new Map();
  const waiting = new Set();
  const state = { asked: [], decision: "decline" };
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
      state.asked.push(message.method);
      child.stdin.write(`${JSON.stringify({ id: message.id, result: { decision: state.decision } })}\n`);
    } else if (message.method) notes.push(message);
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
    const timer = setTimeout(() => { waiting.delete(look); reject(new Error(`${what}: no answer`)); }, ANSWER_MS);
    waiting.add(look);
    look();
  });
  const call = async (method, params) => {
    sequence += 1;
    const id = sequence;
    child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    return until(() => pending.get(id), method);
  };
  await call("initialize", { clientInfo: { name: "dure-check", title: "Dure", version: "1" }, capabilities: { experimentalApi: true } });
  child.stdin.write(`${JSON.stringify({ method: "initialized" })}\n`);
  return {
    state, call,
    turnEnded: (turnId) => until(() => notes.find(({ method, params }) => method === "turn/completed" && params.turn.id === turnId), "turn/completed"),
    async close() {
      child.stdin.end();
      const late = setTimeout(() => child.kill(), 3_000);
      await exited;
      clearTimeout(late);
    },
  };
}

/** A patch of one file outside the workspace, with what is in the file before it and after it. */
const OUTSIDE = {
  add: { after: "new\n", patch: (file) => `*** Add File: ${file}\n+new` },
  change: { before: "old\n", after: "new\n", patch: (file) => `*** Update File: ${file}\n@@\n-old\n+new` },
  delete: { before: "old\n", patch: (file) => `*** Delete File: ${file}` },
};

const prompt = (text) => [{ type: "text", text, text_elements: [] }];
const refusal = (reply) => reply.error?.message ?? (reply.result ? undefined : "it answered neither a result nor an error");

/** Whether the terminal launch's arguments parse. Codex checks them before it runs the command after them. */
async function terminalRefusal(executable, home, args) {
  const env = { PATH: process.env.PATH, HOME: home, CODEX_HOME: path.join(home, ".codex") };
  const { stderr } = await promisify(execFile)(executable, [...args, "login", "status"], { env, timeout: ANSWER_MS }).catch((error) => error);
  return /^error: (.+)$/mu.exec(stderr ?? "")?.[1];
}

/**
 * Everything `executable` does otherwise than Dure counts on, as one sentence each; none is the pass. `root` is a new
 * folder of the caller's, outside the temporary folders, which Codex lets auto-edit write to.
 */
export async function codexPermissionProblems(executable, root, { modes } = JSON.parse(fs.readFileSync(SETTINGS, "utf8"))) {
  const problems = [];
  const home = path.join(root, "home");
  const workspace = path.join(root, "workspace");
  const outside = path.join(root, "outside");
  for (const folder of [home, workspace, outside]) fs.mkdirSync(folder, { recursive: true, mode: 0o700 });
  const model = await standInModel();
  let server;
  try {
    server = await appServer(executable, home, model.port);
    for (const [mode, sent] of Object.entries(modes)) {
      const started = await server.call("thread/start", { cwd: workspace, ...sent.thread });
      if (refusal(started)) problems.push(`${mode}: a Chat doesn't start: ${refusal(started)}`);
      const thread = started.result ?? (await server.call("thread/start", { cwd: workspace })).result;
      const turn = await server.call("turn/start", { threadId: thread.thread.id, input: prompt("hello"), ...sent.turn });
      if (refusal(turn)) problems.push(`${mode}: a running Chat can't change to it: ${refusal(turn)}`);
      else await server.turnEnded(turn.result.turn.id);
      const terminal = await terminalRefusal(executable, home, sent.terminal);
      if (terminal) problems.push(`${mode}: a terminal agent doesn't start: ${terminal}`);
      if (mode !== "auto_edit" || refusal(started) || refusal(turn)) continue;
      for (const [change, { before, after, patch }] of Object.entries(OUTSIDE)) for (const decision of ["decline", "accept"]) {
        const file = path.join(outside, `${change}-${decision}.txt`);
        if (before !== undefined) fs.writeFileSync(file, before);
        const text = `*** Begin Patch\n${patch(file)}\n*** End Patch\n`;
        server.state.asked.length = 0;
        server.state.decision = decision;
        // Codex gives its newest models one tool that runs a script, and others the patch tool itself.
        model.state.next = (scripted) => ({
          type: "custom_tool_call", call_id: `call-${change}-${decision}`,
          ...(scripted
            ? { name: "exec", namespace: "functions", input: `await tools.apply_patch(${JSON.stringify(text)});` }
            : { name: "apply_patch", input: text }),
        });
        const patched = await server.call("turn/start", { threadId: thread.thread.id, input: prompt("patch"), ...sent.turn });
        await server.turnEnded(patched.result.turn.id);
        if (!server.state.asked.includes("item/fileChange/requestApproval")) problems.push(`${mode}: to ${change} a file outside the workspace didn't ask first`);
        const found = fs.existsSync(file) ? fs.readFileSync(file, "utf8") : undefined;
        if (found !== (decision === "accept" ? after : before)) problems.push(`${mode}: to ${change} a file outside the workspace left the wrong file after "${decision}"`);
      }
    }
  } catch (error) {
    problems.push(`The check could not finish: ${error.message}`);
  } finally {
    await server?.close();
    model.close();
  }
  return problems;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const executable = process.argv[2] ?? "codex";
  const { stdout } = await promisify(execFile)(executable, ["--version"]);
  const parent = path.join(repository, "output/playwright");
  fs.mkdirSync(parent, { recursive: true });
  const root = fs.mkdtempSync(path.join(parent, "codex-permission-settings-"));
  try {
    const problems = await codexPermissionProblems(executable, root);
    if (problems.length > 0) {
      console.error(`${stdout.trim()} no longer does what Dure counts on:\n${problems.map((one) => `- ${one}`).join("\n")}`);
      process.exitCode = 1;
    } else console.log(`${stdout.trim()} takes every permission mode Dure sends, and in auto-edit it asks first to add, change or delete a file outside the workspace.`);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}
