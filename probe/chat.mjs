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
try {
  await open("first"); await until(60, () => fs.existsSync(dure));
  cli(["client", "project", "add", project, "--register-backend"]);
  cli(["integration", "install", "--global", "--provider", "claude", "--approve-global-config"]);
  const run = cli(["run", "--path", project, "--provider", "claude", "--runtime", "chat", "--name", "chatter", "--json", "Please READ:the readme."], 90_000);
  const id = /agent-[0-9a-f]{32}/.exec(JSON.stringify(run ?? ""))?.[0]; expect("a Chat agent starts", id, id ?? run);
  if (id) {
    const first = await talk(id, (text) => text.includes("it says hello"), 150); expect("it reads the file and answers", first.seen, first);
    if (!first.seen) {
      const kept = path.join(dureHome, "backend", "claude-structured");
      for (const name of fs.existsSync(kept) ? fs.readdirSync(kept, { recursive: true }) : []) { const f = path.join(kept, String(name)); if (/\.(json|jsonl|log|txt)$/.test(f) && fs.statSync(f).size < 60_000) { const text = fs.readFileSync(f, "utf8").replace(/[0-9a-f]{64}/g, "<64 hex>"); let short = text; try { const { descriptor, ...rest } = JSON.parse(text); short = JSON.stringify(rest); } catch {} say(`kept ${name}`, short.slice(0, 3500)); } }
      throw new Error("no answer in Chat");
    }
    const shown = async (what, text) => { const at = Date.now(); const seen = await until(40, () => page.evaluate((t) => document.body.innerText.includes(t), text).catch(() => false)); expect(`Work shows ${what}`, seen, { ms: Date.now() - at }); await see(what.replaceAll(" ", "-")); };
    await page.getByText("chatter").first().click({ timeout: 20_000 }).catch((e) => say("WRONG open it in Work", e.message.slice(0, 200)));
    await shown("the first answer", "Read it: it says hello.");
    say("programs in Chat", programs().map((p) => `${p.Name} ${p.ProcessId} parent ${p.ParentProcessId} ${(p.CommandLine ?? "").slice(-230)}`).join("\n"));
    const claude = () => programs().filter((p) => /^claude/i.test(p.Name)).map((p) => p.ProcessId).sort().join(" ");
    const before = claude(); expect("Claude runs", before, before);
    cli(["send", id, "And a second message."]);
    const second = await talk(id, (text) => count(text, "Noted by the stand-in") >= 1, 60); expect("a second message is answered", second.seen, second); await pause(5000); await see("after-dure-send");
    const backend = programs().filter((p) => /dure-control-plane/i.test(p.Name) && /\bserve\b/.test(p.CommandLine ?? "")); say("the backend", backend.map((p) => `${p.ProcessId} ${p.CommandLine}`).join("\n"));
    for (const p of backend) spawnSync("taskkill", ["/F", "/PID", String(p.ProcessId)]);
    await pause(6000); say("after its backend ended", programs().map((p) => `${p.Name} ${p.ProcessId} parent ${p.ParentProcessId}`).join("\n"));
    cli(["ls"]); expect("the same Claude goes on without its backend", claude() === before, `${before} -> ${claude()}`);
    cli(["send", id, "A third one."], 90_000);
    const third = await talk(id, (text) => count(text, "Noted by the stand-in") >= 2, 90); expect("a new backend takes it up and it answers", third.seen, third);
    expect("still the same Claude", claude() === before, `${before} -> ${claude()}`);
    await see("app"); await page.getByText("chatter").first().click({ timeout: 8000 }).catch((e) => say("WRONG open it in Work", e.message.slice(0, 200))); await pause(3000); await see("chat-in-work");
    const box = page.locator("textarea").last(); await box.click({ timeout: 5000 }); await page.keyboard.type("Typed in Work."); await page.keyboard.press("Enter");
    const typed = await talk(id, (text) => count(text, "Noted by the stand-in") >= 3, 60); expect("a message typed in Work is answered", typed.seen, typed); await shown("the typed answer", "Noted by the stand-in."); await pause(15_000); await see("later");
    cli(["stop", id, "--yes"]); await pause(5000); expect("stopping it ends Claude", !claude(), claude()); say("programs at the end", programs().map((p) => `${p.Name} ${p.ProcessId} parent ${p.ParentProcessId}`).join("\n"));
  }
} catch (error) { failed += 1; say("WRONG", error.stack.slice(0, 1500)); if (page) await see("wrong").catch(() => {}); }
if (app) say("words of the app at the end", fs.readFileSync(app.errors, "utf8").slice(0, 5000));
cli(["doctor"]); cli(["ls"]);
const logs = path.join(dureHome, "backend", "logs"); for (const name of fs.existsSync(logs) ? fs.readdirSync(logs) : []) say(`log ${name}`, fs.readFileSync(path.join(logs, name), "utf8").slice(0, 16000));
if (fs.existsSync(path.join(root, "requests.log"))) for (const line of fs.readFileSync(path.join(root, "requests.log"), "utf8").trim().split("\n").slice(0, 12)) say("Claude asked", line.slice(0, 400));
{ const kept = path.join(home, ".claude", "projects"); for (const name of fs.existsSync(kept) ? fs.readdirSync(kept, { recursive: true }) : []) if (String(name).endsWith(".jsonl")) for (const line of fs.readFileSync(path.join(kept, name), "utf8").trim().split("\n")) { const at = JSON.parse(line); if (["user", "assistant", "queue-operation"].includes(at.type)) say(`kept ${at.type} ${at.timestamp}`, JSON.stringify(at.message?.content ?? at).slice(0, 1800)); else say(`kept ${at.type} ${at.timestamp ?? ""}`, JSON.stringify(at).slice(0, 160)); } }
say("windows on the desktop", desktopWindows()); say("processes", processes()); say("ended by a fault", events()); say("result", failed ? `WRONG: ${failed}` : "all right"); process.exit(failed ? 1 : 0);
