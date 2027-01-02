// Starts the real backend on Windows as Dure's command line does, asks it over its pipe, and ends it. Throwaway.
import { spawn, spawnSync } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";

const bin = path.resolve(process.argv[2]), hmuxBin = path.resolve(process.argv[3]);
const home = path.join(os.homedir(), ".dure-probe");
const exe = (folder, name) => fs.realpathSync.native(path.join(folder, `${name}.exe`));
const programs = path.join(os.homedir(), "dure-probe-bin"); fs.mkdirSync(programs, { recursive: true });
const installed = (folder, name) => { fs.copyFileSync(path.join(folder, `${name}.exe`), path.join(programs, `${name}.exe`)); return exe(programs, name); };
for (const file of [path.join(bin, "dure-control-plane.exe")]) console.log("## access where it was built:", spawnSync("icacls", [file], { encoding: "utf8" }).stdout);
const [plane, hmux, runtime] = [installed(bin, "dure-control-plane"), installed(hmuxBin, "hmux"), installed(hmuxBin, "hmux-runtime")];
console.log("## access in the profile:", spawnSync("icacls", [plane], { encoding: "utf8" }).stdout);
const discovery = path.join(home, "state", "hmux-hosts");
const { createPrivateFolder, ensureAppRoot } = await import("../cli/lib/app-control-location.mjs"); ensureAppRoot(home); fs.mkdirSync(path.dirname(discovery), { recursive: true }); createPrivateFolder(discovery);
const say = (what, value) => console.log(`## ${what}:`, typeof value === "string" ? value : JSON.stringify(value));
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const common = ["--home", home, "--hmux-bin", hmux, "--hmux-runtime-bin", runtime, "--hmux-discovery-root", discovery];
let failed = 0;
const expect = (what, right, seen) => { if (!right) failed += 1; say(`${right ? "ok" : "WRONG"} ${what}`, seen ?? ""); };

const identity = spawnSync(plane, ["identity"], { encoding: "utf8" });
expect("identity", identity.status === 0, identity.stdout.slice(0, 200) + identity.stderr);
const preflight = spawnSync(plane, ["preflight", ...common], { encoding: "utf8", timeout: 20_000 });
expect("preflight", preflight.status === 0, preflight.stdout.slice(0, 900) + preflight.stderr);
if (preflight.status === 0) {
  const seen = JSON.parse(preflight.stdout).hmuxIdentity;
  const stat = fs.statSync(hmux, { bigint: true });
  const ours = { d: `${stat.dev}`, i: `${stat.ino}`, s: `${stat.size}`, m: `${stat.mtimeNs / 1_000_000_000n}:${stat.mtimeNs % 1_000_000_000n}`, p: hmux };
  const theirs = { d: seen.executableDevice, i: seen.executableInode, s: seen.executableSize, m: seen.executableModified, p: seen.executablePath };
  expect("the backend counts hmux.exe as Node does", JSON.stringify(ours) === JSON.stringify(theirs), { ours, theirs });
}

const log = fs.openSync("serve.log", "w");
const started = Date.now();
const child = spawn(plane, ["serve", "--launch-executable", plane, ...common], { cwd: os.homedir(), detached: true, windowsHide: true, stdio: ["ignore", log, log] });
let ended; child.on("exit", (code) => { ended = code; });
const file = path.join(home, "backend", "control-plane.json");
while (!fs.existsSync(file) && ended === undefined && Date.now() - started < 40_000) await sleep(50);
expect("a descriptor", fs.existsSync(file), `after ${Date.now() - started} ms, exit ${ended}`);
if (fs.existsSync(file)) {
  const descriptor = JSON.parse(fs.readFileSync(file, "utf8"));
  say("descriptor", descriptor);
  const key = createHash("sha256").update(descriptor.generation).digest("hex").slice(0, 32);
  const secret = fs.readFileSync(path.join(home, "backend", "local-names"));
  const name = `\\\\.\\pipe\\dure-${createHash("sha256").update(secret).update(`cp.${key}.sock`).update(Buffer.from([0])).digest("hex").slice(0, 32)}`;
  expect("the pipe's name as the command line computes it", name === descriptor.socketPath);
  const ask = (operation, body, requiredCapabilities = []) => new Promise((done) => {
    const at = Date.now(), chunks = [];
    const socket = net.connect(descriptor.socketPath, () => socket.write(`${JSON.stringify({
      schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.request", requestId: randomUUID(), operation,
      expected: { backendId: descriptor.backendId, generation: descriptor.generation, protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } }, requiredCapabilities },
      body })}\n`));
    const end = (how) => { clearTimeout(timer); socket.destroy(); let text = Buffer.concat(chunks).toString(); try { const { backend, apiVersion, ...rest } = JSON.parse(text); text = JSON.stringify(rest); } catch {} done({ how, ms: Date.now() - at, text }); };
    const timer = setTimeout(() => end("timeout"), 15_000);
    socket.on("data", (chunk) => chunks.push(chunk)); socket.on("end", () => end("end")); socket.on("error", (error) => end(String(error)));
  });
  for (let round = 0; round < 3; round += 1) {
    const ping = await ask("backend.ping", { schemaVersion: 1 });
    expect("ping", /"kind":"dure.backend.response"/.test(ping.text) && !/"error":\{/.test(ping.text), { ...ping, text: ping.text.slice(0, round ? 120 : 700) });
  }
  const many = await Promise.all(Array.from({ length: 40 }, () => ask("backend.ping", { schemaVersion: 1 })));
  expect("40 at once", many.every((one) => one.how === "end" && one.text.length > 50), many.map((one) => one.ms).sort((a, b) => a - b).slice(-3));
  // As the command line reaches it: through our own program.
  const hex = Buffer.from(descriptor.socketPath, "utf8").toString("hex");
  const line = (operation, body = { schemaVersion: 1 }) => `${JSON.stringify({ schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.request", requestId: randomUUID(), operation, expected: { backendId: descriptor.backendId, generation: descriptor.generation, protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } }, requiredCapabilities: [] }, body })}\n`;
  for (let round = 0; round < 3; round += 1) {
    const at = Date.now(), through = spawnSync(plane, ["gateway", "--socket-hex", hex, "--expected-generation", descriptor.generation], { input: line("backend.ping"), encoding: "utf8", timeout: 20_000, windowsHide: true });
    expect("ping through the gateway", through.status === 0 && !/"error":\{/.test(through.stdout) && through.stdout.length > 50, { status: through.status, ms: Date.now() - at, text: through.stdout.slice(0, 120), err: through.stderr });
  }
  for (const [what, name] of [["nobody's pipe", descriptor.socketPath.slice(0, -4) + "0000"], ["another kind of name", String.raw`\\.\pipe\something`]]) {
    const at = Date.now(), refused = spawnSync(plane, ["gateway", "--socket-hex", Buffer.from(name).toString("hex"), "--expected-generation", descriptor.generation], { stdio: ["pipe", "pipe", "pipe"], input: line("backend.ping"), encoding: "utf8", timeout: 20_000 });
    expect(what, refused.status > 0 && refused.stdout === "", { status: refused.status, ms: Date.now() - at, err: refused.stderr });
  }
  const project = path.join(os.homedir(), "Demo Project");
  spawnSync("git", ["init", "-q", project]); fs.writeFileSync(path.join(project, "readme.md"), "hello\n");
  for (const [operation, body] of [
    ["projects.list", { schemaVersion: 1, maxItems: 64 }],
    ["projects.register", { schemaVersion: 1, projectId: "demo", displayName: "Demo", root: fs.realpathSync.native(project) }],
    ["projects.list", { schemaVersion: 1, maxItems: 64 }],
    ["sessions.list", { schemaVersion: 1, maxItems: 128, probeBudgetMs: 1500, prioritized: [] }],
  ]) {
    const said = await ask(operation, body); say(`${operation} over the pipe`, { how: said.how, ms: said.ms, text: said.text.slice(0, 700) });
    if (operation === "projects.register") continue;
    for (let round = 0; round < 6; round += 1) { const at = Date.now(), through = spawnSync(plane, ["gateway", "--socket-hex", hex, "--expected-generation", descriptor.generation], { input: line(operation, body), encoding: "utf8", timeout: 20_000, windowsHide: true });
      let whole = true; try { JSON.parse(through.stdout); } catch { whole = false; }
      expect(`${operation} through the gateway`, through.status === 0 && whole, { status: through.status, ms: Date.now() - at, bytes: through.stdout.length, whole, err: through.stderr }); }
  }
  // The one that serves is not in the job of the one that was started, and outlives it.
  say("processes", spawnSync("powershell", ["-NoProfile", "-Command", "Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'dure|hmux' } | Select-Object Name,ProcessId,ParentProcessId | ConvertTo-Json -Compress"], { encoding: "utf8" }).stdout);
  say("started / serves", [child.pid, descriptor.processId]);
  const second = spawnSync(plane, ["serve", "--launch-executable", plane, ...common, "--expected-generation", descriptor.generation], { encoding: "utf8", timeout: 30_000 });
  say("a second one of the same generation", { status: second.status, said: (second.stdout + second.stderr).slice(0, 400) });
  say("files", fs.readdirSync(path.join(home, "backend")));
  process.kill(descriptor.processId); await sleep(500);
}
say("log", fs.readFileSync("serve.log", "utf8").slice(0, 4000));
for (const name of fs.existsSync(path.join(home, "backend")) ? fs.readdirSync(path.join(home, "backend")) : []) if (/log|run/.test(name)) { const at = path.join(home, "backend", name); if (fs.statSync(at).isFile()) say(name, fs.readFileSync(at, "utf8").slice(0, 2500)); }
if (ended === undefined && child.exitCode === null) try { process.kill(child.pid); } catch {}
say("failed", failed); process.exit(failed ? 1 : 0);
