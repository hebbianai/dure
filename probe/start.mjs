// Installs the full app on a hosted Windows machine and works with an agent in Work, as a person does. Throwaway.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
const lib = await import(pathToFileURL(path.resolve("scripts/qa/lib/windows-desktop.mjs")));
const out = process.env.PROBE_OUT; fs.mkdirSync(out, { recursive: true });
setTimeout(() => { console.log("## WRONG out of time"); process.exit(3); }, 560_000).unref();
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
{ const run = spawnSync("npm.cmd", ["install", "-g", "--prefix", `"${npm}"`, "@anthropic-ai/claude-code"], { shell: true, encoding: "utf8", timeout: 150_000 }); expect("npm's Claude", run.status === 0, run.stderr.slice(-300)); }
spawn(process.execPath, ["probe/standin.mjs", root, home, project], { stdio: ["ignore", "inherit", "inherit"], env: { ...process.env, PATH: `${process.env.PATH};C:\\Program Files\\Git\\usr\\bin` } });
for (let i = 0; i < 150 && !fs.existsSync(path.join(root, "standin.json")); i += 1) await pause(100);
const env = { ...process.env, PATH: `${npm};${process.env.PATH}`, ...JSON.parse(fs.readFileSync(path.join(root, "standin.json"), "utf8")), DISABLE_AUTOUPDATER: "1", CLAUDE_CODE_MAX_RETRIES: "0" };
for (const name of ["GITHUB_ACTIONS", "CI", "NODE_OPTIONS", "HOME", "SHELL"]) delete env[name];
const dure = path.join(home, ".local", "share", "hebbian-ide-cli", "bin", "dure.exe");
const cli = (args, ms = 40_000) => { const from = Date.now(), run = spawnSync(dure, args, { encoding: "utf8", env, timeout: ms }); say(`${run.status === 0 ? "ok" : "WRONG"} dure ${args.join(" ")}`, { status: run.status, ms: Date.now() - from, out: (run.stdout || "").slice(0, 900), err: (run.stderr || "").slice(0, 700) }); return run; };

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
const talk = async (id, words, seconds) => { let last = ""; const at = Date.now(); const seen = await until(seconds, () => { const run = spawnSync(dure, ["transcript", id], { encoding: "utf8", env, timeout: 30_000 }); last = `${run.stdout ?? ""}${run.stderr ?? ""}`; return words(last); }); return { seen: Boolean(seen), ms: Date.now() - at, last: last.slice(-700) }; };
const programs = () => JSON.parse(lib.powershell(`ConvertTo-Json -Compress @(Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'dure|hmux|claude|node' } | Select-Object Name,ProcessId,ParentProcessId,CommandLine)`) || "[]").filter((p) => !/hostedtool|probe.standin|probe.chat/.test(p.CommandLine ?? ""));
const count = (text, what) => text.split(what).length - 1;
const details = () => { const all = JSON.parse(lib.powershell(`ConvertTo-Json -Compress @(Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'dure|hmux|claude|node|tar' } | Select-Object Name,ProcessId,ParentProcessId,CommandLine,ThreadCount,UserModeTime,KernelModeTime)`) || "[]"); return all.filter((p) => !/hostedtool|probe/.test(p.CommandLine ?? "")).map((p) => `${p.Name} ${p.ProcessId} parent ${p.ParentProcessId} cpu ${Math.round((Number(p.UserModeTime) + Number(p.KernelModeTime)) / 10000)} ms threads ${p.ThreadCount} ${(p.CommandLine ?? "").slice(-160)}`).join("\n"); };
const files = (folder, depth = 0) => { let found = []; try { for (const entry of fs.readdirSync(folder, { withFileTypes: true })) { const at = path.join(folder, entry.name); if (entry.isDirectory()) found = found.concat(depth < 7 ? files(at, depth + 1) : []); else if (/provision|claude|relay|host/i.test(at)) { const stat = fs.statSync(at); found.push(`${stat.size} ${stat.mtime.toISOString().slice(11)} ${at.slice(dureHome.length)}`); } } } catch (e) { found.push(`${folder}: ${e.code}`); } return found; };
const debuggers = ["C:\\Program Files (x86)\\Windows Kits\\10\\Debuggers\\x64\\cdb.exe", "C:\\Program Files\\Windows Kits\\10\\Debuggers\\x64\\cdb.exe"];
const stacks = (pid) => { const cdb = debuggers.find((f) => fs.existsSync(f)); if (!cdb) return "no cdb"; const run = spawnSync(cdb, ["-pv", "-p", String(pid), "-y", "srv*C:\\symbols*https://msdl.microsoft.com/download/symbols", "-c", ".lines; ~*kc 22; q"], { encoding: "utf8", timeout: 90_000, maxBuffer: 1 << 26 }); return `${run.stdout ?? ""}${run.stderr ?? ""}`.split("\n").filter((l) => !/ModLoad|^\s*$|\*\*\*/.test(l)).join("\n").slice(0, 24_000); };
const inspect = async (pid) => {
  process._debugProcess(pid); await pause(1500);
  const [target] = await (await fetch("http://127.0.0.1:9229/json")).json(); const socket = new WebSocket(target.webSocketDebuggerUrl); await new Promise((r) => { socket.onopen = r; });
  let id = 0; const waiting = new Map(); socket.onmessage = (m) => { const answer = JSON.parse(m.data); if (answer.method === "Debugger.paused") waiting.get("paused")?.(answer.params); else waiting.get(answer.id)?.(answer.result); };
  const ask = (method, params = {}) => new Promise((r) => { id += 1; waiting.set(id, r); socket.send(JSON.stringify({ id, method, params })); setTimeout(() => r({ slow: method }), 8000); });
  const look = async (expression) => { const answer = await ask("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true, includeCommandLineAPI: true }); return JSON.stringify(answer?.result?.value ?? answer).slice(0, 3500); };
  say(`host ${pid} waits on`, await look("process.getActiveResourcesInfo()"));
  say(`host ${pid} handles`, await look(`process._getActiveHandles().map((h) => ({ what: h.constructor?.name, path: h._pipeName ?? h.path ?? h.spawnfile, connecting: h.connecting, read: h.bytesRead, wrote: h.bytesWritten, queued: h.writableLength, ended: h.readableEnded, destroyed: h.destroyed, pid: h.pid }))`));
  for (const name of ["RelaySpawnedClaudeProcess", "SharedClaudeSdkHost"]) say(`seen ${name}`, await look(`typeof ${name}`));
  socket.close();
};
const runtimes = (at, depth = 0) => { let found = []; for (const entry of fs.readdirSync(at, { withFileTypes: true })) { if (!entry.isDirectory()) continue; const folder = path.join(at, entry.name); let names = []; try { names = fs.readdirSync(folder); } catch { continue; } if (names.some((n) => /^claude(\.exe)?$/i.test(n))) found.push(folder); else if (depth < 7) found = found.concat(runtimes(folder, depth + 1)); } return found; };
const starts = Number(process.env.STARTS ?? 18);
try {
  await open("first"); await until(60, () => fs.existsSync(dure));
  cli(["client", "project", "add", project, "--register-backend"]);
  cli(["integration", "install", "--global", "--provider", "claude", "--approve-global-config"]);
  for (let turn = 1; turn <= starts; turn += 1) {
    const began = Date.now(); let outText = "", errText = "", code;
    const child = spawn(dure, ["run", "--path", project, "--provider", "claude", "--runtime", "chat", "--name", `chatter${turn}`, "--json", "Please READ:the readme."], { env, stdio: ["ignore", "pipe", "pipe"] });
    child.stdout.on("data", (d) => { outText += d; }); child.stderr.on("data", (d) => { errText += d; }); child.on("exit", (c) => { code = c; });
    await until(35, () => code !== undefined);
    if (code === undefined) {
      say("debugger", debuggers.find((f) => fs.existsSync(f)) ?? "none"); say("files at the hang", files(dureHome).join("\n"));
      expect(`start ${turn} answers in 35 s`, false, errText.slice(0, 300)); say("processes at the hang", details());
      const hosts = programs().filter((p) => /^node/i.test(p.Name) && /shared-sdk-host/.test(p.CommandLine ?? "")); say("hosts", hosts.map((p) => `${p.ProcessId} ${(p.CommandLine ?? "").slice(0, 300)}`).join("\n"));
      for (const host of hosts) { say("connections", lib.powershell(`Get-NetTCPConnection -OwningProcess ${host.ProcessId} -ErrorAction SilentlyContinue | ForEach-Object { "$($_.State) $($_.RemoteAddress):$($_.RemotePort)" }`)); say(`stacks of the host ${host.ProcessId}`, stacks(host.ProcessId)); }
      for (const p of programs().filter((p) => /dure-control-plane/i.test(p.Name) && /\bserve\b/.test(p.CommandLine ?? ""))) say(`stacks of the backend ${p.ProcessId}`, stacks(p.ProcessId));
      for (const host of hosts) await inspect(host.ProcessId).catch((e) => say("inspect", e.stack.slice(0, 500)));
      say("pipes", lib.powershell(`[System.IO.Directory]::GetFiles('\\\\.\\pipe\\') | Where-Object { $_ -match 'dure|hmux' }`));
      const kept = path.join(dureHome, "backend", "claude-structured");
      for (const name of fs.existsSync(kept) ? fs.readdirSync(kept, { recursive: true }) : []) { const f = path.join(kept, String(name)), stat = fs.statSync(f); if (stat.isFile()) { let text = ""; if (stat.size < 20_000 && /\.(json|jsonl|log|txt)$/.test(f)) text = fs.readFileSync(f, "utf8").replace(/[0-9a-f]{64}/g, "<64 hex>").slice(0, 900); say(`kept ${name} ${stat.size} ${stat.mtime.toISOString()}`, text); } }
      const shown = spawnSync(dure, ["ls"], { encoding: "utf8", env, timeout: 20_000 }).stdout ?? ""; const session = /^([0-9a-f]{8})\t.*claude/m.exec(shown)?.[1]; if (session) cli(["read", session]);
      await until(110, () => code !== undefined); say(`start ${turn} in the end`, { code, ms: Date.now() - began, out: outText.slice(0, 1500), err: errText.slice(0, 1500) }); say("processes in the end", details()); break;
    }
    const id = /agent-[0-9a-f]{32}/.exec(outText)?.[0]; if (!expect(`start ${turn}`, code === 0 && id, { ms: Date.now() - began, code, id, err: errText.slice(0, 600) })) { say("out", outText.slice(0, 1500)); break; }
    spawnSync(dure, ["stop", id, "--yes"], { env, timeout: 40_000 }); await pause(500);
    // A first start again: no backend, no host, no downloaded program.
    for (const p of programs().filter((p) => (/dure-control-plane/i.test(p.Name) && /\bserve\b/.test(p.CommandLine ?? "")) || /shared-sdk-host/.test(p.CommandLine ?? ""))) spawnSync("taskkill", ["/F", "/PID", String(p.ProcessId)]);
    await pause(700); const kept = process.env.KEEP_PROGRAM === "1" ? [] : runtimes(dureHome); for (const folder of kept) fs.rmSync(folder, { recursive: true, force: true }); if (turn === 1) say("removed before each start", kept);
  }
} catch (error) { failed += 1; say("WRONG", error.stack.slice(0, 1500)); }
if (app) say("words of the app at the end", fs.readFileSync(app.errors, "utf8").slice(0, 5000));
cli(["doctor"]); cli(["ls"]);
const logs = path.join(dureHome, "backend", "logs"); for (const name of fs.existsSync(logs) ? fs.readdirSync(logs) : []) say(`log ${name}`, fs.readFileSync(path.join(logs, name), "utf8").slice(0, 16000));
if (fs.existsSync(path.join(root, "requests.log"))) for (const line of fs.readFileSync(path.join(root, "requests.log"), "utf8").trim().split("\n").slice(0, 12)) say("Claude asked", line.slice(0, 400));
{ const kept = path.join(home, ".claude", "projects"); for (const name of fs.existsSync(kept) ? fs.readdirSync(kept, { recursive: true }) : []) if (String(name).endsWith(".jsonl")) for (const line of fs.readFileSync(path.join(kept, name), "utf8").trim().split("\n")) { const at = JSON.parse(line); if (["user", "assistant", "queue-operation"].includes(at.type)) say(`kept ${at.type} ${at.timestamp}`, JSON.stringify(at.message?.content ?? at).slice(0, 1800)); else say(`kept ${at.type} ${at.timestamp ?? ""}`, JSON.stringify(at).slice(0, 160)); } }
say("windows on the desktop", desktopWindows()); say("processes", processes()); say("ended by a fault", events()); say("result", failed ? `WRONG: ${failed}` : "all right"); process.exit(failed ? 1 : 0);
