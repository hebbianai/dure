// Installs the full app on a hosted Windows machine and starts the agents that npm installs. Throwaway.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { pathToFileURL } from "node:url";
const lib = await import(pathToFileURL(path.resolve("scripts/qa/lib/windows-desktop.mjs")));
const out = process.env.PROBE_OUT; fs.mkdirSync(out, { recursive: true });
setTimeout(() => { console.log("## WRONG out of time"); process.exit(3); }, 1_080_000).unref();
const pause = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = 0;
const say = (what, value = "") => console.log(`## ${what}:`, typeof value === "string" ? value : JSON.stringify(value));
const expect = (what, right, seen) => { if (!right) failed += 1; say(`${right ? "ok" : "WRONG"} ${what}`, seen ?? ""); return right; };
const home = process.env.USERPROFILE, dureHome = path.join(home, ".dure"), root = fs.mkdtempSync(path.join(home, "probe "));
const events = () => spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `Get-WinEvent -FilterHashtable @{LogName='Application'; ProviderName='Application Error'} -MaxEvents 5 -ErrorAction SilentlyContinue | ForEach-Object { $_.TimeCreated.ToUniversalTime().ToString('HH:mm:ss') + ' ' + ($_.Message -replace '\\s+', ' ') }`], { encoding: "utf8" }).stdout.slice(0, 2500);
const processes = () => lib.powershell(`Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'dure|hmux|claude' -or ($_.Name -eq 'node.exe' -and $_.ExecutablePath -notmatch 'hostedtool') } | ForEach-Object { "$($_.Name) $($_.ProcessId) parent $($_.ParentProcessId) $($_.ExecutablePath)" }`);

const desktopWindows = () => lib.powershell(`Get-Process | Where-Object { $_.MainWindowHandle -ne 0 } | ForEach-Object { "$($_.Name) $($_.Id) [$($_.MainWindowTitle)] from $($_.StartTime.ToString('HH:mm:ss'))" }`);
say("windows before", desktopWindows());
const { file } = lib.installerIn(process.argv[2]);
let at = Date.now(); execFileSync(file, ["/S"], { timeout: 120_000 }); say("installed ms", String(Date.now() - at));
const project = path.join(home, "a project"); fs.mkdirSync(project); fs.writeFileSync(path.join(project, "README.md"), "hello\n");
for (const args of [["init", "-q", "-b", "main"], ["add", "."], ["-c", "user.name=probe", "-c", "user.email=probe@example.invalid", "commit", "-qm", "first"]]) execFileSync("git", args, { cwd: project });
const npm = path.join(process.env.APPDATA, "npm"); fs.mkdirSync(npm, { recursive: true });
const agents = [["gemini", "gemini", "@google/gemini-cli"], ["qwen-code", "qwen", "@qwen-code/qwen-code@latest"]];
{ const run = spawnSync("npm.cmd", ["install", "-g", "--prefix", `"${npm}"`, ...agents.map(([, , name]) => name)], { shell: true, encoding: "utf8", timeout: 420_000 }); expect("npm's agents", run.status === 0, run.stderr.slice(-600)); }
say("npm's folder", fs.readdirSync(npm).join(" "));
// A model of our own that says what it was asked, so an agent that is signed in can take its first message.
const asked = [], raw = [];
const model = http.createServer(async (request, response) => {
  let bytes = ""; for await (const chunk of request) bytes += chunk;
  let body = {}; try { body = JSON.parse(bytes); } catch {}
  const words = (body.messages ?? []).filter((m) => m.role === "user").map((m) => typeof m.content === "string" ? m.content : (m.content ?? []).map((c) => c.text ?? "").join("")).join(" | ");
  if (body.contents || request.url.includes(":")) { // the way Gemini asks
    // Beside the conversation Gemini asks short questions in JSON: which model, who speaks next.
    const aside = Boolean(body.generationConfig?.responseMimeType?.includes("json") || body.generationConfig?.responseJsonSchema || body.generationConfig?.responseSchema);
    raw.push({ at: Date.now(), url: request.url, aside, contents: body.contents ?? [] });
    const said = (body.contents ?? []).filter((c) => c.role === "user").map((c) => (c.parts ?? []).map((p) => p.text ?? "").join("")).join(" | ");
    asked.push({ model: "gemini", words: said }); 
    const answer = { candidates: [{ index: 0, content: { role: "model", parts: [{ text: aside ? JSON.stringify({ reasoning: "done", next_speaker: "user", model_choice: "flash", complexity_reasoning: "simple", complexity_score: 1 }) : "STANDIN-ANSWER" }] }, finishReason: "STOP" }], usageMetadata: { promptTokenCount: 10, candidatesTokenCount: 5, totalTokenCount: 15 }, totalTokens: 10 };
    const stream = request.url.includes("stream"); response.writeHead(200, { "Content-Type": stream ? "text/event-stream" : "application/json" }); response.end(stream ? `data: ${JSON.stringify(answer)}\n\n` : JSON.stringify(answer)); return;
  }
  asked.push({ model: body.model, words }); say("the model is asked", { url: request.url, model: body.model, words: words.slice(-300) });
  response.writeHead(200, { "Content-Type": "text/event-stream" });
  for (const [delta, finish] of [[{ role: "assistant", content: "STANDIN-ANSWER" }, null], [{}, "stop"]]) response.write(`data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model: body.model, choices: [{ index: 0, delta, finish_reason: finish }], usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 } })}\n\n`);
  response.end("data: [DONE]\n\n");
});
await new Promise((r) => model.listen(0, "127.0.0.1", r));
const base = `http://127.0.0.1:${model.address().port}/v1`;
const put = (file, value) => { fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, JSON.stringify(value, null, 2)); };
put(path.join(home, ".qwen", "settings.json"), { $version: 4, ui: { enableFollowupSuggestions: false }, memory: { enableManagedAutoMemory: false, enableManagedAutoDream: false }, security: { auth: { selectedType: "openai" } }, general: { enableAutoUpdate: false }, telemetry: { enabled: false }, model: { name: "standin-qwen" }, env: { OPENAI_API_KEY: "fixture-only", OPENAI_BASE_URL: base, OPENAI_MODEL: "standin-qwen" } });
put(path.join(home, ".pi", "agent", "models.json"), { providers: { fixture: { baseUrl: base, api: "openai-completions", apiKey: "fixture-only", models: [{ id: "standin-pi", name: "standin-pi", contextWindow: 65536, maxTokens: 1024 }] } } });
put(path.join(home, ".pi", "agent", "settings.json"), { defaultProvider: "fixture", defaultModel: "standin-pi" });
put(path.join(home, ".config", "opencode", "opencode.json"), { $schema: "https://opencode.ai/config.json", autoupdate: false, provider: { fixture: { npm: "@ai-sdk/openai-compatible", name: "fixture", options: { baseURL: base, apiKey: "fixture-only" }, models: { "standin-open": { name: "standin-open" } } } }, model: "fixture/standin-open", small_model: "fixture/standin-open" });
const env = { ...process.env, PATH: `${npm};${process.env.PATH}` };
for (const name of ["GITHUB_ACTIONS", "CI", "NODE_OPTIONS", "HOME", "SHELL"]) delete env[name];
const dure = path.join(home, ".local", "share", "hebbian-ide-cli", "bin", "dure.exe");
const cli = (args, ms = 40_000) => { const from = Date.now(), run = spawnSync(dure, args, { encoding: "utf8", env, timeout: ms }); if (run.status !== 0) failed += 1; say(`${run.status === 0 ? "ok" : "WRONG"} dure ${args.join(" ")}`, { status: run.status, ms: Date.now() - from, out: (run.stdout || "").slice(0, 900), err: (run.stderr || "").slice(0, 700) }); return run; };

let n = 0, app, page;
const words = async () => (await page.evaluate(() => document.body.innerText)).replace(/\n{2,}/g, "\n");
const see = async (name) => { n += 1; await page.screenshot({ path: path.join(out, `${String(n).padStart(2, "0")}-${name}.png`) }).catch((e) => say("shot", e.message)); say(`sees ${name}`, (await words()).slice(0, 1500)); };
const until = async (seconds, look) => { for (const end = Date.now() + seconds * 1000; Date.now() < end; await pause(500)) { const seen = await look(); if (seen) return seen; } };
const open = async (name) => {
  const errors = path.join(root, `${name}-errors.txt`), handle = fs.openSync(errors, "w"), began = Date.now();
  const child = spawn(lib.appProgram, [], { detached: true, stdio: ["ignore", handle, handle], env }); child.unref();
  app = await lib.attach(child.pid); app.errors = errors; page = app.page; say(`${name} window ms`, String(Date.now() - began));
  page.on("console", (m) => { if (m.type() === "error") say("console", m.text().slice(0, 500)); });
  const loaded = await until(60, () => page.evaluate(() => Boolean(window.__TAURI_INTERNALS__) && document.body.innerText.length > 40).catch(() => false)); say(`${name} loaded ms`, `${Date.now() - began} ${loaded}`);
  const ask = () => page.evaluate(() => window.__TAURI_INTERNALS__.invoke("dure_backend_request", { route: { kind: "selected" }, operation: "projects.list", body: { schemaVersion: 1, maxItems: 1 } }).then((answer) => ({ ok: JSON.stringify(answer).slice(0, 200) }), (error) => ({ error: typeof error === "string" ? error : JSON.stringify(error) })));
  let last; const reached = await until(60, async () => { last = await Promise.race([ask(), pause(8000).then(() => ({ error: "no answer in 8 s" }))]).catch((e) => ({ error: e.message.slice(0, 300) })); return last.ok; });
  expect(`${name} reaches its backend`, reached, { ms: Date.now() - began, ...last });
  say(`${name} words of the app`, fs.readFileSync(errors, "utf8").slice(0, 3000));
  return reached;
};
const nodes = () => lib.powershell(`Get-CimInstance Win32_Process | Where-Object { $_.Name -match '^(node|opencode|dure-control-plane).exe$' } | ForEach-Object { "$($_.Name) $($_.ProcessId) parent $($_.ParentProcessId) $($_.CommandLine)" }`);
try {
  const reached = await open("first"); await until(60, () => fs.existsSync(dure));
  expect("the project is registered", cli(["client", "project", "add", project, "--register-backend"]).status === 0, "");
  if (reached) {
    fs.mkdirSync(path.join(home, "probe-raw"), { recursive: true });
    say("gemini", spawnSync("gemini.cmd", ["--version"], { shell: true, encoding: "utf8", env }).stdout.trim());
    put(path.join(home, ".gemini", "settings.json"), { security: { auth: { selectedType: "gemini-api-key" }, folderTrust: { enabled: false } }, general: { enableAutoUpdate: false }, privacy: { usageStatisticsEnabled: false }, telemetry: { enabled: false } });
    fs.writeFileSync(path.join(home, ".gemini", ".env"), `GEMINI_API_KEY=fixture-only\nGOOGLE_GEMINI_BASE_URL=${base.slice(0, -3)}\n`);
    const reads = (name) => spawnSync(dure, ["read", name], { encoding: "utf8", env, timeout: 40_000 }).stdout ?? "";
    const quiet = (args, ms = 60_000) => { const run = spawnSync(dure, args, { encoding: "utf8", env, timeout: ms }); if (run.status !== 0) say(`dure ${args.join(" ").slice(0, 200)}`, { status: run.status, out: (run.stdout || "").slice(0, 900), err: (run.stderr || "").slice(0, 900) }); return run; };
    const entry = (name) => JSON.parse(quiet(["ls", "--json"]).stdout).sessions.filter((one) => JSON.stringify(one).includes(`"${name}"`) && one.runtime?.generation)[0];
    const types = async (name, prompt) => {
      const one = await until(20, () => entry(name)); if (!one) return { error: `no session of ${name}` };
      const at = Date.now(), answer = await page.evaluate((request) => window.__TAURI_INTERNALS__.invoke("hmux_initial_agent_prompt", { request }).then((ok) => ({ ok }), (error) => ({ error: typeof error === "string" ? error : JSON.stringify(error) })), { sessionId: one.sessionId, workspaceId: one.workspaceId, expectedFence: one.runtime.generation, prompt });
      return { ms: Date.now() - at, ...answer };
    };
    const said = (contents, role) => contents.filter((c) => c.role === role).map((c) => (c.parts ?? []).map((p) => p.text ?? "").join(""));
    // A question of the conversation itself: its last words are the message.
    const turns = (message) => raw.filter((one) => !one.aside && said(one.contents, "user").at(-1)?.includes(message));
    say("qwen", spawnSync("qwen.cmd", ["--version"], { shell: true, encoding: "utf8", env }).stdout.trim());
    for (const [name, message] of [["qwen-short", "a short one for qwen"], ["qwen-long", `a long one for qwen, ${"a sentence with several words in it, ".repeat(45)}and its end`], ["qwen-lines", `several lines for qwen\n${"another line of the same message\n".repeat(40)}and the last line`]]) {
      const from = Date.now(), run = quiet(["run", "--path", project, "--provider", "qwen-code", "--runtime", "terminal", "--name", name, "--no-parent", "--backend", "local", message, "--json"], 90_000);
      const here = () => asked.filter((a) => a.words.replace(/\s+/g, " ").includes(message.replace(/\s+/g, " "))); const came = await until(60, () => here().length); await pause(3000);
      expect(`${name}: ${message.length} characters arrive whole`, run.status === 0 && came, { ms: Date.now() - from, asks: here().length, text: came ? "" : reads(name).slice(-1800) }); if (!came) await see(name);
      const second = `a second one for ${name}`; quiet(["send", name, second]); expect(`${name}: a second message by dure send arrives`, await until(40, () => asked.some((a) => a.words.includes(second))), reads(name).slice(-700));
      quiet(["stop", name, "--yes"]);
    }
    // Gemini stores a turn's words by its end: nobody is ended in the middle of one.
    const rests = (name) => until(40, () => { const text = reads(name); return text.includes("Type your message") && !text.includes("esc to cancel"); });
    const first = "the first for gemini"; quiet(["run", "--path", project, "--provider", "gemini", "--runtime", "terminal", "--name", "gready", "--no-parent", "--backend", "local", first, "--json"]);
    expect("the first message reached its model", await until(60, () => turns(first).length), reads("gready").slice(-1200)); await pause(4000); await see("gemini-ready"); expect("nothing foreign stands in Gemini's editor", !reads("gready").includes("ghostty"), reads("gready").slice(-700));
    const sent = [first];
    for (const [name, second, way] of [["typed by the app after the start", 'the second "message" & more', "types"], ["by dure send", "a third one\nwith a second line", "send"]]) {
      const from = Date.now(), given = way === "types" ? await types("gready", second) : quiet(["send", "gready", second]);
      const words = second.split("\n").at(-1), came = await until(40, () => turns(words).length);
      expect(`a message ${name} arrives`, came, { ms: Date.now() - from, given: way === "types" ? given : given.status, text: came ? "" : reads("gready").slice(-900) }); if (came) sent.push(words); expect("its turn ends", await rests("gready"), reads("gready").slice(-700));
    }
    await see("gemini-more");
    const id = JSON.stringify(entry("gready")).match(/"conversationId":"([^"]+)"/)?.[1]; say("conversation in Dure", id ?? "none");
    const chats = fs.readdirSync(path.join(home, ".gemini"), { recursive: true }).filter((one) => /chats.session-.*\.jsonl?$/.test(one)); say("Gemini's files", chats);
    const text = fs.readFileSync(path.join(home, ".gemini", chats[0]), "utf8"), conversation = text.match(/"sessionId":\s*"([^"]+)"/)[1];
    quiet(["stop", "gready", "--yes"]); await pause(2000);
    let whole = 0; const tries = 20, began = Date.now(); let done = 0;
    for (let i = 1; i <= tries && Date.now() - began < 720_000; i += 1) {
      done = i; const name = `again-${i}`, message = `resumed message number ${String(i).padStart(2, "0")}`, from = Date.now();
      const run = quiet(["runs", "resume", "--conversation", conversation, "--provider", "gemini", "--new-agent", "--path", project, "--name", name, "--idempotency-key", `gem-${i}`, "--confirm-restart", "--json"], 90_000); if (i < 3) say(`resume ${i} says`, { status: run.status, out: (run.stdout || "").slice(0, 1500), err: (run.stderr || "").slice(0, 900) });
      const given = await types(name, message), came = await until(45, () => turns(message).length); const rested = await rests(name); await pause(500);
      const all = turns(message), users = all.length ? said(all[0].contents, "user") : [], missing = sent.filter((one) => !users.some((u) => u.includes(one))), times = users.filter((u) => u.includes(message)).length;
      const right = run.status === 0 && came && rested && !missing.length && times === 1; if (right) { whole += 1; sent.push(message); }
      expect(`resume ${i}`, right, { ms: Date.now() - from, given, asks: all.length, users: users.length, missing, times, rested: Boolean(rested), text: right ? "" : reads(name).slice(-1500) });
      if (!right || i === 1 || i === tries) await see(`resume-${i}`);
      quiet(["stop", name, "--yes"]); await pause(700); if (i === 3 && !whole) break;
    }
    { // A start that takes longer than the sender waits: Gemini asks whether it may trust the folder.
      const settings = path.join(home, ".gemini", "settings.json"), all = JSON.parse(fs.readFileSync(settings, "utf8")); all.security.folderTrust = { enabled: true }; put(settings, all);
      const message = "the message that had to wait", run = quiet(["runs", "resume", "--conversation", conversation, "--provider", "gemini", "--new-agent", "--path", project, "--name", "waits", "--idempotency-key", "gem-waits", "--confirm-restart", "--json"], 90_000);
      expect("the resumed start asks about the folder", run.status === 0 && await until(40, () => reads("waits").includes("Do you trust")), reads("waits").slice(-900));
      const given = await types("waits", message); await pause(40_000); expect("the message waits behind the question", !turns(message).length && !given.error, given); await see("waits");
      quiet(["send-keys", "waits", "Enter", "--ignore-draft", "--json"]); const came = await until(60, () => turns(message).length), rested = await rests("waits"), turn = turns(message); await pause(4000);
      const users = turn.length ? said(turn[0].contents, "user") : [], missing = sent.filter((one) => !users.some((u) => u.includes(one)));
      expect("answered, it gets the history and its message once", came && rested && turns(message).length === 1 && !missing.length && users.filter((u) => u.includes(message)).length === 1, { asks: turn.length, users: users.length, missing, text: reads("waits").slice(-1200) }); await see("waited"); quiet(["stop", "waits", "--yes"]);
    }
    expect("every resumed start kept the history and got its message once", whole === done && done === tries, `${whole} of ${done}`);
  }
} catch (error) { failed += 1; say("WRONG", error.stack.slice(0, 1500)); if (page) await see("wrong").catch(() => {}); }
if (app) say("words of the app at the end", fs.readFileSync(app.errors, "utf8").slice(0, 5000));
cli(["doctor"]); cli(["ls"]);
const logs = path.join(dureHome, "backend", "logs"); for (const name of fs.existsSync(logs) ? fs.readdirSync(logs) : []) say(`log ${name}`, fs.readFileSync(path.join(logs, name), "utf8").slice(0, 4000));
for (const one of fs.existsSync(path.join(home, "probe-raw")) ? fs.readdirSync(path.join(home, "probe-raw")) : []) fs.copyFileSync(path.join(home, "probe-raw", one), path.join(out, one));
say("windows on the desktop", desktopWindows()); say("processes", processes()); say("ended by a fault", events()); say("result", failed ? `WRONG: ${failed}` : "all right"); process.exit(failed ? 1 : 0);
