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
try {
  const reached = await open("first"); await see("first");
  await until(60, () => fs.existsSync(dure)); say("the command line is there", String(fs.existsSync(dure)));
  cli(["client", "project", "add", project]);
  cli(["integration", "install", "--global", "--provider", "claude", "--approve-global-config"]);
  if (reached) {
    await pause(3000);
    await page.getByRole("button", { name: /No project/ }).first().click({ timeout: 5000 }).catch((e) => say("WRONG project menu", e.message.slice(0, 300)));
    await pause(700); await see("project-menu");
    await page.getByText(/^a[- ]project$/).last().click({ timeout: 5000 }).catch(async (e) => { say("WRONG choose project", e.message.slice(0, 300)); await page.keyboard.press("Escape"); });
    await pause(2500); await see("chosen");
    const box = page.locator("textarea").last(); await box.click({ timeout: 5000 }); await page.keyboard.type("Please READ:the readme."); await pause(1500); await see("typed");
    at = Date.now(); await page.keyboard.press("Enter");
    for (let i = 0; i < 6; i += 1) { await pause(i < 2 ? 4000 : 9000); await see(`sent-${i}`); if ((await words()).includes("it says hello")) break; }
    expect("the agent answered in Work", (await words()).includes("it says hello"), { ms: Date.now() - at });
    cli(["ls", "--json"]);
    {
      const bin = path.join(home, ".local", "share", "hebbian-ide-cli", "current", "bin"), lib2 = (n) => JSON.stringify(new URL(`../cli/lib/${n}`, import.meta.url).href);
      const run = spawnSync(path.join(bin, "node.exe"), ["--input-type=module", "-e", `
        const { recordedManagedLocalProfile } = await import(${lib2("local-backend.mjs")}), { performBackendProfileRequest } = await import(${lib2("backend-transport.mjs")});
        for (const [operation, body] of [["phone_hub.enable", { schemaVersion: 1, relayEndpoint: "wss://relay.example.test/v1", ownerChannel: "stable" }], ["phone_hub.status", { schemaVersion: 1 }]])
          console.log(await performBackendProfileRequest(recordedManagedLocalProfile(process.env), { operation, body }, { deadlineMs: 10000 }).then((a) => JSON.stringify(a), (e) => "refused: " + e.code + " " + e.message + " " + JSON.stringify(e.details ?? null)));
      `], { encoding: "utf8", env: { ...env, DURE_CONTROL_PLANE_BIN: path.join(bin, "dure-control-plane.exe") }, timeout: 40_000 });
      expect("the phone hub isn't turned on here", run.stdout.startsWith("refused") && run.stdout.split("\n")[0].includes("unsupported_on_windows"), run.stdout.slice(0, 900) + run.stderr.slice(0, 600));
      say("hub files", fs.readdirSync(dureHome).filter((n) => /hub/.test(n)).join(" "));
    }
    say("processes with the app", processes());
    await app.close(); say("processes after closing the app", processes());
    if (await open("second")) {
      await pause(4000); await see("second");
      const row = page.getByText(/readme/i).first(); await row.click({ timeout: 5000 }).catch((e) => say("WRONG open the agent again", e.message.slice(0, 300)));
      await pause(3000); await see("again");
      const box = page.locator("textarea").last(); await box.click({ timeout: 5000 }); await page.keyboard.type("And a second message."); await page.keyboard.press("Enter");
      const sent = Date.now(), answered = async () => (await words()).includes("Noted by the stand-in");
      let seen = await until(30, answered); await see("second-answer"); say("answered after ms", seen ? Date.now() - sent : "not in 30 s");
      if (!seen) {
        const listed = cli(["ls", "--json"]), id = /agent-[0-9a-f]{32}/.exec(JSON.stringify(listed))?.[0]; say("agent", id);
        if (id) cli(["transcript", id]);
        say("late", (await until(60, answered)) ? Date.now() - sent : "not in 90 s");
        await box.click({ timeout: 5000 }); await page.keyboard.type("A third one."); await page.keyboard.press("Enter"); await pause(20000); await see("third");
        await page.reload(); await pause(8000); await page.getByText(/readme/i).first().click({ timeout: 5000 }).catch(() => {}); await pause(5000); await see("reloaded"); say("after a reload", await answered());
        if (id) cli(["transcript", id]);
      }
      expect("the same agent went on after the app was opened again", seen);
    }
  }
} catch (error) { failed += 1; say("WRONG", error.stack.slice(0, 1500)); if (page) await see("wrong").catch(() => {}); }
if (app) say("words of the app at the end", fs.readFileSync(app.errors, "utf8").slice(0, 5000));
cli(["doctor"]); cli(["ls"]);
const logs = path.join(dureHome, "backend", "logs"); for (const name of fs.existsSync(logs) ? fs.readdirSync(logs) : []) say(`log ${name}`, fs.readFileSync(path.join(logs, name), "utf8").slice(0, 4000));
if (fs.existsSync(path.join(root, "requests.log"))) for (const line of fs.readFileSync(path.join(root, "requests.log"), "utf8").trim().split("\n").slice(0, 12)) say("Claude asked", line.slice(0, 400));
{ const kept = path.join(home, ".claude", "projects"); for (const name of fs.existsSync(kept) ? fs.readdirSync(kept, { recursive: true }) : []) if (String(name).endsWith(".jsonl")) for (const line of fs.readFileSync(path.join(kept, name), "utf8").trim().split("\n")) { const at = JSON.parse(line); if (["user", "assistant", "queue-operation"].includes(at.type)) say(`kept ${at.type} ${at.timestamp}`, JSON.stringify(at.message?.content ?? at).slice(0, 1800)); else say(`kept ${at.type} ${at.timestamp ?? ""}`, JSON.stringify(at).slice(0, 160)); } }
say("windows on the desktop", desktopWindows()); say("processes", processes()); say("ended by a fault", events()); say("result", failed ? `WRONG: ${failed}` : "all right"); process.exit(failed ? 1 : 0);
