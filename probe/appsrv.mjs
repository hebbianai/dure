// Installs the full app on hosted Windows, sets a Linux server (WSL, 127.0.0.1:2222) up from Settings and works with an agent there. Throwaway.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
const lib = await import(pathToFileURL(path.resolve("scripts/qa/lib/windows-desktop.mjs")));
const out = process.env.PROBE_OUT; fs.mkdirSync(out, { recursive: true });
setTimeout(() => { console.log("## WRONG out of time"); process.exit(3); }, 780_000).unref();
const pause = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = 0, n = 0, app, page;
const hide = (text) => String(text).replaceAll(process.env.USERNAME, "<user>");
const say = (what, value = "") => console.log(`## ${what}:`, hide(typeof value === "string" ? value : JSON.stringify(value)));
const expect = (what, right, seen) => { if (!right) failed += 1; say(`${right ? "ok" : "WRONG"} ${what}`, seen ?? ""); return right; };
const home = process.env.USERPROFILE, env = { ...process.env };
for (const name of ["GITHUB_ACTIONS", "CI", "NODE_OPTIONS", "HOME", "SHELL"]) delete env[name];
const dure = path.join(home, ".local", "share", "hebbian-ide-cli", "bin", "dure.exe");
const cli = (args, ms = 90_000) => { const from = Date.now(), run = spawnSync(dure, args, { encoding: "utf8", env, timeout: ms }); say(`${run.status === 0 ? "ok" : "not ok"} dure ${args.join(" ").slice(0, 160)}`, { status: run.status, ms: Date.now() - from, out: (run.stdout || "").slice(0, 900), err: (run.stderr || "").slice(0, 900) }); return run; };
const words = async () => (await page.evaluate(() => document.body.innerText)).replace(/\n{2,}/g, "\n");
const see = async (name) => { n += 1; await page.screenshot({ path: path.join(out, `${String(n).padStart(2, "0")}-${name}.png`) }).catch((e) => say("shot", e.message)); say(`sees ${name}`, (await words()).slice(0, 1800)); };
const until = async (seconds, look) => { for (const end = Date.now() + seconds * 1000; Date.now() < end; await pause(700)) { const seen = await look(); if (seen) return seen; } };
const press = async (name, where = page) => { const one = where.getByRole("button", { name, exact: true }).first(); await one.click({ timeout: 10_000 }).catch((e) => { failed += 1; say(`WRONG press ${name}`, e.message.slice(0, 300)); }); };
const open = async (name) => {
  const errors = path.join(home, `${name}-errors.txt`), handle = fs.openSync(errors, "w"), began = Date.now();
  const child = spawn(lib.appProgram, [], { detached: true, stdio: ["ignore", handle, handle], env }); child.unref();
  app = await lib.attach(child.pid); app.errors = errors; page = app.page;
  page.on("console", (m) => { if (m.type() === "error") say("console", m.text().slice(0, 400)); });
  await until(60, () => page.evaluate(() => Boolean(window.__TAURI_INTERNALS__) && document.body.innerText.length > 40).catch(() => false)); say(`${name} window ms`, String(Date.now() - began)); await pause(5000);
};
const backends = async () => { await page.keyboard.press("Control+,"); await pause(2000); await page.getByText("Servers", { exact: true }).first().click({ timeout: 10_000 }).catch((e) => say("WRONG open Servers", e.message.slice(0, 300))); await pause(2500); };
const { file } = lib.installerIn(process.argv[2]); execFileSync(file, ["/S"], { timeout: 120_000 });
const from = path.join(home, "from-server"), [, , blob] = fs.readFileSync(path.join(from, "known"), "utf8").trim().split(" ");
const fingerprint = "SHA256:" + createHash("sha256").update(Buffer.from(blob, "base64")).digest("base64").replace(/=+$/, "");
try {
  await open("first"); await until(60, () => fs.existsSync(dure)); await see("first");
  const ready = Date.now(); expect("the app answers the command line", await until(120, () => spawnSync(dure, ["client", "observe", "--json"], { encoding: "utf8", env, timeout: 30_000 }).status === 0), { ms: Date.now() - ready }); await see("connected");
  const added = cli(["client", "host", "add", "--hostname", "127.0.0.1", "--user", "person", "--port", "2222", "--identity-file", path.join(from, "key"), "--name", "Build box", "--fingerprint", fingerprint, "--json"]); expect("the server is added", added.status === 0, "");
  const hostId = JSON.parse(added.stdout || "{}").registration?.host?.id; say("host", hostId ?? "none"); if (!hostId) throw new Error("no server, so the rest is left out");
  // What the person does: Settings, Backends, Set up.
  await backends(); await see("backends"); expect("Settings lists the server with Set up", /Build box/.test(await words()) && /Set up…/.test(await words()), ""); await press("Set up…"); await until(60, async () => !/Checking Build box/.test(await words())); await pause(1500); await see("question");
  const at = Date.now(); await press("Set up", page.getByRole("dialog").last()); await pause(4000); await see("setting-up");
  const done = await until(420, async () => { const now = await words(); return /runs there now|Up to date/.test(now) || await page.locator('[data-action-phase="failed"]').count() ? now : undefined; }); expect("the server is set up", /runs there now|Up to date/.test(done ?? ""), { ms: Date.now() - at }); await see("set-up"); if (!/runs there now|Up to date/.test(done ?? "")) throw new Error("no backend there, so the rest is left out");
  const profiles = cli(["profiles", "list", "--json"]), id = /"id":\s*"((?!local)[^"]*build[^"]*)"/i.exec(profiles.stdout)?.[1] ?? "build-box"; say("profile", id);
  const project = "/home/person/a project"; cli(["client", "project", "add", project, "--host", hostId, "--register-backend", "--json"]);
  // An agent there, started from Windows. Dure asks the person about the folder.
  const run = cli(["run", "--path", project, "--provider", "codex", "--runtime", "chat", "--name", "on-the-server", "--no-parent", "--backend", id, "first words", "--json"], 120_000); await pause(4000); await see("started");
  await page.keyboard.press("Escape"); await pause(2000); await see("asks");
  if (/waiting_for_folder_trust|trust this folder/.test(run.stdout + (await words()))) { await until(30, async () => /trust this folder/.test(await words())); await pause(3000); await page.getByRole("button", { name: "Trust", exact: true }).last().click({ timeout: 10_000 }).catch((e) => say("WRONG answer the question", e.message.slice(0, 300))); await until(60, async () => !/trust this folder/.test(await words())); await pause(3000); await see("answered"); }
  await page.getByText("on-the-server", { exact: true }).first().click({ timeout: 30_000 }).catch((e) => say("WRONG open the agent", e.message.slice(0, 300)));
  expect("the agent on the server answers in Work", await until(90, async () => /ANSWER: first words/.test(await words())), ""); await see("answer");
  const tell = async (text) => { const box = page.locator("textarea").last(); await box.click({ timeout: 10_000 }).catch((e) => say("WRONG box", e.message.slice(0, 200))); await page.keyboard.type(text); await page.keyboard.press("Enter"); return until(60, async () => (await words()).includes(`ANSWER: ${text}`)); };
  expect("a message from Work is answered", await tell("second words"), ""); await see("second");
  await app.close(); await pause(5000); cli(["ls", "--backend", id]);
  await open("again"); await see("again"); await page.getByText("on-the-server").first().click({ timeout: 30_000 }).catch((e) => say("WRONG open the agent again", e.message.slice(0, 300)));
  expect("what was said is there after opening Dure again", await until(45, async () => /ANSWER: second words/.test(await words())), ""); expect("the agent goes on", await tell("third words"), ""); await see("third");
  expect("the backend there can be updated from here", cli(["backend", "update", id, "--json"], 300_000).status === 0, ""); expect("the agent goes on after the update", await tell("fourth words"), ""); await see("fourth");
  await backends(); await see("backends-after"); expect("Settings says it's up to date", /Up to date/.test(await words()), "");
  // A Host from an SSH config alias is explained, with no Set up.
  fs.mkdirSync(path.join(home, ".ssh"), { recursive: true }); fs.writeFileSync(path.join(home, ".ssh", "config"), `Host by-alias\n  HostName localhost\n  Port 2222\n  User person\n  IdentityFile "${path.join(from, "key").replaceAll("\\", "/")}"\n`);
  cli(["client", "host", "add", "by-alias", "--fingerprint", fingerprint, "--json"]); await pause(3000); await see("alias"); expect("the alias is explained", /Follows an SSH config alias/.test(await words()), "");
  // The advice: edit that Host and enter its address by hand.
  await page.getByRole("button", { name: /^Edit host: by-alias/ }).click({ timeout: 10_000 }).catch((e) => say("WRONG edit", e.message.slice(0, 300))); await pause(1500); await see("edit-alias"); await press("Enter them by hand", page.getByRole("dialog").last()); await pause(1000); await see("by-hand");
  await press("Save", page.getByRole("dialog").last()); await pause(4000); await see("edited"); const byHand = page.locator("[data-backend-host-row]").filter({ hasText: "by-alias" }); expect("after that the same Host can be set up", (await byHand.getAttribute("data-setup").catch(() => "")) === "offer", { setup: await byHand.getAttribute("data-setup").catch(() => "none"), id: await byHand.getAttribute("data-backend-host-row").catch(() => "none") });
  // Removing it again, as a person does.
  cli(["stop", "on-the-server", "--yes"]); await page.getByText("Build box").first().hover().catch(() => {}); say("buttons", (await page.getByRole("button").allInnerTexts()).filter(Boolean).slice(-30)); say("labels", await page.getByRole("button").evaluateAll((all) => all.map((one) => one.getAttribute("aria-label")).filter(Boolean).slice(-30)));
  cli(["backend", "remove", id, "--stop-agents", "--json"], 200_000); await pause(5000); await see("removed");
} catch (error) { failed += 1; say("WRONG", error.stack); await see("at-the-end").catch(() => {}); }
say("words of the app", app?.errors ? fs.readFileSync(app.errors, "utf8").slice(-2500) : "");
const logs = path.join(home, ".dure", "backend", "logs", "backend.log"); if (failed && fs.existsSync(logs)) say("backend.log", fs.readFileSync(logs, "utf8").slice(-2500));
await app?.close().catch(() => {}); say("result", failed ? `WRONG: ${failed}` : "ok"); process.exit(failed ? 1 : 0);
