// Which name do the real programs give a folder? No sign-in, nothing sent.
import { spawn, spawnSync } from "node:child_process"; import fs from "node:fs"; import os from "node:os"; import path from "node:path";
const home = fs.mkdtempSync(path.join(os.tmpdir(), "Keys")); const work = "C:\\Work\\Demo Project"; fs.mkdirSync(path.join(work, "Sub"), { recursive: true });
spawnSync("git", ["init", "-q", work]);
const env = { ...process.env, USERPROFILE: home, HOME: home, CODEX_HOME: path.join(home, ".codex") }; delete env.CLAUDE_CONFIG_DIR; fs.mkdirSync(env.CODEX_HOME);
const file = path.join(home, ".claude.json");
for (const cwd of [work, "c:\\work\\demo project", "C:\\Work\\Demo Project\\Sub"]) {
  fs.rmSync(file, { force: true });
  const r = spawnSync("claude mcp add -s local probe -- cmd /c echo", { cwd, env, shell: true, encoding: "utf8", timeout: 40000 });
  console.log("CLAUDE", JSON.stringify(cwd), r.status, JSON.stringify((r.stdout + r.stderr).slice(0, 200)), "KEYS", JSON.stringify(Object.keys(JSON.parse(fs.readFileSync(file, "utf8")).projects ?? {})));
}
// Whether each spelling counts as trusted: the program names the setting it misses.
fs.mkdirSync(path.join(work, ".claude"), { recursive: true }); fs.writeFileSync(path.join(work, ".claude", "settings.json"), JSON.stringify({ permissions: { allow: ["Bash(echo:*)"] } }));
for (const key of [null, "C:\\Work\\Demo Project", "C:/Work/Demo Project", "c:/work/demo project"]) {
  fs.writeFileSync(file, JSON.stringify({ projects: key ? { [key]: { hasTrustDialogAccepted: true } } : {} }));
  const r = spawnSync("claude -p hi", { cwd: work, env, shell: true, encoding: "utf8", timeout: 40000 });
  console.log("TRUST", JSON.stringify(key), JSON.stringify((r.stdout + r.stderr).slice(0, 420)));
}
const ask = (cwd) => new Promise((done) => {
  const child = spawn("codex app-server", { cwd, env, shell: true }); let out = "", err = "", sent = 0;
  const end = () => { clearTimeout(timer); spawnSync("taskkill", ["/T", "/F", "/PID", String(child.pid)]); done(/"id":2/.test(out) ? (/"model":("[^"]*"|null)/.exec(out.slice(out.indexOf('"id":2')))?.[1] ?? "none") : `no answer ${out.slice(-200)} ${err.slice(-300)}`); };
  const timer = setTimeout(end, 15000); child.stderr.on("data", (d) => (err += d));
  child.stdout.on("data", (d) => { out += d; if (/"id":1\b/.test(out) && !sent++) child.stdin.write(`${JSON.stringify({ method: "initialized" })}\n${JSON.stringify({ id: 2, method: "config/read", params: { cwd, includeLayers: false } })}\n`); if (/"id":2\b.*\n/.test(out)) end(); });
  child.stdin.write(`${JSON.stringify({ id: 1, method: "initialize", params: { clientInfo: { name: "p", version: "1" } } })}\n`);
});
fs.mkdirSync(path.join(work, ".codex"), { recursive: true }); fs.writeFileSync(path.join(work, ".codex", "config.toml"), 'model = "from-the-project"\n');
const entries = { exact: { [work]: "trusted" }, lower: { [work.toLowerCase()]: "trusted" }, slashes: { "C:/Work/Demo Project": "trusted" }, "exact yes, lower no": { [work]: "trusted", [work.toLowerCase()]: "untrusted" }, "exact no, lower yes": { [work]: "untrusted", [work.toLowerCase()]: "trusted" }, none: {} };
for (const [name, projects] of Object.entries(entries)) {
  fs.writeFileSync(path.join(env.CODEX_HOME, "config.toml"), Object.entries(projects).map(([key, level]) => `[projects.'${key}']\ntrust_level = "${level}"\n`).join("\n"));
  console.log("CODEX", name, "->", await ask(work));
}
