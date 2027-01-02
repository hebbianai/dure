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
const agents = [["gemini", "gemini", "@google/gemini-cli"], ["qwen-code", "qwen", "@qwen-code/qwen-code@latest"], ["pi", "pi", "@earendil-works/pi-coding-agent"]];
{ const run = spawnSync("npm.cmd", ["install", "-g", "--prefix", `"${npm}"`, ...agents.map(([, , name]) => name)], { shell: true, encoding: "utf8", timeout: 420_000 }); expect("npm's agents", run.status === 0, run.stderr.slice(-600)); }
say("npm's folder", fs.readdirSync(npm).join(" "));
// A model of our own that says what it was asked, so an agent that is signed in can take its first message.
const asked = [], raw = [], SLOW = 6000;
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
    if (!aside) await pause(SLOW);
    const stream = request.url.includes("stream"); response.writeHead(200, { "Content-Type": stream ? "text/event-stream" : "application/json" }); response.end(stream ? `data: ${JSON.stringify(answer)}\n\n` : JSON.stringify(answer)); return;
  }
  asked.push({ model: body.model, words }); say("the model is asked", { url: request.url, model: body.model, words: words.slice(-300) });
  await pause(SLOW); response.writeHead(200, { "Content-Type": "text/event-stream" });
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
    put(path.join(home, ".gemini", "settings.json"), { security: { auth: { selectedType: "gemini-api-key" }, folderTrust: { enabled: false } }, general: { enableAutoUpdate: false }, privacy: { usageStatisticsEnabled: false }, telemetry: { enabled: false } });
    fs.writeFileSync(path.join(home, ".gemini", ".env"), `GEMINI_API_KEY=fixture-only\nGOOGLE_GEMINI_BASE_URL=${base.slice(0, -3)}\n`);
    const reads = (name) => spawnSync(dure, ["read", name], { encoding: "utf8", env, timeout: 40_000 }).stdout ?? "";
    const quiet = (args, ms = 60_000) => { const run = spawnSync(dure, args, { encoding: "utf8", env, timeout: ms }); if (run.status !== 0) say(`dure ${args.join(" ").slice(0, 200)}`, { status: run.status, out: (run.stdout || "").slice(0, 900), err: (run.stderr || "").slice(0, 900) }); return run; };
    const entry = (name) => { try { return JSON.parse(spawnSync(dure, ["ls", "--json"], { encoding: "utf8", env, timeout: 40_000 }).stdout).sessions.filter((one) => JSON.stringify(one).includes(`"${name}"`) && one.runtime?.generation)[0]; } catch { return undefined; } };
    const state = (name) => { const now = entry(name)?.runtime?.agentRuntimeState; return now ? { activity: now.activity, source: now.source, turns: now.turnCompletedCount, attention: now.attention } : { activity: "none" }; };
    // Follows an agent from here until a turn more has ended, and keeps what changed on the way.
    const follow = async (name, turns, seconds = 60) => { const from = Date.now(), seen = []; for (;;) { const now = state(name), text = JSON.stringify(now); if (seen.at(-1)?.text !== text) seen.push({ ms: Date.now() - from, text, now }); const ended = now.turns >= turns && now.activity === "waiting"; if (ended || Date.now() - from > seconds * 1000) return { ended, worked: seen.some((one) => one.now.activity === "working" && one.now.source === "provider_event"), seen: seen.map((one) => `${one.ms}: ${one.text}`) }; await pause(300); } };
    const start = (name, provider, message, more = []) => quiet(["run", "--path", project, "--provider", provider, "--runtime", "terminal", "--name", name, "--no-parent", "--backend", "local", ...more, message, "--json"], 90_000);
    const extensions = { gemini: path.join(home, ".gemini", "extensions"), "qwen-code": path.join(home, ".qwen", "extensions") };
    const round = async (label, provider, more) => {
      const name = `${provider}-${label}`, run = start(name, provider, `first words of ${name}`, more), one = await follow(name, 1);
      expect(`${name}: Dure sees it work and end its first turn`, run.status === 0 && one.worked && one.ended, one.seen); await see(name);
      const before = state(name).turns ?? 0; quiet(["send", name, `more words for ${name}`]); const two = await follow(name, before + 1);
      expect(`${name}: and again after a message`, two.worked && two.ended, two.seen); if (!two.ended) say(`${name} reads`, reads(name).slice(-1500));
      expect(`${name}: no fault of a hook on the screen`, !/hook.{0,40}(fail|error)|not recognized|without activity/i.test(reads(name)), reads(name).slice(-900));
      return name;
    };
    const part = Number(process.env.PROBE_PART);
    if (part < 3) {
      const provider = ["pi", "qwen-code"][part - 1], name = await round("plain", provider);
      if (extensions[provider]) say(`${provider} extensions`, fs.readdirSync(extensions[provider], { recursive: true }));
      await pause(4000); expect(`${name}: at rest it reads as waiting`, state(name).activity === "waiting", state(name)); quiet(["stop", name, "--yes"]);
    }
    if (part === 1) { // Gemini gets nothing of Dure's, and works as before.
      const run = start("gemini-plain", "gemini", "first words of gemini-plain"), came = await until(60, () => asked.some((one) => one.words.includes("first words of gemini-plain"))); await pause(4000);
      expect("Gemini starts, gets its message and warns of nothing", run.status === 0 && came && !/Skipping extension|dure-lifecycle|without activity/.test(reads("gemini-plain")) && !fs.existsSync(path.join(extensions.gemini, "dure-lifecycle-windows-v1")), { state: state("gemini-plain"), text: reads("gemini-plain").slice(0, 1500) }); await see("gemini"); quiet(["stop", "gemini-plain", "--yes"]);
    }
    if (part === 2) {
      // A project that brings its own node.exe, whose name every hook asks for.
      fs.copyFileSync(path.join(process.env.SystemRoot, "System32", "whoami.exe"), path.join(project, "node.exe"));
      quiet(["stop", await round("planted", "qwen-code"), "--yes"]); fs.rmSync(path.join(project, "node.exe"), { force: true });
    }
    if (part === 3) {
    { // A conversation that goes on in a new start.
      const name = "qwen-code-goes-on"; start(name, "qwen-code", "words to remember"); await follow(name, 1); const id = JSON.stringify(entry(name)).match(/"conversationId":"([^"]+)"/)?.[1]; say("Dure knows the conversation", id ?? "none"); await pause(3000); quiet(["stop", name, "--yes"]); await pause(1500);
      const own = fs.readdirSync(path.join(home, ".qwen"), { recursive: true }).filter((one) => /chats.[0-9a-f-]{36}\.jsonl$/.test(one)).find((one) => fs.readFileSync(path.join(home, ".qwen", one), "utf8").includes("words to remember"))?.match(/([0-9a-f-]{36})\.jsonl$/)[1];
      expect("it is the program's own", own && id === own, { id, own });
      const run = quiet(["runs", "resume", "--conversation", own ?? id, "--provider", "qwen-code", "--new-agent", "--path", project, "--name", "resumed", "--idempotency-key", "works-1", "--confirm-restart", "--json"], 90_000); await until(40, () => reads("resumed").includes("Type your message")); const before = state("resumed").turns ?? 0; quiet(["send", "resumed", "words after the return"]); const seen = await follow("resumed", before + 1);
      expect("resumed, Dure sees it work and end", run.status === 0 && seen.worked && seen.ended, seen.seen); await see("resumed"); quiet(["stop", "resumed", "--yes"]);
    }
    { // Behind a setup command, which the same launcher runs first.
      const name = "qwen-code-setup", run = start(name, "qwen-code", "words after a setup", ["--worktree", name, "--setup-command", "echo SETUP-RAN > setup-ran.txt; echo the setup ran"]), seen = await follow(name, 1, 90);
      const folder = fs.readdirSync(project, { recursive: true }).find((one) => /setup-ran\.txt$/.test(one)); expect("after a setup command Dure sees it work too", run.status === 0 && seen.worked && seen.ended && folder, { folder, seen: seen.seen, text: reads(name).slice(0, 600) }); await see("setup"); quiet(["stop", name, "--yes"]);
    }
    }
    if (part === 4) {
    { // Two that publish the extension at the same moment.
      for (const folder of Object.values(extensions)) fs.rmSync(path.join(folder, "dure-lifecycle-windows-v1"), { recursive: true, force: true });
      const names = ["twin-1", "twin-2", "twin-3"], ends = await Promise.all(names.map((name) => new Promise((done) => { const child = spawn(dure, ["run", "--path", project, "--provider", "qwen-code", "--runtime", "terminal", "--name", name, "--no-parent", "--backend", "local", `words of ${name}`, "--json"], { env, stdio: "ignore" }); child.on("exit", done); })));
      const seen = await Promise.all(names.map((name) => follow(name, 1, 90))); expect("three that start at once are all seen", ends.every((code) => code === 0) && seen.every((one) => one.worked && one.ended), seen.map((one) => one.seen));
      for (const name of names) { if (/without activity/.test(reads(name))) say(`${name} reads`, reads(name).slice(0, 900)); quiet(["stop", name, "--yes"]); }
    }
    { // A changed extension is refused, and the agent starts all the same.
      const file = path.join(extensions["qwen-code"], "dure-lifecycle-windows-v1", "hooks", "hooks.json"); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, "{}");
      const run = start("qwen-code-refused", "qwen-code", "words without reports"), came = await until(60, () => asked.some((one) => one.words.includes("words without reports"))); await pause(3000);
      expect("with a changed extension the agent starts without reports", run.status === 0 && came, { state: state("qwen-code-refused"), text: reads("qwen-code-refused").slice(0, 1500) }); await see("refused"); quiet(["stop", "qwen-code-refused", "--yes"]);
      fs.rmSync(path.join(extensions["qwen-code"], "dure-lifecycle-windows-v1"), { recursive: true, force: true });
    }
    }
  }
} catch (error) { failed += 1; say("WRONG", error.stack.slice(0, 1500)); if (page) await see("wrong").catch(() => {}); }
if (app) say("words of the app at the end", fs.readFileSync(app.errors, "utf8").slice(0, 5000));
cli(["doctor"]); cli(["ls"]);
const logs = path.join(dureHome, "backend", "logs"); for (const name of fs.existsSync(logs) ? fs.readdirSync(logs) : []) say(`log ${name}`, fs.readFileSync(path.join(logs, name), "utf8").slice(0, 4000));
for (const one of fs.existsSync(path.join(home, "probe-raw")) ? fs.readdirSync(path.join(home, "probe-raw")) : []) fs.copyFileSync(path.join(home, "probe-raw", one), path.join(out, one));
say("windows on the desktop", desktopWindows()); say("processes", processes()); say("ended by a fault", events()); say("result", failed ? `WRONG: ${failed}` : "all right"); process.exit(failed ? 1 : 0);
