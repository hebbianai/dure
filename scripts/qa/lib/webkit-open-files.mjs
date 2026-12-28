import { spawnSync } from "node:child_process";
import fs from "node:fs";
import { dirname, isAbsolute } from "node:path";
import { resolveLsofExecutable } from "../../lib/unix-process-tools.mjs";

// Each p field starts a process and each f starts a descriptor. A process
// can have other handles inside the target in addition to our exact probe.
export function parseOpenFiles(output, probes) {
  if (!probes.size || !output.endsWith("\n")) return;
  const missing = new Map(probes);
  const busy = new Set();
  let pid, fd;
  for (const field of output.slice(0, -1).split("\n")) {
    const value = field.slice(1);
    switch (field[0]) {
      case "p":
        if (!/^\d+$/u.test(value)) return;
        pid = Number(value);
        fd = undefined;
        break;
      case "f":
        if (pid === undefined || !value) return;
        fd = value;
        break;
      case "n":
        if (fd === undefined) return;
        // Some lsof versions repeat the same process descriptor per thread.
        if (pid === process.pid && /^\d+$/u.test(fd) && probes.get(Number(fd)) === value) {
          missing.delete(Number(fd));
        } else if (isAbsolute(value)) {
          // Index path components once, keeping sibling prefixes distinct.
          for (let path = value; !busy.has(path); path = dirname(path)) busy.add(path);
        }
        fd = undefined;
        break;
      default:
        return;
    }
  }
  if (missing.size === 0) return (path) => !busy.has(path);
}

// One live table per planning pass or bounded batch of claimed directories.
// Requiring the held descriptors in that table detects silent omissions.
export function openFileSnapshot(paths, timeout = 10_000) {
  const executable = resolveLsofExecutable();
  if (!executable) return;
  const probes = new Map();
  try {
    for (const path of paths) {
      const physical = fs.realpathSync.native(path);
      const fd = fs.openSync(path, fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW);
      probes.set(fd, physical);
    }
    // Linux lsof needs an explicit f even when macOS supplies it implicitly.
    const result = spawnSync(executable, ["-nP", "-Fpfn"], {
      encoding: "utf8", timeout, maxBuffer: 64 * 1024 * 1024,
    });
    if (result.error || result.signal || result.status !== 0 || result.stderr) return;
    const closed = parseOpenFiles(result.stdout, probes);
    if (closed) return (path) => closed(fs.realpathSync.native(path));
  } catch {
    // An unavailable path or process table cannot establish quiescence.
    return;
  } finally {
    for (const fd of probes.keys()) fs.closeSync(fd);
  }
}
