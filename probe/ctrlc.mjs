import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs"; import http from "node:http"; import os from "node:os"; import path from "node:path";
const root = fs.mkdtempSync(path.join(os.tmpdir(), "ctrlc-")); const project = path.join(root, "project"); fs.mkdirSync(project);
execFileSync("git", ["init", "-q", "-b", "main"], { cwd: project });
const find = (dir, name) => fs.readdirSync(dir, { recursive: true }).map(String).filter((f) => path.basename(f) === name).map((f) => path.join(dir, f));
const pkg = path.resolve("codexpkg/node_modules"); const native = find(pkg, "codex.exe")[0]; const wrapper = path.join(pkg, "@openai/codex/bin/codex.js");
console.log("PROBE", execFileSync(native, ["--version"], { encoding: "utf8" }).trim());
for (const [how, program] of [["exe", [native]], ["npm", [process.execPath, wrapper]]]) for (const what of ["stop", "leave"]) {
  const home = path.join(root, `${how}-${what}`); fs.mkdirSync(home); const ready = path.join(home, "asked");
  // A turn that has started and never ends: the answer begins and stands still.
  const model = http.createServer((request, response) => { request.resume(); if (!request.url.endsWith("/responses")) return response.writeHead(404).end(); response.writeHead(200, { "content-type": "text/event-stream" }); response.write('event: response.created\ndata: {"type":"response.created","response":{"id":"r1"}}\n\n'); fs.writeFileSync(ready, ""); });
  await new Promise((done) => model.listen(0, "127.0.0.1", done));
  fs.writeFileSync(path.join(home, "config.toml"), ['model = "gpt-5.5"', 'model_provider = "stand-in"', "check_for_update_on_startup = false", 'approval_policy = "never"', 'sandbox_mode = "danger-full-access"', "[model_providers.stand-in]", 'name = "Stand-in"', `base_url = "http://127.0.0.1:${model.address().port}/v1"`, 'wire_api = "responses"', "requires_openai_auth = false", "[analytics]", "enabled = false", ""].join("\n"));
  // As the backend: a process group of its own, which ignores Ctrl+C.
  const child = spawn(path.resolve(process.argv[2]), [what, ready, ...program, "exec", "--json", "say hello"], { cwd: project, detached: true, windowsHide: true, env: { ...process.env, CODEX_HOME: home } });
  let output = ""; child.stdout.on("data", (d) => (output += d)); child.stderr.on("data", (d) => (output += d));
  const code = await new Promise((done) => child.on("close", done));
  console.log(`PROBE ==== ${how} ${what} (driver ${code})\n${output.trim()}`); model.closeAllConnections(); model.close();
}
