import { spawn } from "node:child_process"; import fs from "node:fs"; import os from "node:os"; import path from "node:path";
const root = fs.mkdtempSync(path.join(os.tmpdir(), "ctrls-")); const own = path.resolve(process.argv[2]); const fwd = (f) => f.replaceAll("\\", "/");
const shells = ["C:/Program Files/Git/bin/bash.exe", "C:/Program Files/Git/usr/bin/sh.exe"].filter((f) => fs.existsSync(f));
const cases = [["direct", () => [own, "listen", "R"]]];
for (const shell of shells) for (const mode of ["listen", "listen-clear"]) { const name = `${path.basename(path.dirname(shell))}/${path.basename(shell)} ${mode}`;
  cases.push([`${name}, alone`, (r) => [shell, "-c", `'${fwd(own)}' ${mode} '${fwd(r)}'; exit 9`]], [`${name}, in a pipe`, (r) => [shell, "-c", `'${fwd(own)}' ${mode} '${fwd(r)}' | cat; exit 9`]]); }
await Promise.all(cases.map(async ([name, args], n) => { const ready = path.join(root, `ready${n}`); const child = spawn(own, ["stop", ready, ...args(ready).map((a) => (a === "R" ? ready : a))], { detached: true, windowsHide: true });
  let out = ""; child.stdout.on("data", (d) => (out += d)); child.stderr.on("data", (d) => (out += d)); await new Promise((done) => child.on("close", done)); console.log(`PROBE ==== ${name}\n${out.trim()}`); }));
