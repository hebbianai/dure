// Installs the full app on a hosted Windows machine and installs an agent while it is open. Throwaway.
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
const tools = path.join(home, "new tools"); fs.mkdirSync(tools);
const bare = (process.env.PATH || "").split(";").filter((folder) => folder && !["claude.exe", "claude.cmd"].some((name) => fs.existsSync(path.join(folder, name)))).join(";");
const env = { ...process.env, PATH: bare };
for (const name of ["GITHUB_ACTIONS", "CI", "NODE_OPTIONS", "HOME", "SHELL"]) delete env[name];
const dure = path.join(home, ".local", "share", "hebbian-ide-cli", "bin", "dure.exe");
const cli = (args, ms = 40_000) => { const from = Date.now(), run = spawnSync(dure, args, { encoding: "utf8", env, timeout: ms }); if (run.status !== 0 && !args.includes("too-early")) failed += 1; say(`${run.status === 0 ? "ok" : "WRONG"} dure ${args.join(" ")}`, { status: run.status, ms: Date.now() - from, out: (run.stdout || "").slice(0, 900), err: (run.stderr || "").slice(0, 700) }); return run; };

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
    const check = () => page.evaluate((cwd) => window.__TAURI_INTERNALS__.invoke("provider_preflight", { provider: "claude", command: "claude", cwd, terminalEnv: null, includeVersion: true }).then((a) => JSON.stringify(a), (e) => "refused: " + JSON.stringify(e)), project);
    const run = (name) => cli(["run", "--path", project, "--provider", "claude", "--runtime", "terminal", "--name", name, "--no-parent", "--backend", "local", "say hello", "--json"], 60_000);
    say("the app's check before", (await check()).slice(0, 700)); expect("before the install, no start", run("too-early").status !== 0, "");
    const install = spawnSync("npm.cmd", ["install", "-g", "--prefix", `"${tools}"`, "@anthropic-ai/claude-code"], { shell: true, encoding: "utf8", timeout: 200_000 }); expect("Claude is installed while Dure is open", install.status === 0, install.stderr.slice(-300));
    say("still not on the PATH", (await check()).slice(0, 500));
    lib.powershell(`$k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true); $old = [string]$k.GetValue('Path', '', 'DoNotExpandEnvironmentNames'); $k.SetValue('Path', ($old.TrimEnd(';') + ';;relative;%USERPROFILE%\\new tools').TrimStart(';'), 'ExpandString'); $k.GetValue('Path', '', 'DoNotExpandEnvironmentNames')`);
    const after = await check(); expect("the app finds it without a restart", after.includes("new tools"), after.slice(0, 900));
    const began = run("after-install"); await pause(9000);
    const mine = lib.powershell(`Get-CimInstance Win32_Process -Filter "Name='claude.exe'" | ForEach-Object { "$($_.ProcessId) $($_.ExecutablePath)" }`);
    expect("the backend starts it without a restart", (began.status === 0 || began.stdout.includes('"startupGate":"workspace_trust"')) && mine.includes("new tools"), mine); await see("started"); cli(["read", "after-install"]);
    await lib.newTerminal(app); await app.type("where.exe claude"); await page.keyboard.press("Enter");
    await until(20, async () => String(await app.screen()).includes("claude.exe")); const shown = await app.screen(); await see("terminal"); expect("a new terminal finds it", String(shown).replace(/\s+/g, " ").includes("new tools"), String(shown).slice(-600));
    await app.type("where.exe dure"); await page.keyboard.press("Enter");
    await until(20, async () => String(await app.screen()).includes("dure.exe")); const own = String(await app.screen()).replace(/\s+/g, ""); expect("a new terminal finds dure", own.includes("hebbian-ide-cli\\bin\\dure.exe"), own.slice(-500));
    await app.type("dure --version"); await page.keyboard.press("Enter"); await pause(6000); say("dure in the terminal", String(await app.screen()).slice(-400));
    await page.keyboard.press("Control+,"); await pause(2500); await see("settings");
  }
} catch (error) { failed += 1; say("WRONG", error.stack.slice(0, 1500)); if (page) await see("wrong").catch(() => {}); }
if (app) say("words of the app at the end", fs.readFileSync(app.errors, "utf8").slice(0, 5000));
cli(["doctor"]); cli(["ls"]);
const logs = path.join(dureHome, "backend", "logs"); for (const name of fs.existsSync(logs) ? fs.readdirSync(logs) : []) say(`log ${name}`, fs.readFileSync(path.join(logs, name), "utf8").slice(0, 4000));
say("windows on the desktop", desktopWindows()); say("processes", processes()); say("ended by a fault", events()); say("result", failed ? `WRONG: ${failed}` : "all right"); process.exit(failed ? 1 : 0);
