import { spawnSync } from "node:child_process";
import {
  closeSync,
  constants,
  fchmodSync,
  fstatSync,
  lstatSync,
  mkdirSync,
  openSync,
  readFileSync,
  realpathSync,
  statSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";

/** The backend profile the app on this computer publishes to. */
export const APP_BACKEND_ID = "local";

export function appControlDirectory(environment = process.env) {
  const channel = environment.DURE_APP_CHANNEL ?? environment.HEBBIAN_APP_CHANNEL ?? "stable";
  if (!/^[a-z0-9-]{1,64}$/.test(channel)) throw new Error("Invalid Dure app channel.");
  const root = appRootDirectory(environment);
  return channel === "stable" ? root : join(root, "channels", channel);
}

export function appRootDirectory(environment = process.env, homeDirectory = homedir()) {
  return environment.DURE_HOME || join(homeDirectory, ".dure");
}

/**
 * Keep the Dure app root private to this account: the CLI's one owner of its
 * mode, with the rule the app and the backend keep in
 * `dure_session_runtime::application_home`. Every CLI path that can create
 * the root calls it first.
 *
 * - Missing: created owner-only (`0700`, with any missing folder above it);
 *   on Windows with a protected ACL for the owner and SYSTEM.
 * - A folder this account owns: made `0700` through a descriptor opened
 *   without following a link. On Windows its ACL is left as it is.
 * - Owned by another account: refused (`dure_root_foreign_owner`), nothing
 *   changed.
 * - A link: left to its target (`dure doctor` says when that is open).
 *
 * Returns what it found: "created", "private", "tightened", "linked" or
 * "kept".
 */
export function ensureAppRoot(root, { platform = process.platform, run = spawnSync } = {}) {
  if (!lstatOrNull(root)) {
    mkdirSync(dirname(root), { recursive: true, mode: 0o700 });
    try {
      mkdirSync(root, { mode: 0o700 });
      if (platform === "win32") protectForOwner(root, run);
      return "created";
    } catch (error) {
      // Another process created it first: what is there now answers.
      if (error?.code !== "EEXIST") throw error;
    }
  }
  const found = lstatSync(root);
  if (found.isSymbolicLink()) return "linked";
  if (!found.isDirectory()) throw appRootError("dure_root_not_a_folder", root);
  if (platform === "win32") return "kept";
  const descriptor = openSync(
    root,
    constants.O_RDONLY | constants.O_DIRECTORY | constants.O_NOFOLLOW,
  );
  try {
    const opened = fstatSync(descriptor);
    if (opened.uid !== process.getuid()) throw appRootError("dure_root_foreign_owner", root);
    if ((opened.mode & 0o777) === 0o700) return "private";
    fchmodSync(descriptor, 0o700);
    return "tightened";
  } finally {
    closeSync(descriptor);
  }
}

/**
 * The app root as `dure doctor` reports it: ok unless other accounts on this
 * computer can open it. A link's target is what is read, since the app and
 * the CLI leave a link to it.
 */
export function appRootDependency(environment = process.env, { platform = process.platform } = {}) {
  const root = appRootDirectory(environment);
  const base = { id: "app-root", label: "Dure folder private to this account" };
  let target;
  let mode;
  try {
    target = realpathSync(root);
    mode = statSync(target).mode & 0o777;
  } catch {
    return { ...base, ok: true, details: [{ path: root, state: "missing" }] };
  }
  const open = platform !== "win32" && (mode & 0o077) !== 0;
  return {
    ...base,
    ok: !open,
    ...(open ? { guidance: `other accounts on this computer can open ${target}; run: chmod 700 '${target.replaceAll("'", "'\\''")}'` } : {}),
    details: [{ path: root, target, mode: mode.toString(8), state: open ? "open" : "private" }],
  };
}

function lstatOrNull(path) {
  try {
    return lstatSync(path);
  } catch (error) {
    if (error?.code === "ENOENT") return null;
    throw error;
  }
}

function appRootError(code, root) {
  return Object.assign(new Error(`${code}: ${root}`), { code });
}

/**
 * A protected ACL on a folder Dure created on Windows: the owner and SYSTEM,
 * nothing inherited, as Hmux creates its own state.
 */
function protectForOwner(folder, run) {
  const options = { encoding: "utf8", windowsHide: true };
  const user = run("whoami", ["/user", "/fo", "csv", "/nh"], options);
  const sid = /"(S-1-[0-9-]+)"/.exec(user.stdout ?? "")?.[1];
  if (user.status !== 0 || !sid) throw appRootError("dure_root_protect_failed", folder);
  const granted = run(
    "icacls",
    [folder, "/inheritance:r", "/grant:r", `*${sid}:(OI)(CI)F`, "*S-1-5-18:(OI)(CI)F"],
    options,
  );
  if (granted.status !== 0) throw appRootError("dure_root_protect_failed", folder);
}

export function loadAppControlDescriptor(directory) {
  try { return JSON.parse(readFileSync(join(directory, "server.json"), "utf8")); }
  catch { return null; }
}
