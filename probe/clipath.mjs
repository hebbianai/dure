// Installs the full app on a hosted Windows machine and looks at the PATH of the person. Throwaway.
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
const raw = () => JSON.parse(lib.powershell(`$k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment'); $v = $k.GetValue('Path', $null, 'DoNotExpandEnvironmentNames'); $t = if ($v -eq $null) { 'none' } else { [string]$k.GetValueKind('Path') }; ConvertTo-Json -Compress @{ type = $t; text = $v }`));
const set = (text) => lib.powershell(`$k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true); $k.SetValue('Path', '${text.replaceAll("'", "''")}', 'ExpandString')`);
const mineFolder = path.join(home, ".local", "share", "hebbian-ide-cli", "bin"), note = path.join(mineFolder, ".windows-cli-path");
set(`${raw().text ?? ""};%NVM_HOME%;C:\\Tools With Space;;C:\\tools with space\\;`); const before = raw(); say("the person's PATH before", before);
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

// A window that Windows' own desktop opens: it has the PATH a person's next terminal gets.
const asPerson = async (name) => {
  const script = path.join(root, `${name}.cmd`), result = path.join(root, `${name}.txt`);
  // No brackets: a ")" in the PATH would end them.
  fs.writeFileSync(script, ["@echo off", `where dure > "${result}.part" 2>&1`, `call dure --version >> "${result}.part" 2>&1`, `echo status %ERRORLEVEL% >> "${result}.part"`, `set PATH >> "${result}.part"`, `move "${result}.part" "${result}" >nul`, "exit", ""].join("\r\n"));
  spawn("explorer.exe", [script], { stdio: "ignore", detached: true }).unref();
  return await until(40, () => fs.existsSync(result) && fs.readFileSync(result, "utf8")) || "no answer in 40 s";
};
const same = (a, b) => a.type === b.type && a.text === b.text;
try {
  say("before the app", (await asPerson("without")).slice(0, 400));
  expect("installing alone writes nothing", same(raw(), before), raw());
  const began = Date.now(); await open("first");
  const added = await until(60, () => !same(raw(), before) && fs.existsSync(note)); say("added after ms", String(Date.now() - began));
  const after = raw(); expect("only Dure's folder is new, at the end, and the type stays", added && after.type === before.type && after.text === `${before.text};${mineFolder}`, after);
  await pause(2000); const seen = await asPerson("with"); expect("a new window of the person's finds dure", seen.toLowerCase().includes(path.join(mineFolder, "dure.exe").toLowerCase()) && /status 0/.test(seen), seen.slice(0, 700));
  expect("doctor has nothing to say about it", !cli(["doctor"]).stdout.includes("new terminals"), "");
  await app.close(); set(before.text); await open("second"); await pause(15_000);
  expect("an entry taken out by hand stays out", same(raw(), before), raw());
  await app.close(); app = undefined; set(after.text);
} catch (error) { failed += 1; say("WRONG", error.stack.slice(0, 1500)); if (page) await see("wrong").catch(() => {}); }
if (app) await app.close().catch(() => {});
{ const from = Date.now(), run = spawnSync(path.join(process.env.LOCALAPPDATA, "Dure", "uninstall.exe"), ["/S"], { timeout: 120_000 }); await pause(3000); await until(60, () => !lib.uninstallerRuns()); say("uninstalled", { status: run.status, ms: Date.now() - from }); }
await until(30, () => !fs.existsSync(mineFolder)); expect("after uninstalling the PATH is what it was, to the character", same(raw(), before), raw()); expect("no folder is left", !fs.existsSync(mineFolder), "");
say("ended by a fault", events()); say("result", failed ? `WRONG: ${failed}` : "all right"); process.exit(failed ? 1 : 0);
