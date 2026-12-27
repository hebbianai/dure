import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

/** Write the lists an app carries below its `hmux-remote` resources. */
export function writeHostToolLists(folder, lists) {
  fs.mkdirSync(folder, { recursive: true });
  for (const [triple, list] of Object.entries(lists)) {
    fs.mkdirSync(path.join(folder, triple));
    fs.writeFileSync(path.join(folder, triple, "download.json"), JSON.stringify({ schemaVersion: 1, ...list }));
  }
}

/** A Debian package, as bytes, whose installed files are those lists; `work`
 * is an empty folder of the test's own. */
export function debWithHostTools(work, lists) {
  writeHostToolLists(path.join(work, "usr/lib/Dure/resources/hmux-remote"), lists);
  execFileSync("tar", ["-czf", path.join(work, "data.tar.gz"), "-C", work, "./usr"], { env: { ...process.env, COPYFILE_DISABLE: "1" } });
  const data = fs.readFileSync(path.join(work, "data.tar.gz"));
  const header = `${"data.tar.gz".padEnd(48)}${String(data.length).padEnd(10)}\`\n`;
  return Buffer.concat([Buffer.from(`!<arch>\n${header}`), data, Buffer.alloc(data.length % 2)]);
}
