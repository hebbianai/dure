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
const agents = [["gemini", "gemini", "@google/gemini-cli"], ["qwen-code", "qwen", "@qwen-code/qwen-code@latest"], ["pi", "pi", "@earendil-works/pi-coding-agent"], ["opencode", "opencode", "opencode-ai"]];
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
    for (const [provider, program] of agents) {
      const message = `say "hello" & goodbye to ${program}`;
      const run = cli(["run", "--path", project, "--provider", provider, "--runtime", "terminal", "--name", `npm-${program}`, "--no-parent", "--backend", "local", message, "--json"], 60_000);
      await pause(12_000);
      const list = nodes(), mine = list.split("\n").filter((line) => line.includes("node_modules") && !line.includes("npm-cli.js") && !line.includes("probe/npm.mjs") && line.toLowerCase().includes(program));
      expect(`${provider} runs from npm's package`, mine.length > 0, mine.join(" | ").slice(0, 700));
      if (program === "gemini") expect("gemini is started with the whole first message", mine.some((line) => line.includes('--prompt-interactive "' + message.replaceAll('"', '\\"') + '"')), mine.map((line) => line.slice(-200)).join(" | "));
      cli(["read", `npm-${program}`]);
      await see(program);
      if (["qwen", "pi"].includes(program)) {
        expect(`${program}'s first message reached its model`, asked.some((a) => a.model === `standin-${program}` && a.words.includes(message)), asked.length + " questions");
        const text = spawnSync(dure, ["read", `npm-${program}`], { encoding: "utf8", env, timeout: 40_000 }).stdout ?? "";
        expect(`${program}'s answer stands in its terminal`, text.includes("STANDIN-ANSWER"), text.slice(-700));
      }
      const reads = (name = `npm-${program}`) => spawnSync(dure, ["read", name], { encoding: "utf8", env, timeout: 40_000 }).stdout ?? "";
      // What Dure types by itself after a start: the way of a workflow's task and of the note after a change of account.
      const types = async (name, prompt) => {
        const listed = JSON.parse(spawnSync(dure, ["ls", "--json"], { encoding: "utf8", env, timeout: 40_000 }).stdout).sessions.filter((one) => JSON.stringify(one).includes(`"${name}"`) && one.runtime?.generation);
        if (listed.length !== 1) return { error: `${listed.length} sessions of ${name}` };
        const [one] = listed, at = Date.now();
        const answer = await page.evaluate((request) => window.__TAURI_INTERNALS__.invoke("hmux_initial_agent_prompt", { request }).then((ok) => ({ ok }), (error) => ({ error: typeof error === "string" ? error : JSON.stringify(error) })), { sessionId: one.sessionId, workspaceId: one.workspaceId, expectedFence: one.runtime.generation, prompt });
        return { ms: Date.now() - at, provider: one.provider?.id, ...answer };
      };
      if (["qwen", "pi", "opencode"].includes(program)) {
        const next = `the second "message" & more for ${program}`, before = asked.length;
        const typed = await types(`npm-${program}`, next);
        expect(`${program}: Dure types the second message`, Boolean(typed.ok), typed);
        const seen = await until(30, () => program === "opencode" ? reads().includes(next) : asked.slice(before).some((a) => a.words.includes(next)));
        expect(`${program}'s second message arrives whole`, seen, reads().slice(-900)); await pause(4000); await see(`${program}-second`);
        const third = `a third one for ${program}`, sent = cli(["send", `npm-${program}`, third], 60_000);
        const there = await until(30, () => program === "opencode" ? reads().includes(third) : asked.some((a) => a.words.includes(third)));
        expect(`${program}'s third message, by dure send, arrives`, sent.status === 0 && there, reads().slice(-700)); await see(`${program}-third`);
        // Typed as early as can be, while the agent still starts with its first message.
        cli(["run", "--path", project, "--provider", provider, "--runtime", "terminal", "--name", `early-${program}`, "--no-parent", "--backend", "local", "the first of two", "--json"], 60_000);
        const early = `an early one for ${program}`, first = await types(`early-${program}`, early);
        const came = await until(40, () => program === "opencode" ? reads(`early-${program}`).includes(early) : asked.some((a) => a.words.includes(early)));
        expect(`${program}: a message right after the start arrives whole`, first.ok && came, { first, text: reads(`early-${program}`).slice(-700) }); await see(`${program}-early`);
        cli(["stop", `early-${program}`, "--yes"]);
      } else {
        const next = "must not be typed into a question";
        say(`${program}: typing while it asks for a sign-in`, await types(`npm-${program}`, next));
        const text = reads(); expect(`${program}'s question didn't get the message`, !text.includes(next), text.slice(-900)); await see(`${program}-question`);
        // Signed in with a made-up key, so its real editor stands there.
        put(path.join(home, ".gemini", "settings.json"), { security: { auth: { selectedType: "gemini-api-key" }, folderTrust: { enabled: false } }, general: { enableAutoUpdate: false }, privacy: { usageStatisticsEnabled: false }, telemetry: { enabled: false } });
        fs.writeFileSync(path.join(home, ".gemini", ".env"), `GEMINI_API_KEY=fixture-only\nGOOGLE_GEMINI_BASE_URL=${base.slice(0, -3)}\n`);
        cli(["run", "--path", project, "--provider", "gemini", "--runtime", "terminal", "--name", "gready", "--no-parent", "--backend", "local", "the first for gemini", "--json"], 60_000);
        expect("ready gemini's first message reached its model", await until(60, () => asked.some((a) => a.words.includes("the first for gemini"))), reads("gready").slice(-1500)); await pause(4000); await see("gemini-ready");
        const second = 'the second "message" & more for gemini', given = await types("gready", second);
        // Gemini would keep it unsent (#5026), so nothing may be typed.
        expect("ready gemini: the second message is held back", !given.ok, given); await pause(3000);
        expect("ready gemini's editor stays empty", !reads("gready").includes("the second"), reads("gready").slice(-900)); await see("gemini-held");
        cli(["stop", "gready", "--yes"]);
      }
      cli(["stop", `npm-${program}`, "--yes"]);
      await pause(3000);
      expect(`${provider} ended`, !nodes().split("\n").some((line) => line.includes("node_modules") && !line.includes("npm-cli.js") && line.toLowerCase().includes(program)), "");
    }
    for (const provider of ["opencode", "pi"]) { cli(["run", "--path", project, "--provider", provider, "--runtime", "chat", "--name", `chat-${provider}`, "--no-parent", "--backend", "local", "say hello"], 60_000); await pause(6000); cli(["read", `chat-${provider}`]); say(`chat ${provider}`, nodes().slice(0, 1500)); }
    await page.keyboard.press("Control+,"); await pause(2500); await see("settings");
  }
} catch (error) { failed += 1; say("WRONG", error.stack.slice(0, 1500)); if (page) await see("wrong").catch(() => {}); }
if (app) say("words of the app at the end", fs.readFileSync(app.errors, "utf8").slice(0, 5000));
cli(["doctor"]); cli(["ls"]);
const logs = path.join(dureHome, "backend", "logs"); for (const name of fs.existsSync(logs) ? fs.readdirSync(logs) : []) say(`log ${name}`, fs.readFileSync(path.join(logs, name), "utf8").slice(0, 4000));
say("windows on the desktop", desktopWindows()); say("processes", processes()); say("ended by a fault", events()); say("result", failed ? `WRONG: ${failed}` : "all right"); process.exit(failed ? 1 : 0);
