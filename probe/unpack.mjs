// Unpacks a large file through tar's pipes the way claude-runtime-provision.mjs does. Throwaway (#1954).
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { pipeline } from "node:stream/promises";
const [archive, entry, size, target] = process.argv.slice(2);
async function* counted(chunks) { let bytes = 0; for await (const chunk of chunks) { bytes += chunk.byteLength; if (bytes > Number(size)) throw new Error("too large"); yield chunk; } }
process.stdin.resume(); process.stdin.on("end", () => process.exit(3));
const child = spawn(path.join(process.env.SystemRoot, "System32", "tar.exe"), ["-xzOf", "-", entry], { shell: false, stdio: ["pipe", "pipe", "ignore"] });
const exited = new Promise((resolve, reject) => { child.once("error", reject); child.once("close", resolve); });
const [code] = await Promise.all([exited, pipeline(counted(child.stdout), fs.createWriteStream(target, { flags: "wx" })), pipeline(counted(archive.startsWith("https:") ? (await fetch(archive)).body : fs.createReadStream(archive)), child.stdin)]);
if (code !== 0 || fs.statSync(target).size < 200 * 1024 * 1024) { console.log("WRONG", code, fs.statSync(target).size); process.exit(1); }
process.exit(0);
