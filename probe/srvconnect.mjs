// A release build on hosted Windows: a server that was set up again shows another key; what Connect asks, and the server works after it. Throwaway.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { pathToFileURL } from "node:url";
const lib = await import(pathToFileURL(path.resolve("scripts/qa/lib/windows-desktop.mjs")));
const out = process.env.PROBE_OUT; fs.mkdirSync(out, { recursive: true });
setTimeout(() => { console.log("## WRONG out of time"); process.exit(3); }, 900_000).unref();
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
const dialog = () => page.getByRole("dialog").last();
const said = async () => (await dialog().innerText().catch(() => "")).replace(/\n{2,}/g, "\n");
const checked = () => until(60, async () => { const now = await said(); return now && !/Checking /.test(now) ? now : undefined; });
const buttons = async () => say("buttons", (await page.getByRole("button").allInnerTexts()).map((one) => one.trim()).filter(Boolean).slice(-25));
const wsl = (text) => spawnSync("wsl.exe", ["-d", "Ubuntu-24.04", "-u", "root", "--", "bash", "-c", text], { encoding: "utf8" });
try {
  await open("first"); await until(60, () => fs.existsSync(dure)); expect("the app answers the command line", await until(120, () => spawnSync(dure, ["client", "observe", "--json"], { encoding: "utf8", env, timeout: 30_000 }).status === 0), "");
  const added = cli(["client", "host", "add", "--hostname", "127.0.0.1", "--user", "person", "--port", "2222", "--identity-file", path.join(from, "key"), "--name", "Build box", "--fingerprint", fingerprint, "--json"]); expect("the server is added", added.status === 0, "");
  wsl("rm -f /etc/ssh/ssh_host_*; ssh-keygen -A >/dev/null; kill $(cat /run/sshd.pid)"); await pause(2000); const log = fs.openSync(path.join(home, "sshd.log"), "w"); spawn("wsl.exe", ["-d", "Ubuntu-24.04", "-u", "root", "--", "bash", "-c", "mkdir -p /run/sshd; exec /usr/sbin/sshd -D -e -p 2222"], { stdio: ["ignore", log, log], windowsHide: true }).unref();
  const greets = () => new Promise((done) => { const one = net.connect(2222, "127.0.0.1"); const end = (words) => { one.destroy(); done(words); }; one.setTimeout(8000, () => end("")); one.on("error", () => end("")); one.on("data", (data) => end(String(data).trim())); });
  const shown = () => wsl("ssh-keyscan -t ed25519 -p 2222 127.0.0.1 2>/dev/null").stdout.trim();
  const up = await until(60, async () => { const one = shown(); return one && !one.includes(blob) && (await greets()).startsWith("SSH-") ? one : undefined; }); expect("the server shows its new key", Boolean(up), `${up ?? shown()} ${fs.readFileSync(path.join(home, "sshd.log"), "utf8").slice(-600)}`); if (!up) throw new Error("no server to try Connect with");
  say("its new key", wsl("ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub").stdout.trim());
  await backends(); await page.getByRole("button", { name: "Set up…", exact: true }).first().click({ timeout: 10_000 }); await pause(1200);
  await checked(); const now1 = await said(); if (!/isn't the one Dure trusts/.test(now1)) await dialog().getByText("Details").click().catch(() => {});
  const refused = await said(); await see("another-key"); expect("the dialog names the other key", /isn't the one Dure trusts/.test(refused), refused); say("the dialog's version", /Dure (\d+\.\d+\.\d+)/.exec(refused)?.[1]); expect("this build has #5581", (/Dure 0\.3\.(\d+)/.exec(refused)?.[1] ?? 0) >= 156, ""); say("its own sentence", /isn't the one Dure trusts/.test(now1));
  // Before #5581 the dialog has no Connect of its own; the Host's row has the same one.
  if (await dialog().getByRole("button", { name: "Connect", exact: true }).count()) await press("Connect", dialog()); else { await press("Cancel", dialog()); await pause(800); await press("Connect", page.locator("[data-backend-host-row]").filter({ hasText: "Build box" }).first()).catch(() => {}); if (!(await page.getByRole("dialog").count()) || (await page.getByRole("button", { name: "Connect", exact: true }).count())) await page.getByRole("button", { name: "Connect", exact: true }).first().click({ timeout: 8000 }).catch((e) => say("no Connect on the page", e.message.slice(0, 160))); }
  await pause(6000); await see("connect"); await buttons(); await pause(15_000); await see("connect-later"); await buttons();
  expect("Connect doesn't end for lack of files", !/does not carry|provision_bundle/.test(await words()), "");
  // The steps, as a person goes through them after asking whoever runs the server.
  const mine = path.join(home, ".ssh", "known_hosts"), kept = () => { try { return fs.readFileSync(mine, "utf8"); } catch { return ""; } }; const newBlob = up.split(" ").at(-1);
  say("own known_hosts before", String(kept().length)); await press("Show steps"); await pause(1500); await see("steps");
  const steps = (await page.getByRole("alert").allInnerTexts()).concat(await page.getByRole("dialog").allInnerTexts()).join(" | "); say("steps", steps.slice(0, 1500));
  await page.getByRole("button", { name: "Open in terminal", exact: true }).last().click({ timeout: 10_000 }).catch((e) => { failed += 1; say("WRONG open in terminal", e.message.slice(0, 300)); });
  await pause(9000); await see("typed"); await page.keyboard.press("Enter"); await pause(8000); await see("asked"); await page.keyboard.type("yes"); await page.keyboard.press("Enter");
  expect("the new key is kept after yes", await until(40, () => kept().includes(newBlob)), kept().slice(0, 300)); await pause(4000); await see("logged-in"); await page.keyboard.type("echo on-$(uname)"); await page.keyboard.press("Enter"); await pause(3000); await see("in-the-server");
  await pause(8000); await see("after"); await backends(); const row = page.locator("[data-backend-host-row]").filter({ hasText: "Build box" }).first(); await row.getByRole("button", { name: "Set up…", exact: true }).click({ timeout: 10_000 }).catch((e) => say("WRONG set up", e.message.slice(0, 200))); await pause(1200);
  const now = await checked(); await see("set-up-again"); expect("after Connect the server can be set up", Boolean(now) && !/couldn't check|isn't the one/.test(now), (now ?? "").slice(0, 600));
} catch (error) { failed += 1; say("WRONG", error.stack); await see("at-the-end").catch(() => {}); }
await app?.close().catch(() => {}); say("result", failed ? `WRONG: ${failed}` : "ok"); process.exit(failed ? 1 : 0);
