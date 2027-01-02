import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
const ours = path.resolve(process.argv[2]);
let failed = 0;
const s = 1_000_000_000n;
const line = (t) => `${t.dev} ${t.ino} ${t.size} ${t.mtimeNs / s}:${t.mtimeNs % s} ${t.ctimeNs / s}:${t.ctimeNs % s}`;
console.log("node", process.version, os.release());
const roots = [fs.mkdtempSync(path.join(os.tmpdir(), "nodestat-"))];
if (fs.existsSync("D:\\")) roots.push(fs.mkdtempSync("D:\\nodestat-"));
for (const root of roots) {
  const plain = path.join(root, "plain.json"), renamed = path.join(root, "renamed.json"), linked = path.join(root, "second.json"), folder = path.join(root, "Folder ü");
  fs.writeFileSync(plain, "12345"); fs.writeFileSync(path.join(root, "a"), "abc"); fs.renameSync(path.join(root, "a"), renamed); fs.linkSync(renamed, linked); fs.mkdirSync(folder);
  // The two times must differ, or a mix-up would not show.
  const aged = path.join(root, "aged.json"), old = path.join(root, "Old folder");
  fs.writeFileSync(aged, "1234567"); fs.mkdirSync(old);
  for (const entry of [aged, old]) { fs.utimesSync(entry, 1700000000.5, 1700000001.25); const t = fs.statSync(entry, { bigint: true }); if (t.mtimeNs === t.ctimeNs) { console.log("DIFFERS the times of", entry, "stayed equal: the test proves nothing"); failed += 1; } }
  for (const file of [plain, renamed, linked, folder, aged, old]) {
    const said = spawnSync(ours, [file], { encoding: "utf8" });
    const seen = { stat: line(fs.statSync(file, { bigint: true })), lstat: line(fs.lstatSync(file, { bigint: true })) };
    if (!fs.statSync(file).isDirectory()) { const fd = fs.openSync(file, "r"); seen.fstat = line(fs.fstatSync(fd, { bigint: true })); fs.closeSync(fd); }
    const dure = said.stdout.trim();
    for (const [how, text] of Object.entries(seen)) { const right = text === dure; if (!right) failed += 1; console.log(right ? "same " : "DIFFERS", path.basename(file), how, right ? text : `node ${text} | dure ${dure}`); }
  }
}
console.log("differ:", failed); process.exit(failed ? 1 : 0);
