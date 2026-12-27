import { execFile } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { promisify } from "node:util";

const execute = promisify(execFile);
const quote = (value) => `'${value.replaceAll("'", "'\\''")}'`;

/** Runs a command as a person at a terminal does: its input is a terminal, of
 * `script`, and what it prints is still read apart. Resolves and rejects as
 * execFile does, with its exit code in `code`. */
export async function executeAtTerminal(file, args, options = {}) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "at-terminal-"));
  const [stdout, stderr, status] = ["stdout", "stderr", "status"].map((name) => path.join(directory, name));
  const command = `${[file, ...args].map(quote).join(" ")} >${quote(stdout)} 2>${quote(stderr)}; echo $? >${quote(status)}`;
  try {
    await execute("script", process.platform === "linux" ? ["-qec", command, "/dev/null"]
      : ["-q", "/dev/null", "/bin/sh", "-c", command], options);
    const result = { stdout: fs.readFileSync(stdout, "utf8"), stderr: fs.readFileSync(stderr, "utf8") };
    const code = Number(fs.readFileSync(status, "utf8"));
    if (code !== 0) throw Object.assign(new Error(`${file} exited ${code}`), { ...result, code });
    return result;
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
}
