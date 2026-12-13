import * as childProcess from "node:child_process";
import { statSync } from "node:fs";
import { win32 } from "node:path";
import { getSystemErrorMap } from "node:util";

// The one place the CLI starts programs (scripts/lib/program-launch-boundary.mjs
// keeps it so). On Windows every program is run by its full path: a bare
// name is looked up in PATH only, honouring PATHEXT, and the current folder is
// never searched. Elsewhere the system's own PATH search already leaves the
// current folder out, so names are passed on unchanged.

const DEFAULT_PATHEXT = ".COM;.EXE;.BAT;.CMD";
// Node runs these directly; any other PATHEXT type needs a shell.
const PROGRAM_EXTENSIONS = new Set([".com", ".exe"]);
// Only cmd.exe runs these. Windows drops trailing dots and spaces from a name.
const BATCH_FILE = /\.(?:bat|cmd)[. ]*$/iu;
// A drive-absolute (`C:\`) or UNC (`\\server\share`, `\\?\C:\`) path. Any
// other path (".", "bin", "C:tools", "\tools") is read against a current
// folder or drive.
const ABSOLUTE = /^(?:[A-Za-z]:[\\/]|[\\/]{2}[^\\/])/u;

/** The variable Node gives the program: names ignore case, and of two
 * spellings the first in sorted order wins, inherited names included. */
function environmentValue(env, name) {
  const keys = [];
  for (const key in env) keys.push(key);
  const key = keys.sort().find((candidate) => candidate.toUpperCase() === name);
  return key === undefined ? undefined : env[key];
}

function isRegularFile(path) {
  try {
    return statSync(path).isFile();
  } catch {
    return false;
  }
}

function errnoOf(code) {
  for (const [errno, [name]] of getSystemErrorMap()) if (name === code) return errno;
  return undefined;
}

/** The error Node raises when it cannot start `name`. */
function refusal(code, name, { args, syscall = "spawn" } = {}) {
  return Object.assign(new Error(`${syscall} ${name} ${code}`), {
    errno: errnoOf(code),
    code,
    syscall: `${syscall} ${name}`,
    path: name,
    spawnargs: Array.isArray(args) ? args : [],
  });
}

/**
 * The full path `name` is started by. On Windows a name without a folder
 * becomes the first absolute PATH folder's `name.com` or `name.exe`, in
 * PATHEXT order (or `name` itself when it already ends in one of them). A
 * name no PATH folder has, or a path that is not absolute, is refused with
 * ENOENT, and a batch file with EINVAL, as Node refuses one without a shell.
 * PATH falls back to this process's when `env` has none, as Node's search does.
 */
export function programPath(
  name,
  { args, env = process.env, isFile = isRegularFile, platform = process.platform, syscall } = {},
) {
  if (platform !== "win32" || typeof name !== "string" || !name) return name;
  if (BATCH_FILE.test(name)) throw refusal("EINVAL", name, { args, syscall });
  if (/[\\/:]/u.test(name)) {
    if (ABSOLUTE.test(name)) return name;
    throw refusal("ENOENT", name, { args, syscall });
  }
  const extensions = (
    environmentValue(env, "PATHEXT") ??
    environmentValue(process.env, "PATHEXT") ??
    DEFAULT_PATHEXT
  )
    .split(";")
    .map((extension) => extension.trim().toLowerCase())
    .filter((extension) => PROGRAM_EXTENSIONS.has(extension));
  const candidates = PROGRAM_EXTENSIONS.has(win32.extname(name).toLowerCase())
    ? [name]
    : extensions.map((extension) => `${name}${extension}`);
  const path = environmentValue(env, "PATH") ?? environmentValue(process.env, "PATH");
  for (const entry of String(path ?? "").split(";")) {
    const folder = entry.trim().replace(/^"(.*)"$/u, "$1");
    if (!ABSOLUTE.test(folder)) continue;
    for (const candidate of candidates) {
      const program = win32.join(folder, candidate);
      if (isFile(program)) return program;
    }
  }
  throw refusal("ENOENT", name, { args, syscall });
}

/** Node's overloads put the options after an optional argument list, and
 * Node reads only the options' own fields. */
function launchPath(file, rest, syscall) {
  const args = Array.isArray(rest[0]) ? rest[0] : undefined;
  const given = rest.find(
    (value) => value !== null && typeof value === "object" && !Array.isArray(value),
  );
  const options = { __proto__: null, ...given };
  // A shell would search for the program itself.
  if (options.shell) throw new TypeError("A Dure CLI program is started without a shell.");
  return programPath(file, { args, env: options.env || process.env, syscall });
}

/** A program that cannot be started throws, as Node does for a spawn it refuses. */
export function spawn(file, ...rest) {
  return childProcess.spawn(launchPath(file, rest), ...rest);
}

/** A program that cannot be started answers like Node's own error result. */
export function spawnSync(file, ...rest) {
  let path;
  try {
    path = launchPath(file, rest, "spawnSync");
  } catch (error) {
    if (typeof error.code !== "string") throw error;
    return {
      error,
      output: null,
      pid: 0,
      signal: null,
      status: null,
      stderr: undefined,
      stdout: undefined,
    };
  }
  return childProcess.spawnSync(path, ...rest);
}

/** A program that is not found reaches the callback, as Node's own ENOENT
 * does; nothing is started, so there is no child to return. */
export function execFile(file, ...rest) {
  let path;
  try {
    path = launchPath(file, rest);
  } catch (error) {
    const callback = rest.findLast((value) => typeof value === "function");
    if (error.code !== "ENOENT" || !callback) throw error;
    process.nextTick(callback, error, "", "");
    return null;
  }
  return childProcess.execFile(path, ...rest);
}

export function execFileSync(file, ...rest) {
  return childProcess.execFileSync(launchPath(file, rest, "spawnSync"), ...rest);
}
