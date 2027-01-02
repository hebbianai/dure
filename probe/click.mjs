// Installs the full app on a hosted Windows machine and clicks its notifications. Throwaway.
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
const again = async (how, start) => {
  const from = Date.now(); start(); const one = await until(15, () => { const now = state(); return now.programs === 1 && !now.minimized && now; });
  await pause(1500); const now = state();
  expect(`a second start (${how}) shows the window that is open`, one && now.programs === 1 && now.visible && !now.minimized, { ms: Date.now() - from, ...now });
  expect(`the same app goes on after it (${how})`, await page.evaluate(() => window.probeMark === 7).catch((error) => error.message.slice(0, 200)) === true, "");
  say(`in front after ${how}`, now.inFront);
};
const byPerson = () => lib.powershell(`Start-Process -FilePath '${lib.startMenuEntry}'`);
const byProgram = () => spawnSync(lib.appProgram, [], { env, timeout: 20_000 });
const mouse = `Add-Type -AssemblyName WindowsBase, UIAutomationClient, UIAutomationTypes, System.Windows.Forms, System.Drawing; Add-Type -Namespace P -Name M -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y); [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, System.UIntPtr e); [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, System.UIntPtr e);'; $null = [P.M]::SetProcessDPIAware(); `;
const screen = (name) => { n += 1; try { lib.powershell(mouse + `$b = [System.Windows.Forms.SystemInformation]::VirtualScreen; $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height; $g = [System.Drawing.Graphics]::FromImage($i); $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); $i.Save('${path.join(out, `${String(n).padStart(2, "0")}-${name}.png`)}')`); } catch (e) { say("screen", e.message.slice(0, 300)); } };
// The banner and the notification centre aren't among the desktop's windows, so this asks what lies under points of the
// right edge. Dure's own windows never answer for it.
const press = `function Press($x, $y) { $null = [P.M]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 400; [P.M]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 80; [P.M]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero) }; $S = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; `;
const pressAt = (fromRight, top, fromBottom) => lib.powershell(mouse + press + `Press ($S.Width - ${fromRight}) ${top === null ? `($S.Height - ${fromBottom})` : top}`);
const clock = () => pressAt(70, null, 24);
// What stands at points of the screen, as [red, green, blue]. The panel's words can't be read from another program.
const colors = (points) => JSON.parse(lib.powershell(mouse + `$S = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $i = New-Object System.Drawing.Bitmap $S.Width, $S.Height; $g = [System.Drawing.Graphics]::FromImage($i); $g.CopyFromScreen($S.Location, [System.Drawing.Point]::Empty, $S.Size); ConvertTo-Json -Compress @(${points.map(([right, y]) => `"$($c = $i.GetPixel($S.Width - ${right}, ${y < 0 ? `$S.Height - ${-y}` : y}); $c.R),$($c.G),$($c.B)"`).join(", ")})`)).map((c) => c.split(",").map(Number));
const light = (c) => c.every((part) => part > 215);
const panelOpen = () => colors([[25, 582], [200, 582], [25, 622]]).every(light);
const panel = async (open) => { for (let i = 0; i < 8; i += 1) { if (panelOpen() === open) return true; clock(); for (let k = 0; k < 8; k += 1) { await pause(700); if (panelOpen() === open) { await pause(1200); return true; } } } return false; };
// The panel is short while it is empty, so its button is at one of two places. Blue means on.
const quiet = () => [[41, 389], [112, 33]][colors([[48, 396], [118, 40]]).findIndex(([r, , b]) => b - r > 60)];
const bannerShown = () => colors([[60, -75], [200, -75], [330, -75]]).every(light);
const minimized = async () => { for (let i = 0; i < 6; i += 1) { minimize(); await pause(1200); if (state().minimized) return true; } return false; };
const send = (title, target) => page.evaluate(([title, target]) => window.__TAURI_INTERNALS__.invoke("notification_dispatch", { title, body: "Click me", sound: null, eventId: `probe-${title}`, target }), [title, target]);
const front = async (what, from) => {
  const there = await until(12, () => { const now = state(); return now.visible && !now.minimized && now.inFront === "dure" && now; });
  expect(`${what}: Dure stands in front`, there, { ms: Date.now() - from, ...state() });
  expect(`${what}: it is the same app`, await page.evaluate(() => window.probeMark === 7).catch((e) => e.message.slice(0, 200)) === true);
};
const list = { kind: "work", windowLabel: "main" };
try {
  await open("first"); await page.evaluate(() => { window.probeMark = 7; window.probeClicks = 0; window.__TAURI_INTERNALS__.invoke("plugin:event|listen", { event: "notification:activation-available", target: { kind: "Any" }, handler: window.__TAURI_INTERNALS__.transformCallback(() => { window.probeClicks += 1; }) }); });
  const clicks = () => page.evaluate(() => window.probeClicks).catch(() => -1);
  expect("the panel opens", await panel(true)); screen("panel-at-first");
  for (let i = 0; i < 4 && quiet(); i += 1) { pressAt(...quiet()); await pause(1800); }
  expect("do not disturb is off", !quiet()); screen("quiet-off"); expect("the panel closes", await panel(false));
  expect("it is minimized", await minimized(), state());
  const first = await send("Probe banner", list); expect("Windows takes the notification", first.accepted, first);
  const banner = await until(12, bannerShown); screen("banner");
  if (expect("the banner is on the screen", banner)) {
    const from = Date.now(); pressAt(250, null, 110); await front("a click on the banner", from); await pause(1500); expect("the click reached the page once", await clicks() === 1, String(await clicks())); await see("after-banner"); screen("after-banner");
  }
  const seenSoFar = await clicks(); expect("it is minimized again", await minimized(), state());
  const later = await send("Probe later", list); expect("Windows takes the second one", later.accepted, later);
  await pause(14_000); expect("nothing opens by itself when the banner goes", state().minimized && await clicks() === seenSoFar, state());
  const centre = await panel(true); screen("centre");
  if (expect("the notification centre opens", centre)) {
    const from = Date.now(); for (const y of [150, 180, 215, 262]) { if (await clicks() > seenSoFar) break; pressAt(250, y); await pause(1500); say("pressed at", String(y)); } await front("a click in the notification centre", from); await pause(1500); expect("that click reached the page once", await clicks() === seenSoFar + 1, String(await clicks())); screen("after-centre");
  }
  const plain = await send("Probe plain", undefined); expect("one without a target is still shown", plain.accepted, plain);
} catch (error) { failed += 1; say("WRONG", error.stack.slice(0, 1500)); if (page) await see("wrong").catch(() => {}); screen("wrong"); }
if (app) say("words of the app at the end", fs.readFileSync(app.errors, "utf8").slice(0, 5000));
cli(["doctor"]); cli(["ls"]);
const logs = path.join(dureHome, "backend", "logs"); for (const name of fs.existsSync(logs) ? fs.readdirSync(logs) : []) say(`log ${name}`, fs.readFileSync(path.join(logs, name), "utf8").slice(0, 4000));
say("windows on the desktop", desktopWindows()); say("processes", processes()); say("ended by a fault", events()); say("result", failed ? `WRONG: ${failed}` : "all right"); process.exit(failed ? 1 : 0);
