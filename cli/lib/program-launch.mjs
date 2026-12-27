import * as childProcess from "node:child_process";
import { accessSync, constants, statSync } from "node:fs";
import { dirname, join, posix, win32 } from "node:path";
import { getSystemErrorMap } from "node:util";

// The one place the CLI starts programs (scripts/lib/program-launch-boundary.mjs
// keeps it so). Every program is run by its full path: a bare name is looked
// up in the absolute PATH folders only, on Windows honouring PATHEXT. Neither
// the current folder nor a PATH entry read against it (an empty entry, `.`,
// `bin`) is ever searched; the system's own search would read those.

const DEFAULT_PATHEXT = ".COM;.EXE;.BAT;.CMD";
// Node runs these directly; any other PATHEXT type needs a shell.
const PROGRAM_EXTENSIONS = new Set([".com", ".exe"]);
// Only cmd.exe runs these. Windows drops trailing dots and spaces from a name.
const BATCH_FILE = /\.(?:bat|cmd)[. ]*$/iu;
// A drive-absolute (`C:\`) or UNC (`\\server\share`, `\\?\C:\`) path. Any
// other path (".", "bin", "C:tools", "\tools") is read against a current
// folder or drive.
const ABSOLUTE = /^(?:[A-Za-z]:[\\/]|[\\/]{2}[^\\/])/u;

/** The paths Unix accepts relative to the caller, as well as absolute paths. */
export function isProgramPath(name, platform = process.platform) {
  return platform === "win32" ? absoluteProgramPath(name, platform) : name.includes("/");
}

export function absoluteProgramPath(name, platform = process.platform) {
  return platform === "win32" ? ABSOLUTE.test(name) : posix.isAbsolute(name);
}

/** The variable Node gives the program: names ignore case, and of two
 * spellings the first in sorted order wins, inherited names included. */
export function environmentValue(env, name, platform = process.platform) {
  if (platform !== "win32") return env[name];
  const keys = [];
  for (const key in env) keys.push(key);
  const key = keys.sort().find((candidate) => candidate.toUpperCase() === name);
  return key === undefined ? undefined : env[key];
}

/** A program of this CLI's installation: beside its script, or beside the
 * Node of the same installation, which also runs the copies of these modules
 * in a provider's or a project's folder. A project can hold a program of the
 * same name, so none is looked for beside such a copy. */
export function installedProgram(name, platform, cliScriptPath) {
  const paths = platform === "win32" ? win32 : posix;
  const file = platform === "win32" ? `${name}.exe` : name;
  return cliScriptPath ? paths.join(paths.dirname(cliScriptPath), file) : join(dirname(process.execPath), file);
}

/** The control plane of this CLI's installation, or the one a person set. */
export function controlPlaneProgram(environment, platform, cliScriptPath) {
  const override = environmentValue(environment, "DURE_CONTROL_PLANE_BIN", platform);
  if (override) return absoluteProgramPath(override, platform) ? override : null;
  return installedProgram("dure-control-plane", platform, cliScriptPath);
}

/** A regular file this process may run: on Windows any, elsewhere one with X_OK. */
function isProgramFile(path, platform) {
  try {
    if (!statSync(path).isFile()) return false;
    if (platform !== "win32") accessSync(path, constants.X_OK);
    return true;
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
 * The full paths a bare program `name` may be at, in search order: `name` in
 * each absolute PATH folder, and on Windows `name.com` and `name.exe` in
 * PATHEXT order (or `name` itself when it already ends in one of them). Empty,
 * `.` and other relative PATH entries are skipped: they are read against a
 * current folder. PATH falls back to this process's when `env` has none.
 */
export function programCandidates(name, { env = process.env, platform = process.platform } = {}) {
  if (platform !== "win32") {
    const path = Object.hasOwn(env, "PATH") ? env.PATH : process.env.PATH;
    return String(path ?? "")
      .split(":")
      .filter((folder) => folder.startsWith("/"))
      .map((folder) => posix.join(folder, name));
  }
  const extensions = (
    environmentValue(env, "PATHEXT", platform) ??
    environmentValue(process.env, "PATHEXT", platform) ??
    DEFAULT_PATHEXT
  )
    .split(";")
    .map((extension) => extension.trim().toLowerCase())
    .filter((extension) => PROGRAM_EXTENSIONS.has(extension));
  const names = PROGRAM_EXTENSIONS.has(win32.extname(name).toLowerCase())
    ? [name]
    : extensions.map((extension) => `${name}${extension}`);
  const path = environmentValue(env, "PATH", platform) ?? environmentValue(process.env, "PATH", platform);
  return String(path ?? "")
    .split(";")
    .map((entry) => entry.trim().replace(/^"(.*)"$/u, "$1"))
    .filter((folder) => ABSOLUTE.test(folder))
    .flatMap((folder) => names.map((candidate) => win32.join(folder, candidate)));
}

/**
 * The full path `name` is started by. A bare name becomes the first of its
 * `programCandidates` that is a program file (on macOS and Linux, one this
 * process may run); a name no candidate has is refused with ENOENT. A path is
 * passed on, except on Windows, where a path that is not absolute is refused
 * with ENOENT and a batch file with EINVAL, as Node refuses one without a
 * shell.
 */
export function programPath(
  name,
  { args, env = process.env, isProgram = isProgramFile, platform = process.platform, syscall } = {},
) {
  if (typeof name !== "string" || !name) return name;
  if (platform === "win32") {
    if (BATCH_FILE.test(name)) throw refusal("EINVAL", name, { args, syscall });
    if (/[\\/:]/u.test(name)) {
      if (absoluteProgramPath(name, platform)) return name;
      throw refusal("ENOENT", name, { args, syscall });
    }
  } else if (isProgramPath(name, platform)) {
    return name;
  }
  for (const candidate of programCandidates(name, { env, platform })) {
    if (isProgram(candidate, platform)) return candidate;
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
