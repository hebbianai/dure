// Packs the command line on Windows, installs it in a throwaway home as the app does, uses and updates it. Throwaway.
import { spawn, spawnSync, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const bin = path.resolve(process.argv[2]), hmuxBin = path.resolve(process.argv[3]);
const root = fs.mkdtempSync(path.join(os.homedir(), "dure bundle "));
const home = path.join(root, "a person"); fs.mkdirSync(home);
let failed = 0;
const say = (what, value) => console.log(`## ${what}:`, typeof value === "string" ? value : JSON.stringify(value));
const expect = (what, right, seen) => { if (!right) failed += 1; say(`${right ? "ok" : "WRONG"} ${what}`, seen ?? ""); };
const revision = execFileSync("git", ["rev-parse", "HEAD"], { encoding: "utf8" }).trim();
const pack = (name, buildId) => {
  const at = Date.now(), out = path.join(root, name);
  const run = spawnSync(process.execPath, ["scripts/install-dure-cli.mjs", "--bundle", out], { encoding: "utf8", timeout: 200_000, env: { ...process.env,
    DURE_APP_CHANNEL: "stable", DURE_CLI_SOURCE_REVISION: revision, DURE_CONTROL_PLANE_BIN: path.join(bin, "dure-control-plane.exe"),
    DURE_HMUX_BIN: path.join(hmuxBin, "hmux.exe"), DURE_HMUX_RUNTIME_BIN: path.join(hmuxBin, "hmux-runtime.exe"), DURE_HMUX_BUILD_ID: `release-${revision}`, ...(buildId && { DURE_CLI_BUILD_ID: buildId }) } });
  expect(`pack ${name}`, run.status === 0, { ms: Date.now() - at, out: run.stdout.slice(-300), err: run.stderr.slice(-1800) });
  if (run.status !== 0) { say("result", "WRONG: not packed"); process.exit(1); }
  say("the bundle's folders", fs.readdirSync(out));
  const versions = fs.readdirSync(path.join(out, "versions"));
  expect("one version", versions.length === 1, versions);
  return path.join(out, "versions", versions[0]);
};
const env = { SystemRoot: process.env.SystemRoot, windir: process.env.SystemRoot, PATH: `${path.join(home, "AppData", "Roaming", "npm")};${process.env.PATH}`, PATHEXT: process.env.PATHEXT, ComSpec: process.env.ComSpec, USERPROFILE: home, HOME: home, LOCALAPPDATA: path.join(home, "AppData", "Local"), APPDATA: path.join(home, "AppData", "Roaming"), TEMP: process.env.TEMP, TMP: process.env.TMP, DURE_HOME: path.join(home, ".dure") };
const install = (version, what) => {
  const at = Date.now();
  const run = spawnSync(path.join(version, "bin", "node.exe"), [path.join(version, "bin", "lib", "dure-cli-bootstrap.mjs"), home, "stable"], { encoding: "utf8", env, timeout: 60_000 });
  expect(what, run.status === 0, { ms: Date.now() - at, out: run.stdout.slice(0, 200), err: run.stderr.slice(-1500) });
  return run.stdout;
};
const npmFolder = path.join(home, "AppData", "Roaming", "npm"); fs.mkdirSync(npmFolder, { recursive: true });
{ const at = Date.now(), run = spawnSync("npm.cmd", ["install", "-g", "--prefix", `"${npmFolder}"`, "@anthropic-ai/claude-code"], { shell: true, encoding: "utf8", timeout: 120_000 }); expect("npm's Claude", run.status === 0, { ms: Date.now() - at, files: fs.readdirSync(npmFolder), err: run.stderr.slice(-400) }); }
const share = path.join(home, ".local", "share", "hebbian-ide-cli"), dure = path.join(share, "bin", "dure.exe");
const first = pack("first");
install(first, "install");
expect("installed again: nothing to do", /"current"/.test(install(first, "install again")));
say("installed", { folders: fs.readdirSync(share), bin: fs.readdirSync(path.dirname(dure)), current: fs.readlinkSync(path.join(share, "current")) });
const use = (what, args, right = (run) => run.status === 0, options = {}) => {
  const at = Date.now(), run = spawnSync(dure, args, { encoding: "utf8", env, timeout: 60_000, ...options });
  expect(what, right(run), { status: run.status, ms: Date.now() - at, out: (run.stdout || "").slice(0, 700), err: (run.stderr || "").slice(-900) });
  return run;
};
const project = path.join(home, "a project"); fs.mkdirSync(project);
fs.writeFileSync(path.join(project, "README.md"), "hello\n");
const standin = spawn(process.execPath, ["probe/standin.mjs", root, home, project], { stdio: ["ignore", "inherit", "inherit"], env: { ...process.env, PATH: `${process.env.PATH};C:\\Program Files\\Git\\usr\\bin` } });
for (let i = 0; i < 100 && !fs.existsSync(path.join(root, "standin.json")); i += 1) await new Promise((done) => setTimeout(done, 100));
Object.assign(env, JSON.parse(fs.readFileSync(path.join(root, "standin.json"), "utf8")), { DISABLE_AUTOUPDATER: "1", CLAUDE_CODE_MAX_RETRIES: "0" });
use("dure --version", ["--version"]);
use("dure --version once more", ["--version"]);
const bash = spawnSync("C:\\Program Files\\Git\\bin\\bash.exe", ["-c", 'export PATH="$(cygpath "$D"):$PATH"; command -v dure; dure --version'], { encoding: "utf8", env: { ...env, D: path.dirname(dure) } });
expect("dure in Git Bash", bash.status === 0, bash.stdout + bash.stderr);
use("an unknown command keeps its words", ["no & such %PATH% \"command\""], (run) => run.status !== 0 && (run.stdout + run.stderr).includes("no & such %PATH% \"command\""));
const active = use("dure backend activate", ["backend", "activate", "--json"], undefined, { env: { ...env, DURE_APP_CHANNEL: "stable", DURE_APP_PROCESS_ID: `${process.pid}`, DURE_ORCHESTRATION_HOME: "" } });
say("the whole receipt", active.stdout);
use("dure projects list", ["projects", "list", "--json"]);
use("dure ls", ["ls"]);
{ const hmux = path.join(share, "current", "bin", "hmux.exe"), at = path.join(home, ".dure", "backend", "control-plane.json");
  const found = JSON.parse(fs.readFileSync(at, "utf8")).hmuxDiscoveryRoot ?? env.HMUX_DISCOVERY_ROOT; say("discovery root", { found, env: env.HMUX_DISCOVERY_ROOT, there: found && fs.existsSync(found) });
  for (const args of [["session", "list", "--probe-budget-ms", "1500"], ["session", "list", "--probe-budget-ms", "1500", "--catalog-query-json", JSON.stringify({ schemaVersion: 1, maxItems: 128, maxOutputBytes: 200000, prioritized: [] })]]) {
    const at = Date.now(), run = spawnSync(hmux, ["--discovery-root", found, "--json", ...args], { encoding: "utf8", env: { ...env, HMUX_DISCOVERY_ROOT: undefined }, timeout: 20_000 });
    say("hmux itself", { status: run.status, ms: Date.now() - at, out: run.stdout?.slice(0, 600), err: run.stderr?.slice(0, 600) }); } }
// An agent in a terminal, from the npm installation most people have. Nobody is signed in here.
for (const args of [["init", "-q", "-b", "main"], ["add", "."], ["-c", "user.name=probe", "-c", "user.email=probe@example.invalid", "commit", "-qm", "first"]]) execFileSync("git", args, { cwd: project });
use("projects register", ["projects", "register", "probe", "--path", project, "--json"]);
use("projects list with it", ["projects", "list"]);
const agent = (name, prompt, ...more) => use(`dure run ${name}`, ["run", "--project", "probe", "--provider", "claude", "--runtime", "terminal", "--name", name, ...more, "--no-parent", "--json", prompt], undefined, { cwd: project });
const waitFor = async (seconds, look) => { for (const end = Date.now() + seconds * 1000; Date.now() < end; await new Promise((done) => setTimeout(done, 700))) { const seen = look(); if (seen) return seen; } };
const read = (name) => spawnSync(dure, ["read", name], { encoding: "utf8", env, timeout: 20_000 });
const shows = async (what, name, words, seconds = 25) => { const at = Date.now(), seen = await waitFor(seconds, () => { const run = read(name); return run.stdout.includes(words) && run.stdout; }); expect(what, Boolean(seen), { ms: Date.now() - at }); if (!seen) { const run = read(name); console.log(run.stdout.slice(0, 2500), run.stderr.slice(0, 800)); } return seen; };
const ran = agent("first-one", "Please READ:the readme.");
say("the run", (ran.stdout || "").slice(0, 1500));
const screen = await shows("Claude read the file and answered", "first-one", "it says hello"); if (screen) console.log(screen.slice(0, 1800));
use("dure ls with it", ["ls"]);
use("dure send", ["send", "first-one", "And a second message."]);
await shows("the second message is answered", "first-one", "Noted by the stand-in");
use("dure wait", ["wait", "first-one", "--timeout", "20"], () => true);
agent("second-one", "Please READ:the readme.", "--worktree", "second");
await shows("the one in a worktree answered", "second-one", "it says hello");
use("worktrees", ["worktrees"], () => true); console.log(execFileSync("git", ["worktree", "list"], { cwd: project, encoding: "utf8" }));
use("dure stop", ["stop", "first-one", "--keep", "--yes"]);
use("dure ls after the stop", ["ls"]);
use("a message to the stopped one", ["send", "first-one", "Are you there?"], () => true);
if (fs.existsSync(path.join(root, "requests.log"))) for (const line of fs.readFileSync(path.join(root, "requests.log"), "utf8").trim().split("\n")) say("Claude asked", line.slice(0, 700));
say("processes", spawnSync("powershell", ["-NoProfile", "-Command", "Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'dure|hmux|claude' } | Select-Object Name,ProcessId,ParentProcessId | ConvertTo-Json -Compress"], { encoding: "utf8" }).stdout);
use("dure doctor", ["doctor"], () => true);
// An update while a `dure` runs.
const long = spawn(dure, ["mcp"], { env, stdio: ["pipe", "ignore", "ignore"] });
await new Promise((done) => setTimeout(done, 1500));
fs.appendFileSync(path.join(bin, "dure-command.exe"), "another build");
fs.appendFileSync("cli/skills/dure/SKILL.md", "\n");
const second = pack("second");
expect("another version", path.basename(second) !== path.basename(first), path.basename(second));
install(second, "update while dure runs");
expect("current is the new one", path.basename(fs.readlinkSync(path.join(share, "current")).replace(/\\$/, "")) === path.basename(second));
say("the long one", { exit: long.exitCode }); say("commands", fs.readdirSync(path.dirname(dure)));
use("dure --version after the update", ["--version"]);
long.stdin.end(); await new Promise((done) => (long.exitCode === null ? long.once("exit", done) : done()));
// An update that stopped between the two moves.
fs.renameSync(path.join(share, "current"), path.join(share, ".current-previous"));
install(second, "after an update that stopped halfway");
expect("current is back", fs.existsSync(path.join(share, "current", "bin", "node.exe")));
const file = path.join(home, ".dure", "backend", "control-plane.json");
if (fs.existsSync(file)) { const { processId, pid } = JSON.parse(fs.readFileSync(file, "utf8")); say("the backend", { processId, pid }); const id = Number(processId ?? pid); if (id > 1) { let runs = true; try { process.kill(id, 0); } catch { runs = false; } expect("the backend outlived the command that started it", runs); if (runs) process.kill(id); } }
say("result", failed ? `WRONG ${failed}` : "all right");
standin.kill();
process.exit(failed ? 1 : 0);
