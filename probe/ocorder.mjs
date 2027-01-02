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
const agents = [["opencode", "opencode", "opencode-ai"]];
{ const run = spawnSync("npm.cmd", ["install", "-g", "--prefix", `"${npm}"`, ...agents.map(([, , name]) => name)], { shell: true, encoding: "utf8", timeout: 420_000 }); expect("npm's agents", run.status === 0, run.stderr.slice(-600)); }
say("npm's folder", fs.readdirSync(npm).join(" "));
// A model of our own that says what it was asked, so an agent that is signed in can take its first message.
const asked = [];
const model = http.createServer(async (request, response) => {
  let bytes = ""; for await (const chunk of request) bytes += chunk;
  let body = {}; try { body = JSON.parse(bytes); } catch {}
  const words = (body.messages ?? []).filter((m) => m.role === "user").map((m) => typeof m.content === "string" ? m.content : (m.content ?? []).map((c) => c.text ?? "").join("")).join(" | ");
  asked.push({ model: body.model, words }); say("the model is asked", { url: request.url, model: body.model, words: words.slice(-300) });
  response.writeHead(200, { "Content-Type": "text/event-stream" });
  const chunk = (delta) => response.write(`data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model: body.model, choices: [{ index: 0, delta, finish_reason: null }] })}\n\n`);
  if (words.slice(-70).includes("slowly")) { // five seconds of thinking, then two of text
    for (let i = 0; i < 90; i += 1) { chunk({ role: "assistant", reasoning_content: i === 0 ? "**Clarifying user request**\n\n" : `thought ${i} ` + (i % 12 === 0 ? "\n" : "") }); await pause(55); }
    for (let i = 0; i < 40; i += 1) { chunk({ content: `word ${i} ` }); await pause(50); }
  }
  for (const [delta, finish] of [[{ role: "assistant", content: "STANDIN-ANSWER" }, null], [{}, "stop"]]) response.write(`data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model: body.model, choices: [{ index: 0, delta, finish_reason: finish }], usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 } })}\n\n`);
  response.end("data: [DONE]\n\n");
});
await new Promise((r) => model.listen(0, "127.0.0.1", r));
const base = `http://127.0.0.1:${model.address().port}/v1`;
const put = (file, value) => { fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, JSON.stringify(value, null, 2)); };
put(path.join(home, ".qwen", "settings.json"), { $version: 4, ui: { enableFollowupSuggestions: false }, memory: { enableManagedAutoMemory: false, enableManagedAutoDream: false }, security: { auth: { selectedType: "openai" } }, general: { enableAutoUpdate: false }, telemetry: { enabled: false }, model: { name: "standin-qwen" }, env: { OPENAI_API_KEY: "fixture-only", OPENAI_BASE_URL: base, OPENAI_MODEL: "standin-qwen" } });
put(path.join(home, ".pi", "agent", "models.json"), { providers: { fixture: { baseUrl: base, api: "openai-completions", apiKey: "fixture-only", models: [{ id: "standin-pi", name: "standin-pi", contextWindow: 65536, maxTokens: 1024 }] } } });
put(path.join(home, ".pi", "agent", "settings.json"), { defaultProvider: "fixture", defaultModel: "standin-pi" });
put(path.join(home, ".config", "opencode", "opencode.json"), { $schema: "https://opencode.ai/config.json", autoupdate: false, provider: { fixture: { npm: "@ai-sdk/openai-compatible", name: "fixture", options: { baseURL: base, apiKey: "fixture-only" }, models: { "standin-open": { name: "standin-open", reasoning: true, interleaved: { field: "reasoning_content" } } } } }, model: "fixture/standin-open", small_model: "fixture/standin-open" });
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
    cli(["run", "--path", project, "--provider", "opencode", "--runtime", "terminal", "--name", "oc", "--no-parent", "--backend", "local", "say hello", "--json"], 60_000);
    const reads = () => spawnSync(dure, ["read", "oc"], { encoding: "utf8", env, timeout: 40_000 }).stdout ?? "";
    expect("the first message", await until(60, () => asked.some((a) => a.words.includes("say hello"))), reads().slice(-900)); await pause(5000);
      const types = async (name, prompt) => {
        const listed = JSON.parse(spawnSync(dure, ["ls", "--json"], { encoding: "utf8", env, timeout: 40_000 }).stdout).sessions.filter((one) => JSON.stringify(one).includes(`"${name}"`) && one.runtime?.generation);
        if (listed.length !== 1) return { error: `${listed.length} sessions of ${name}` };
        const [one] = listed, at = Date.now();
        const answer = await page.evaluate((request) => window.__TAURI_INTERNALS__.invoke("hmux_initial_agent_prompt", { request }).then((ok) => ({ ok }), (error) => ({ error: typeof error === "string" ? error : JSON.stringify(error) })), { sessionId: one.sessionId, workspaceId: one.workspaceId, expectedFence: one.runtime.generation, prompt });
        return { ms: Date.now() - at, provider: one.provider?.id, ...answer };
      };
    const lost = []; let k = 0;
    const app1 = (text) => types("oc", text), send1 = (text) => cli(["send", "oc", text], 60_000);
    const orders = { "app, then send": [app1, send1], "send, then send": [send1, send1], "app, then app": [app1, app1], "send, then app": [send1, app1] };
    for (let round = 1; round <= 5; round += 1) for (const [name, pair] of Object.entries(orders)) for (const [at, way] of pair.entries()) {
      k += 1; const text = `message number ${k} for opencode.`, before = reads(), began = Date.now();
      const answer = await way(text); const looks = []; for (let l = 0; l < 3; l += 1) looks.push(`-- ${Date.now() - began} ms\n${reads().slice(-700)}`);
      const came = Boolean(await until(12, () => asked.some((a) => a.words.includes(text)))); say(`round ${round} ${name} [${at}]`, `came ${came}`);
      if (!came) { lost.push(`${round} ${name} [${at}]`); say("WRONG the answer to the writer", answer); say("before", before.slice(-700)); say("after", looks.join("\n")); }
      await pause(4000);
    }
    say("lost", lost);
  }
} catch (error) { failed += 1; say("WRONG", error.stack.slice(0, 1500)); if (page) await see("wrong").catch(() => {}); }
if (app) say("words of the app at the end", fs.readFileSync(app.errors, "utf8").slice(0, 5000));
cli(["doctor"]); cli(["ls"]);
const logs = path.join(dureHome, "backend", "logs"); for (const name of fs.existsSync(logs) ? fs.readdirSync(logs) : []) say(`log ${name}`, fs.readFileSync(path.join(logs, name), "utf8").slice(0, 4000));
say("windows on the desktop", desktopWindows()); say("processes", processes()); say("ended by a fault", events()); say("result", failed ? `WRONG: ${failed}` : "all right"); process.exit(failed ? 1 : 0);
