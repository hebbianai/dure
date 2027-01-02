// unpacks.mjs NODE ROUNDS: how many unpackings never end? Throwaway (#1954).
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
const [node, rounds] = process.argv.slice(2);
const root = fs.mkdtempSync(path.join(os.tmpdir(), "unpack-"));
const size = 1024 * 1024 * 1024, entry = "package/claude.exe";
const url = "https://registry.npmjs.org/@anthropic-ai/claude-agent-sdk-win32-x64/-/claude-agent-sdk-win32-x64-0.3.353.tgz";
const uv = spawnSync(node, ["-p", "process.version + ' uv ' + process.versions.uv"], { encoding: "utf8" }).stdout.trim();
let done = 0, hung = 0, wrong = 0; const took = [];
for (let i = 0; i < Number(rounds); i += 1) {
  const target = path.join(root, `out-${i}`); const from = Date.now();
  const child = spawn(node, [path.join(import.meta.dirname, "unpack.mjs"), url, entry, String(size), target], { stdio: ["pipe", "inherit", "inherit"] });
  const end = await Promise.race([new Promise((resolve) => child.once("exit", resolve)), new Promise((resolve) => setTimeout(resolve, 30_000, "hung"))]);
  if (end === "hung") { hung += 1; console.log(`## ${uv} round ${i}: hung at ${fs.statSync(target, { throwIfNoEntry: false })?.size} bytes`); spawnSync("taskkill", ["/t", "/f", "/pid", String(child.pid)]); await new Promise((resolve) => setTimeout(resolve, 1000)); }
  else if (end === 0) { done += 1; took.push(Date.now() - from); } else wrong += 1;
  fs.rmSync(target, { force: true });
}
took.sort((a, b) => a - b);
console.log(`## ${uv}: ${done} done, ${hung} hung, ${wrong} wrong, middle ${took[took.length >> 1]} ms`);
