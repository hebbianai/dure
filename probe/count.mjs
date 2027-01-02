import fs from "node:fs";
const crates = {};
for (const line of fs.readFileSync(process.argv[2], "utf8").split("\n")) {
  if (!line.startsWith("{")) continue;
  const m = JSON.parse(line);
  const name = (m.target?.name ?? "") ;
  if (m.reason === "compiler-artifact") { if (/dure|hmux|hebbian/.test(name)) (crates[name] ??= { ok: true, errors: 0, codes: {}, files: {} }); continue; }
  if (m.reason !== "compiler-message" || m.message.level !== "error") continue;
  const c = (crates[name] ??= { errors: 0, codes: {}, files: {} });
  if (/^aborting/.test(m.message.message)) continue;
  c.ok = false; c.errors += 1;
  const code = m.message.code?.code ?? "other"; c.codes[code] = (c.codes[code] ?? 0) + 1;
  const file = m.message.spans[0]?.file_name ?? "?"; c.files[file] = (c.files[file] ?? 0) + 1;
}
for (const [name, c] of Object.entries(crates)) console.log(name, c.ok ? "builds" : `${c.errors} errors in ${Object.keys(c.files).length} files`, JSON.stringify(c.codes), JSON.stringify(c.files));
