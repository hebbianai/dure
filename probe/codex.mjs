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

const click = async (what, target) => { await target.first().click({ timeout: 5000 }).catch((e) => say(`not clicked: ${what}`, e.message.slice(0, 300))); await pause(900); };
try {
  { const run = spawnSync("npm.cmd", ["install", "-g", "--prefix", `"${npm}"`, "@openai/codex"], { shell: true, encoding: "utf8", timeout: 150_000 }); expect("npm's Codex", run.status === 0, run.stderr.slice(-300)); }
  fs.mkdirSync(path.join(home, ".codex"), { recursive: true });
  fs.writeFileSync(path.join(home, ".codex", "auth.json"), JSON.stringify({ OPENAI_API_KEY: "sk-probe-not-a-key" }));
  await open("codex"); await until(60, () => fs.existsSync(dure));
  cli(["client", "project", "add", project]);
  await pause(3000);
  await click("project menu", page.getByRole("button", { name: /No project/ })); await click("project", page.getByText(/^a[- ]project$/).last()); await pause(1500);
  await click("run settings", page.getByRole("button", { name: "Run settings" })); await see("options");
  await click("provider", page.getByRole("menuitem", { name: /^Provider/ })); await see("providers");
  await click("Codex", page.getByRole("menuitemradio", { name: /^Codex/ })); await see("codex-chosen");
  await page.keyboard.press("Escape"); await pause(500);
  const box = page.locator("textarea").last(); await box.click({ timeout: 5000 }).catch((e) => say("box", e.message.slice(0, 200)));
  await page.keyboard.type("Please say hello."); await pause(1200); await see("typed"); await page.keyboard.press("Enter");
  for (const ms of [3000, 6000, 15000]) { await pause(ms); await see(`sent-${ms}`); }
  say("processes", processes()); cli(["ls"]);
  await click("Claude's use", page.getByRole("button", { name: /Claude/ })); await click("add account there", page.getByText("Add account", { exact: true })); await pause(2000); await see("add-account");
  await click("add account in settings", page.locator("[data-part=add]")); await see("add-name");
  const name = page.locator("input[name=accountName]"); await name.fill("second", { timeout: 5000 }).catch((e) => say("name", e.message.slice(0, 200))); await page.keyboard.press("Enter");
  for (const ms of [3000, 9000]) { await pause(ms); await see(`second-${ms}`); }
  cli(["accounts", "list"]); cli(["accounts", "--help"]);
  cli(["doctor"]); cli(["ls"]);
} catch (error) { failed += 1; say("WRONG", error.stack?.slice(0, 1500) ?? String(error)); }
say("windows on the desktop", desktopWindows());
for (const name of ["backend.log"]) { const found = path.join(dureHome, "logs", name); if (fs.existsSync(found)) say(name, fs.readFileSync(found, "utf8").slice(-3000)); }
process.exit(failed ? 1 : 0);
