import { spawn } from "node:child_process";
import { once } from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const quote = (value) => `'${value.replaceAll("'", "'\\''")}'`;

/** Runs a command as a person at a terminal does: its input is a terminal, of
 * `script`, and what it prints is still read apart. Resolves and rejects as
 * execFile does, with its exit code in `code`. */
export async function executeAtTerminal(file, args, { env, cwd, timeout } = {}) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "at-terminal-"));
  const [stdout, stderr, status] = ["stdout", "stderr", "status"].map((name) => path.join(directory, name));
  const command = `${[file, ...args].map(quote).join(" ")} >${quote(stdout)} 2>${quote(stderr)}; echo $? >${quote(status)}`;
  try {
    // The `script` of macOS takes no socket as its input, which execFile gives.
    const terminal = spawn("/usr/bin/script", process.platform === "linux" ? ["-qec", command, "/dev/null"]
      : ["-q", "/dev/null", "/bin/sh", "-c", command], { env, cwd, timeout, stdio: "ignore" });
    await once(terminal, "exit");
    if (!fs.existsSync(status)) throw new Error(`${file} did not end at its terminal`);
    const result = { stdout: fs.readFileSync(stdout, "utf8"), stderr: fs.readFileSync(stderr, "utf8") };
    const code = Number(fs.readFileSync(status, "utf8"));
    if (code !== 0) throw Object.assign(new Error(`${file} exited ${code}`), { ...result, code });
    return result;
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
}
