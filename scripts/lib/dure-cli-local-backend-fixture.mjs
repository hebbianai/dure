import { createHash, randomBytes } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";

export const windows = process.platform === "win32";
export const program = (name) => windows ? name + ".exe" : name;
export const address = ({ transport: { endpoint } }) => endpoint.name ?? endpoint.path;

// Each server gets its own key. When a test loads the catalog from disk,
// the fixture plays the backend and publishes its key there first.
export function localEndpoint(path, generation = "generation-local-1", root) {
  if (!windows) return { kind: "unix_socket", path };
  const key = root && join(root, "backend", "local-names");
  const bytes = key && existsSync(key) ? readFileSync(key) : randomBytes(32);
  if (key && !existsSync(key)) {
    mkdirSync(join(root, "backend"), { recursive: true });
    writeFileSync(key, bytes);
  }
  const hash = (data) => createHash("sha256").update(data).digest("hex").slice(0, 32);
  const digest = hash(Buffer.concat([bytes, Buffer.from("cp." + hash(generation) + ".sock\0")]));
  return { kind: "windows_named_pipe", name: "\\\\.\\pipe\\dure-" + digest };
}

// Windows cannot launch a script by its shebang. Give the fixture its own
// executable identity and run its code before Node looks for a main script.
export function nodeProgram(executable, source, environment) {
  if (!windows) {
    writeFileSync(executable, "#!" + process.execPath + "\n" + source, { mode: 0o700 });
    return;
  }
  if (!existsSync(executable)) copyFileSync(process.execPath, executable);
  const preload = executable + ".cjs";
  writeFileSync(preload, [
    'const { basename } = require("node:path");',
    'if (basename(process.execPath) === ' + JSON.stringify(basename(executable)) + ' || basename(process.execPath) === "client-control-plane.exe") {',
    '  process.argv.splice(1, 1, __filename, basename(process.argv[1]));',
    source,
    "}",
  ].join("\n"));
  environment.NODE_OPTIONS = "--require=" + JSON.stringify(preload.replaceAll("\\", "/"));
}
