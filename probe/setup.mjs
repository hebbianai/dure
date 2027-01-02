// Installs the full app on a hosted Windows machine and starts agents after a setup command. Throwaway.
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
const agents = [["qwen-code", "qwen", "@qwen-code/qwen-code@latest"], ["pi", "pi", "@earendil-works/pi-coding-agent"]];
{ const run = spawnSync("npm.cmd", ["install", "-g", "--prefix", `"${npm}"`, ...agents.map(([, , name]) => name)], { shell: true, encoding: "utf8", timeout: 420_000 }); expect("npm's agents", run.status === 0, run.stderr.slice(-600)); }
say("npm's folder", fs.readdirSync(npm).join(" "));
// A model of our own that says what it was asked, so an agent that is signed in can take its first message.
const asked = [];
const model = http.createServer(async (request, response) => {
  let bytes = ""; for await (const chunk of request) bytes += chunk;
  let body = {}; try { body = JSON.parse(bytes); } catch {}
  const words = (body.messages ?? []).filter((m) => m.role === "user").map((m) => typeof m.content === "string" ? m.content : (m.content ?? []).map((c) => c.text ?? "").join("")).join(" | ");
  if (body.contents || request.url.includes(":")) { // the way Gemini asks
    const said = (body.contents ?? []).filter((c) => c.role === "user").map((c) => (c.parts ?? []).map((p) => p.text ?? "").join("")).join(" | ");
    asked.push({ model: "gemini", words: said }); say("Gemini's model is asked", { url: request.url.slice(0, 120), words: said.slice(-200) });
    const answer = { candidates: [{ index: 0, content: { role: "model", parts: [{ text: "STANDIN-ANSWER" }] }, finishReason: "STOP" }], usageMetadata: { promptTokenCount: 10, candidatesTokenCount: 5, totalTokenCount: 15 }, totalTokens: 10 };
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
    const reads = (name) => spawnSync(dure, ["read", name], { encoding: "utf8", env, timeout: 40_000 }).stdout ?? "";
    const quiet = (args, ms = 60_000) => { const run = spawnSync(dure, args, { encoding: "utf8", env, timeout: ms }); say(`dure ${args.join(" ").slice(0, 300)}`, { status: run.status, out: (run.stdout || "").slice(0, 900), err: (run.stderr || "").slice(0, 900) }); return run; };
    const start = (name, provider, setup, message) => quiet(["run", "--path", project, "--provider", provider, "--runtime", "terminal", "--worktree", name, "--setup-command", setup, "--name", name, "--no-parent", "--backend", "local", message, "--json"], 90_000);
    const at = (name) => execFileSync("git", ["worktree", "list", "--porcelain"], { cwd: project, encoding: "utf8" }).split("\n").filter((l) => l.startsWith("worktree ")).map((l) => l.slice(9)).find((l) => l.endsWith(name));
    for (const [provider, program] of agents) {
      const name = `setup-${program}`, message = `say "hello" & goodbye to ${program}`;
      const setup = `echo "setup \\"begins\\" in $PWD"\nfind . -name README.md > found.txt\ntype -P bash find node npm\nnpm --version > version.txt\nread -t 14 typed; echo "typed:[$typed]"\necho setup ends`;
      const run = start(name, provider, setup, message); expect(`${name}: the start is accepted`, run.status === 0, ""); await pause(5000);
      const during = reads(name); expect(`${name}: the setup shows in the terminal`, during.includes('setup "begins" in'), during.slice(-900)); await see(`${name}-during`);
      expect(`${name}: the agent doesn't run yet`, !nodes().split("\n").some((line) => line.startsWith("node.exe") && line.includes("node_modules") && line.toLowerCase().includes(program) && !line.includes("npm-cli.js")), nodes().slice(0, 900));
      const list = quiet(["ls", "--json"]).stdout; say(`${name} in the list during the setup`, JSON.stringify(JSON.parse(list).sessions.filter((one) => JSON.stringify(one).includes(name)).map((one) => ({ state: one.state, runtime: one.runtime?.state, agent: one.agentRuntimeState ?? one.agentState }))).slice(0, 700));
      const arrived = await until(60, () => asked.some((a) => a.model === `standin-${program}` && a.words.includes(message)));
      expect(`${name}: the agent starts after it and gets the whole message`, arrived, reads(name).slice(-900)); await pause(3000); await see(`${name}-after`);
      const folder = at(name); say(`${name} worktree`, folder ?? "none");
      expect(`${name}: the setup worked in the worktree with Git's find`, folder && fs.readFileSync(path.join(folder, "found.txt"), "utf8").includes("./README.md") && /^\d+\./.test(fs.readFileSync(path.join(folder, "version.txt"), "utf8")), folder ? fs.readdirSync(folder).join(" ") : "");
      const second = `the second "message" for ${program}`; quiet(["send", name, second]);
      expect(`${name}: a second message arrives`, await until(40, () => asked.some((a) => a.words.includes(second))), reads(name).slice(-700));
      quiet(["stop", name, "--yes"]);
    }
    { start("setup-fails", "pi", "echo it fails; exit 23", "never asked"); await pause(9000); say("a failed setup in the terminal", reads("setup-fails").slice(-700)); quiet(["ls"]);
      expect("after a failed setup no agent starts", !asked.some((a) => a.words.includes("never asked")) && !nodes().includes("pi-coding-agent"), nodes().slice(0, 700)); await see("setup-fails"); }
    { start("setup-cancel", "pi", "sleep 60 & wait; echo not here", "never asked either"); await pause(5000); quiet(["send-keys", "setup-cancel", "C-c"]); await pause(5000); say("a cancelled setup", reads("setup-cancel").slice(-700)); quiet(["ls"]);
      expect("Ctrl+C ends the setup and no agent starts", !asked.some((a) => a.words.includes("never asked either")) && !nodes().includes("pi-coding-agent"), nodes().slice(0, 700)); await see("setup-cancel");
      expect("nothing of the setup is left", !lib.powershell(`Get-CimInstance Win32_Process | Where-Object { $_.Name -match '^(sleep|bash).exe$' } | ForEach-Object { "$($_.Name) $($_.CommandLine)" }`).includes("sleep"), ""); }
    { const git = "C:\\Program Files\\Git", shells = ["bin\\bash.exe", "usr\\bin\\bash.exe"].map((one) => path.join(git, one)).filter((one) => fs.existsSync(one)); for (const one of shells) fs.renameSync(one, `${one}.away`);
      try { const run = start("setup-nogit", "pi", "echo hi", "never"); expect("without Git's bash the start is refused with the sentence", run.status !== 0 && `${run.stdout}${run.stderr}`.includes("Git for Windows is missing"), ""); expect("and no worktree exists", !at("setup-nogit"), ""); } finally { for (const one of shells) fs.renameSync(`${one}.away`, one); } }
    await page.keyboard.press("Control+,"); await pause(2500); await see("settings");
  }
} catch (error) { failed += 1; say("WRONG", error.stack.slice(0, 1500)); if (page) await see("wrong").catch(() => {}); }
if (app) say("words of the app at the end", fs.readFileSync(app.errors, "utf8").slice(0, 5000));
cli(["doctor"]); cli(["ls"]);
const logs = path.join(dureHome, "backend", "logs"); for (const name of fs.existsSync(logs) ? fs.readdirSync(logs) : []) say(`log ${name}`, fs.readFileSync(path.join(logs, name), "utf8").slice(0, 4000));
say("windows on the desktop", desktopWindows()); say("processes", processes()); say("ended by a fault", events()); say("result", failed ? `WRONG: ${failed}` : "all right"); process.exit(failed ? 1 : 0);
