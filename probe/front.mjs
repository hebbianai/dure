// Installs the full app on a hosted Windows machine and starts it a second time while it is open. Throwaway.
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
const env = { ...process.env };
for (const name of ["GITHUB_ACTIONS", "CI", "NODE_OPTIONS", "HOME", "SHELL"]) delete env[name];
const user32 = `Add-Type -Namespace P -Name W -MemberDefinition '[DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h); [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h); [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int n); [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow(); [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);'; `;
const state = () => JSON.parse(lib.powershell(user32 + `$d = @(Get-Process dure -ErrorAction SilentlyContinue); $m = $d | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1; [uint32]$f = 0; $null = [P.W]::GetWindowThreadProcessId([P.W]::GetForegroundWindow(), [ref]$f); @{ programs = $d.Count; id = $m.Id; window = [string]$m.MainWindowHandle; minimized = [P.W]::IsIconic($m.MainWindowHandle); visible = [P.W]::IsWindowVisible($m.MainWindowHandle); inFront = (Get-Process -Id $f -ErrorAction SilentlyContinue).Name } | ConvertTo-Json -Compress`));
const minimize = () => lib.powershell(user32 + `Get-Process dure | Where-Object { $_.MainWindowHandle -ne 0 } | ForEach-Object { $null = [P.W]::ShowWindowAsync($_.MainWindowHandle, 6) }`);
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
const again = async (how, start) => {
  const from = Date.now(); start(); const one = await until(15, () => { const now = state(); return now.programs === 1 && !now.minimized && now; });
  await pause(1500); const now = state();
  expect(`a second start (${how}) shows the window that is open`, one && now.programs === 1 && now.visible && !now.minimized, { ms: Date.now() - from, ...now });
  expect(`the same app goes on after it (${how})`, await page.evaluate(() => window.probeMark === 7).catch((error) => error.message.slice(0, 200)) === true, "");
  say(`in front after ${how}`, now.inFront);
};
const byPerson = () => lib.powershell(`Start-Process -FilePath '${lib.startMenuEntry}'`);
const byProgram = () => spawnSync(lib.appProgram, [], { env, timeout: 20_000 });
try {
  await open("first"); await page.evaluate(() => { window.probeMark = 7; }); say("open", state());
  minimize(); await pause(1500); expect("it is minimized", state().minimized, state()); await again("Start menu, minimized", byPerson); await see("after-minimized");
  spawn("notepad.exe", [], { detached: true, stdio: "ignore" }).unref(); await pause(3000); say("covered", state()); await again("Start menu, behind another window", byPerson);
  minimize(); await pause(1500); await again("a program without the right to the foreground", byProgram); await see("after-program");
  const three = Date.now(); for (let i = 0; i < 3; i += 1) spawn(lib.appProgram, [], { env, stdio: "ignore", detached: true }).unref();
  expect("three starts at once leave one app", await until(20, () => state().programs === 1), { ms: Date.now() - three, ...state() });
  await app.close(); await pause(2000); const alone = Date.now(); expect("after closing, it opens anew", await open("second"), { ms: Date.now() - alone });
} catch (error) { failed += 1; say("WRONG", error.stack.slice(0, 1500)); if (page) await see("wrong").catch(() => {}); }
if (app) say("words of the app at the end", fs.readFileSync(app.errors, "utf8").slice(0, 5000));
cli(["doctor"]); cli(["ls"]);
const logs = path.join(dureHome, "backend", "logs"); for (const name of fs.existsSync(logs) ? fs.readdirSync(logs) : []) say(`log ${name}`, fs.readFileSync(path.join(logs, name), "utf8").slice(0, 4000));
say("windows on the desktop", desktopWindows()); say("processes", processes()); say("ended by a fault", events()); say("result", failed ? `WRONG: ${failed}` : "all right"); process.exit(failed ? 1 : 0);
