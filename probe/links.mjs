// Do Codex and Claude keep a settings folder whose parts are linked to another one? Real programs, a model of our own, no Dure. Throwaway.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { pathToFileURL } from "node:url";
const which = process.argv[2], home = process.env.USERPROFILE, root = fs.mkdtempSync(path.join(home, "probe "));
setTimeout(() => { console.log("## WRONG out of time"); process.exit(3); }, 540_000).unref();
const pause = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = 0;
const say = (what, value = "") => console.log(`## ${what}:`, typeof value === "string" ? value : JSON.stringify(value));
const expect = (what, right, seen = "") => { if (!right) failed += 1; say(`${right ? "ok" : "WRONG"} ${what}`, seen); };
const npm = path.join(process.env.APPDATA, "npm"), tools = path.join(root, "tools"); fs.mkdirSync(npm, { recursive: true }); fs.mkdirSync(tools);
const install = (args, cwd) => { const run = spawnSync("npm.cmd", ["install", ...args], { shell: true, cwd, encoding: "utf8", timeout: 300_000 }); expect(`npm install ${args.at(-1)}`, run.status === 0, run.stderr.slice(-400)); };
install(["-g", "--prefix", `"${npm}"`, which === "codex" ? "@openai/codex" : "@anthropic-ai/claude-code"]); install(["node-pty"], tools);
const pty = createRequire(path.join(tools, "x.js"))("node-pty");
const project = path.join(home, "a project"); fs.mkdirSync(project, { recursive: true }); fs.writeFileSync(path.join(project, "README.md"), "hello\n");
for (const args of [["init", "-q", "-b", "main"], ["add", "."], ["-c", "user.name=probe", "-c", "user.email=probe@example.invalid", "commit", "-qm", "first"]]) execFileSync("git", args, { cwd: project });

const plan = which === "codex"
  ? { main: ".codex", variable: "CODEX_HOME", folders: ["attachments", "memories", "plugins", "rules", "sessions", "shell_snapshots", "skills", "vendor_imports", "packages/standalone"], files: ["history.jsonl", "session_index.jsonl"], own: ["config.toml", "auth.json"] }
  : { main: ".claude", variable: "CLAUDE_CONFIG_DIR", folders: ["agents", "commands", "file-history", "hooks", "output-styles", "plans", "plugins", "projects", "rules", "session-env", "sessions", "shell-snapshots", "skills", "tasks"], files: ["history.jsonl"], own: [".credentials.json", ".claude.json", "settings.json"] };
const main = path.join(home, plan.main), second = path.join(home, "probe second", which); fs.mkdirSync(main, { recursive: true }); fs.mkdirSync(second, { recursive: true });
const env = { ...process.env, PATH: `${npm};${process.env.PATH}`, DISABLE_AUTOUPDATER: "1", CLAUDE_CODE_MAX_RETRIES: "0" };
for (const name of ["GITHUB_ACTIONS", "CI", "NODE_OPTIONS", "HOME", "SHELL"]) delete env[name];
if (which === "codex") {
  const { replyCodexResponse } = await import(pathToFileURL(path.resolve("scripts/qa/lib/codex-responses-reply.mjs")));
  let asked = 0;
  const model = http.createServer(async (request, response) => {
    let bytes = ""; for await (const chunk of request) bytes += chunk;
    if (request.method !== "POST" || !/responses/.test(request.url)) { response.writeHead(404); response.end("{}"); return; }
    asked += 1; replyCodexResponse(response, { type: "message", id: `item-${asked}`, role: "assistant", content: [{ type: "output_text", text: `ANSWER-${asked}-GIVEN` }] }, `response-${asked}`);
  });
  await new Promise((r) => model.listen(0, "127.0.0.1", r));
  const real = fs.realpathSync.native(project);
  fs.writeFileSync(path.join(main, "config.toml"), ['model = "gpt-5.5"', 'model_provider = "stand-in"', "check_for_update_on_startup = false", 'approval_policy = "never"', 'sandbox_mode = "danger-full-access"', "[notice]", "hide_full_access_warning = true", "[notice.model_migrations]", '"gpt-5.5" = "gpt-6-sol"', `[projects.'${real}']`, 'trust_level = "trusted"', "[model_providers.stand-in]", 'name = "Stand-in"', `base_url = "http://127.0.0.1:${model.address().port}/v1"`, 'wire_api = "responses"', "requires_openai_auth = false", "[analytics]", "enabled = false", ""].join("\n"));
  env.CODEX_SQLITE_HOME = main;
} else {
  spawn(process.execPath, ["probe/standin.mjs", root, home, project], { stdio: ["ignore", "inherit", "inherit"], env: { ...process.env, PATH: `${process.env.PATH};C:\\Program Files\\Git\\usr\\bin` } }).unref();
  for (let i = 0; i < 200 && !fs.existsSync(path.join(root, "standin.json")); i += 1) await pause(100);
  Object.assign(env, JSON.parse(fs.readFileSync(path.join(root, "standin.json"), "utf8")));
}
// The second folder, linked as Dure links it on macOS and Linux: folders by a link, the two logs by a second name.
for (const name of plan.folders) { const to = path.join(main, name), from = path.join(second, name); fs.mkdirSync(to, { recursive: true }); fs.mkdirSync(path.dirname(from), { recursive: true }); fs.symlinkSync(to, from, "junction"); }
for (const name of plan.files) { fs.appendFileSync(path.join(main, name), ""); fs.linkSync(path.join(main, name), path.join(second, name)); }
for (const name of plan.own) { const from = name === ".claude.json" ? path.join(home, name) : path.join(main, name); if (fs.existsSync(from)) fs.copyFileSync(from, path.join(second, name)); }

const look = (when) => {
  for (const name of plan.folders) { const at = path.join(second, name); let seen; try { seen = { link: fs.lstatSync(at).isSymbolicLink(), same: fs.realpathSync.native(at) === fs.realpathSync.native(path.join(main, name)), holds: fs.readdirSync(at).length }; } catch (e) { seen = { error: e.code }; } expect(`${when}: folder ${name} is still the link`, seen.link && seen.same, seen); }
  for (const name of plan.files) { const a = fs.statSync(path.join(main, name), { bigint: true }), b = fs.statSync(path.join(second, name), { bigint: true }); expect(`${when}: file ${name} is still one file`, a.ino === b.ino && a.nlink === 2n, { same: a.ino === b.ino, names: Number(a.nlink), bytes: [Number(a.size), Number(b.size)] }); }
  const known = new Set([...plan.folders.map((one) => one.split("/")[0]), ...plan.files, ...plan.own]);
  say(`${when}: what else it made there`, fs.readdirSync(second, { withFileTypes: true }).filter((one) => !known.has(one.name)).map((one) => one.name + (one.isDirectory() ? "/" : "")).join(" "));
};
const plain = (text) => text.replace(/\x1b\[(\d*)C/g, " ").replace(/\x1b\][^\x07\x1b]*(\x07|\x1b\\)/g, "").replace(/\x1b[[(][0-9;?<>=!]*[ -/]*[@-~]/g, "").replace(/\s+/g, " ");
const exe = path.join(npm, fs.readdirSync(npm, { recursive: true }).map(String).find((one) => (which === "codex" ? /codex\.exe$/ : /claude\.exe$/).test(one)) ?? "missing");
say("program", `${exe} ${spawnSync(exe, ["--version"], { encoding: "utf8", env }).stdout?.trim()}`);
const run = async (name, folder, args, steps) => {
  const own = { ...env }; if (folder) own[plan.variable] = folder; let seen = "";
  const it = pty.spawn(exe, args, { cwd: project, env: own, cols: 140, rows: 45 }); let over; it.onData((data) => { seen += data; }); it.onExit((end) => { over = end; });
  const sees = async (words, seconds, from = 0) => { for (const end = Date.now() + seconds * 1000; Date.now() < end && !over; await pause(300)) if (words.test(plain(seen.slice(from)))) return true; return words.test(plain(seen.slice(from))); };
  await pause(8000);
  for (const [text, words] of steps) { const from = seen.length; it.write(text); await pause(1200); it.write("\r"); expect(`${name}: after "${text}"`, await sees(words, 40, from), plain(seen.slice(from)).slice(-500)); await pause(1500); }
  if (!steps.length) say(`${name}: shows`, plain(seen).slice(-900));
  const shown = plain(seen); it.write("\x03"); await pause(700); it.write("\x03"); await pause(2500); if (!over) { say(`${name}: ended by us`); it.kill(); await pause(1500); }
  return shown;
};
const answer = which === "codex" ? /ANSWER-\d+-GIVEN/ : /Noted by the stand-in/;
try {
  look("before");
  await run("first start in the second folder", second, [], [["FIRST-WORDS please", answer], ...(which === "codex" ? [["/rename Probe name", /Probe name/]] : [])]); look("after the first start");
  const again = which === "codex" ? ["resume", "--last"] : ["--continue"];
  const back = await run("going on in the second folder", second, again, [["SECOND-WORDS please", answer]]); expect("it shows the conversation", /FIRST-WORDS/.test(back)); look("after going on");
  const other = await run("going on in the person's own folder", undefined, again, [["THIRD-WORDS please", answer]]); expect("the other folder shows the conversation", /FIRST-WORDS/.test(other) && /SECOND-WORDS/.test(other)); look("after the other folder");
  const third = await run("and back in the second folder", second, again, []); expect("the second folder shows the other's words", /THIRD-WORDS/.test(third)); look("at the end");
  for (const name of plan.files) say(`${name} holds`, fs.readFileSync(path.join(second, name), "utf8").slice(0, 900));
  const store = path.join(main, which === "codex" ? "sessions" : "projects"); say("conversations", fs.readdirSync(store, { recursive: true }).map(String).filter((one) => one.endsWith(".jsonl")));
  if (which === "codex") for (const file of fs.readdirSync(store, { recursive: true }).map(String).filter((one) => one.endsWith(".jsonl"))) say("its first line", fs.readFileSync(path.join(store, file), "utf8").split("\n")[0].slice(0, 500));
} catch (error) { failed += 1; say("WRONG stopped", String(error.stack).slice(0, 900)); }
say("done", `${failed} wrong`); process.exit(failed ? 1 : 0);
