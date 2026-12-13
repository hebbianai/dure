import * as childProcess from "node:child_process";
import { statSync } from "node:fs";
import { win32 } from "node:path";

// The one place the CLI starts programs (scripts/lib/program-launch-boundary.mjs
// keeps it so). On Windows a bare program name is looked up in PATH only,
// honouring PATHEXT, and the program is run by its full path; the current
// folder is never searched. Elsewhere the system's own PATH search already
// leaves the current folder out, so names are passed on unchanged.

const DEFAULT_PATHEXT = ".COM;.EXE;.BAT;.CMD";
// A drive-absolute (`C:\`) or UNC (`\\server\share`) folder. Anything else in
// PATH (".", "bin", "C:tools", "\tools") is read against a current folder.
const ABSOLUTE_FOLDER = /^(?:[A-Za-z]:[\\/]|[\\/]{2}[^\\/])/u;

/** Windows environment names ignore case; a copied environment is a plain object. */
function environmentValue(env, name) {
  const key = Object.keys(env).find((candidate) => candidate.toUpperCase() === name);
  return key === undefined ? undefined : env[key];
}

function isRegularFile(path) {
  try {
    return statSync(path).isFile();
  } catch {
    return false;
  }
}

function notFound(name, args) {
  return Object.assign(new Error(`spawn ${name} ENOENT`), {
    code: "ENOENT",
    syscall: `spawn ${name}`,
    path: name,
    spawnargs: Array.isArray(args) ? args : [],
  });
}

/**
 * The path `name` is started by. On Windows a name without a folder becomes
 * the first PATH folder's `name` with a PATHEXT extension (or `name` itself
 * when it already has one), and an ENOENT error when no PATH folder has it.
 */
export function programPath(
  name,
  { args, env = process.env, isFile = isRegularFile, platform = process.platform } = {},
) {
  if (platform !== "win32" || typeof name !== "string" || !name || /[\\/:]/u.test(name)) {
    return name;
  }
  const extensions = (environmentValue(env, "PATHEXT") || DEFAULT_PATHEXT)
    .split(";")
    .map((extension) => extension.trim().toLowerCase())
    .filter((extension) => extension.startsWith("."));
  const candidates = extensions.includes(win32.extname(name).toLowerCase())
    ? [name]
    : extensions.map((extension) => `${name}${extension}`);
  for (const entry of String(environmentValue(env, "PATH") ?? "").split(";")) {
    const folder = entry.trim().replace(/^"(.*)"$/u, "$1");
    if (!ABSOLUTE_FOLDER.test(folder)) continue;
    for (const candidate of candidates) {
      const path = win32.join(folder, candidate);
      if (isFile(path)) return path;
    }
  }
  throw notFound(name, args);
}

/** Node's overloads put the options after an optional argument list. */
function launchPath(file, rest) {
  const args = Array.isArray(rest[0]) ? rest[0] : undefined;
  const options = rest.find(
    (value) => value !== null && typeof value === "object" && !Array.isArray(value),
  );
  // A shell would search for the program itself.
  if (options?.shell) throw new TypeError("A Dure CLI program is started without a shell.");
  return programPath(file, { args, env: options?.env ?? process.env });
}

/** A program that is not found throws, as Node does for a spawn it refuses. */
export function spawn(file, ...rest) {
  return childProcess.spawn(launchPath(file, rest), ...rest);
}

/** A program that is not found answers like Node's own ENOENT result. */
export function spawnSync(file, ...rest) {
  let path;
  try {
    path = launchPath(file, rest);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    return { error, output: null, pid: 0, signal: null, status: null, stderr: null, stdout: null };
  }
  return childProcess.spawnSync(path, ...rest);
}

/** A program that is not found reaches the callback, as Node's own ENOENT does. */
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
  return childProcess.execFileSync(launchPath(file, rest), ...rest);
}
