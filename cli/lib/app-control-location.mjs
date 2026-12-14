import { spawnSync } from "./program-launch.mjs";
import { randomBytes } from "node:crypto";
import {
  closeSync,
  constants,
  fchmodSync,
  fstatSync,
  lstatSync,
  mkdirSync,
  openSync,
  readFileSync,
  readdirSync,
  realpathSync,
  renameSync,
  rmdirSync,
  statSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, join, win32 } from "node:path";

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

/** The refusals of `ensureAppRoot`: a root this account cannot keep private. */
export const APP_ROOT_REFUSALS = new Set([
  "dure_root_foreign_owner",
  "dure_root_owner_unread",
  "dure_root_unsafe_parent",
]);

/**
 * Keep the Dure app root private to this account: the CLI's one owner of its
 * mode, with the rule the app and the backend keep in
 * `dure_session_runtime::application_home`. Every CLI path that can create
 * the root calls it first.
 *
 * - Missing: created owner-only, with any missing folder above it: `0700`,
 *   each level checked once made. The folder it is created in must be this
 *   account's or root's, and not open to others' writing unless it is
 *   sticky (`/tmp`); otherwise refused (`dure_root_unsafe_parent`). On
 *   Windows each folder gets a protected ACL for the owner and SYSTEM,
 *   inherited by what is made in it, and is checked (still empty, still
 *   this account's) before it takes its name.
 * - A folder this account owns: made `0700` through a descriptor opened
 *   without following a link. On Windows its ACL is left as it is.
 * - Owned by another account: refused (`dure_root_foreign_owner`), nothing
 *   changed. On Windows see `windowsRootOwner`: a folder in this account's
 *   profile is not read, and one whose owner cannot be read is refused
 *   (`dure_root_owner_unread`).
 * - A link: refused when the link is not this account's or root's, or its
 *   folder is not this account's; otherwise left to its target, whose mode
 *   is not changed (`dure doctor` says when it is open). On Windows the CLI
 *   reads the folder a link or junction leads to; the link's own owner is
 *   the app's and the backend's check.
 * - Not a folder: refused (`dure_root_not_a_folder`).
 *
 * Returns what it found: "created", "private", "tightened", "linked" or
 * "kept".
 */
export function ensureAppRoot(
  root,
  {
    platform = process.platform,
    run = spawnSync,
    geteuid = process.geteuid,
    systemRoot = process.env.SystemRoot,
    profile = homedir(),
    realpath = realpathSync.native,
  } = {},
) {
  if (!lstatOrNull(root)) {
    try {
      if (platform === "win32") createProtected(root, { run, systemRoot });
      else createPrivate(root, geteuid);
      return "created";
    } catch (error) {
      // Another process created it first: what is there now answers.
      if (error?.code !== "EEXIST") throw error;
    }
  }
  const found = lstatSync(root);
  if (platform === "win32") {
    return windowsRoot(root, found, { run, systemRoot, profile, realpath });
  }
  if (found.isSymbolicLink()) return linkedRoot(root, found, geteuid);
  if (!found.isDirectory()) throw appRootError("dure_root_not_a_folder", root);
  const descriptor = openSync(
    root,
    constants.O_RDONLY | constants.O_DIRECTORY | constants.O_NOFOLLOW,
  );
  try {
    const opened = fstatSync(descriptor);
    if (opened.uid !== geteuid()) throw appRootError("dure_root_foreign_owner", root);
    if ((opened.mode & 0o777) === 0o700) return "private";
    fchmodSync(descriptor, 0o700);
    return "tightened";
  } finally {
    closeSync(descriptor);
  }
}

/**
 * The app root as `dure doctor` reports it: ok unless another account owns
 * it or other accounts can open it. A link's target is what is read, since
 * the app and the CLI leave a link to it. On Windows its owner is read as
 * `ensureAppRoot` reads it (`windowsRootOwner`); ACLs are not read.
 */
export function appRootDependency(
  environment = process.env,
  {
    platform = process.platform,
    geteuid = process.geteuid,
    run = spawnSync,
    systemRoot = process.env.SystemRoot,
    profile = homedir(),
    realpath = realpathSync.native,
  } = {},
) {
  const root = appRootDirectory(environment);
  const base = { id: "app-root", label: "Dure folder private to this account" };
  if (platform === "win32") {
    return windowsRootRow(root, base, { run, systemRoot, profile, realpath });
  }
  let target;
  let found;
  try {
    target = realpathSync(root);
    found = statSync(target);
  } catch (error) {
    if (error?.code === "ENOENT" && !lstatOrNull(root)) {
      return { ...base, ok: true, details: [{ path: root, state: "missing" }] };
    }
    return {
      ...base,
      ok: false,
      guidance: `${root} cannot be read (${error?.code ?? "unknown error"})`,
      details: [{ path: root, state: "unreadable" }],
    };
  }
  const mode = found.mode & 0o777;
  const foreign = found.uid !== geteuid();
  const open = (mode & 0o077) !== 0;
  const quoted = `'${target.replaceAll("'", "'\\''")}'`;
  const guidance = foreign
    ? `another account on this computer owns ${target}; point DURE_HOME at a folder you own`
    : open
      ? `other accounts on this computer can open ${target}; run: chmod 700 ${quoted}`
      : undefined;
  return {
    ...base,
    ok: guidance === undefined,
    ...(guidance ? { guidance } : {}),
    details: [{
      path: root,
      target,
      mode: mode.toString(8),
      state: foreign ? "another-account" : open ? "open" : "private",
    }],
  };
}

/** This account and root: who may own what the root stands in or behind. */
const trusted = (uid, geteuid) => uid === 0 || uid === geteuid();

/**
 * Create `root` and any missing folder above it `0700`, in a folder no other
 * account can change, and check each level once made: a folder this account
 * owns, open to no one else.
 */
function createPrivate(root, geteuid) {
  let parent = dirname(root);
  while (!lstatOrNull(parent) && dirname(parent) !== parent) parent = dirname(parent);
  const link = lstatSync(parent);
  const folder = statSync(parent);
  const shared = (folder.mode & 0o002) !== 0 && (folder.mode & 0o1000) === 0;
  if (!trusted(link.uid, geteuid) || !trusted(folder.uid, geteuid) || shared) {
    throw appRootError("dure_root_unsafe_parent", parent);
  }
  const first = mkdirSync(dirname(root), { recursive: true, mode: 0o700 });
  mkdirSync(root, { mode: 0o700 });
  for (let level = root; ; level = dirname(level)) {
    const made = lstatSync(level);
    if (!made.isDirectory() || made.uid !== geteuid() || (made.mode & 0o077) !== 0) {
      throw appRootError("dure_root_foreign_owner", level);
    }
    if (level === (first ?? root)) break;
  }
}

/**
 * A link at the root: this account's or root's, to a folder this account
 * owns. The folder's mode is left as it is.
 */
function linkedRoot(root, link, geteuid) {
  if (!trusted(link.uid, geteuid)) throw appRootError("dure_root_foreign_owner", root);
  let folder;
  try {
    folder = statSync(root);
  } catch (error) {
    // A link to nothing holds nothing yet; writing through it fails on its own.
    if (error?.code === "ENOENT") return "linked";
    throw error;
  }
  if (!folder.isDirectory()) throw appRootError("dure_root_not_a_folder", root);
  if (folder.uid !== geteuid()) throw appRootError("dure_root_foreign_owner", root);
  return "linked";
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
 * LocalSystem and the Administrators group count as this account, as root
 * does on Unix: Windows Server gives the Administrators group what an
 * elevated process makes, and both can read every account's files already.
 */
const WINDOWS_SYSTEM_OWNERS = new Set(["S-1-5-18", "S-1-5-32-544"]);

/** The owners read in this process, by folder: each is read once. */
const windowsOwners = new Map();

/**
 * Whether `path` is `folder` or inside it, compared as Windows compares
 * paths: `.` and `..` resolved, without a `\\?\` prefix, and in any case. A
 * name that only begins the same (`C:\Users\me2` for `C:\Users\me`) is not
 * inside.
 */
export function insideWindowsFolder(path, folder) {
  const canonical = (value) =>
    win32
      .resolve(value.replace(/^\\\\\?\\UNC\\/i, "\\\\").replace(/^\\\\\?\\/, ""))
      .toUpperCase();
  const inner = canonical(path);
  const outer = canonical(folder).replace(/\\+$/, "");
  return inner === outer || inner.startsWith(`${outer}\\`);
}

/**
 * Who owns the folder at `root` on Windows, after links and junctions:
 * - "profile": its real path is inside this account's profile, where only
 *   this account, administrators and SYSTEM can make anything, so its owner
 *   is not read;
 * - "this-account" or "another-account": read once per process with
 *   PowerShell; a read that fails throws `dure_root_owner_unread`;
 * - "missing": nothing is there.
 */
function windowsRootOwner(root, { run, systemRoot, profile, realpath }) {
  let real;
  try {
    real = realpath(root);
  } catch (error) {
    if (error?.code === "ENOENT") return "missing";
    throw error;
  }
  let home;
  try {
    home = realpath(profile);
  } catch {
    home = undefined;
  }
  if (home && insideWindowsFolder(real, home)) return "profile";
  const key = win32.resolve(real).toUpperCase();
  if (!windowsOwners.has(key)) {
    const read = readWindowsOwner(real, { run, systemRoot });
    windowsOwners.set(key, read ? (ownedHere(read) ? "this-account" : "another-account") : "unread");
  }
  const owner = windowsOwners.get(key);
  if (owner === "unread") throw appRootError("dure_root_owner_unread", root);
  return owner;
}

/** The existing root on Windows; see `ensureAppRoot`. */
function windowsRoot(root, found, options) {
  const link = found.isSymbolicLink();
  if (!link && !found.isDirectory()) throw appRootError("dure_root_not_a_folder", root);
  const owner = windowsRootOwner(root, options);
  // A link to nothing holds nothing yet; writing through it fails on its own.
  if (owner === "missing") return "linked";
  if (link && !statSync(root).isDirectory()) throw appRootError("dure_root_not_a_folder", root);
  if (owner === "another-account") throw appRootError("dure_root_foreign_owner", root);
  return link ? "linked" : "kept";
}

/** `dure doctor`'s row on Windows. */
function windowsRootRow(root, base, options) {
  if (!lstatOrNull(root)) return { ...base, ok: true, details: [{ path: root, state: "missing" }] };
  let owner;
  try {
    owner = windowsRootOwner(root, options);
  } catch (error) {
    const unread = error?.code === "dure_root_owner_unread";
    return {
      ...base,
      ok: false,
      guidance: unread
        ? `the owner of ${root} cannot be read; point DURE_HOME at a folder in your profile`
        : `${root} cannot be read (${error?.code ?? "unknown error"})`,
      details: [{ path: root, state: unread ? "owner-unread" : "unreadable" }],
    };
  }
  if (owner === "missing") {
    return {
      ...base,
      ok: false,
      guidance: `${root} cannot be read (ENOENT)`,
      details: [{ path: root, state: "unreadable" }],
    };
  }
  if (owner === "another-account") {
    return {
      ...base,
      ok: false,
      guidance: `another account on this computer owns ${root}; point DURE_HOME at a folder you own`,
      details: [{ path: root, state: "another-account" }],
    };
  }
  return { ...base, ok: true, details: [{ path: root, state: owner }] };
}

const ownedHere = ({ user, owner }) => owner === user || WINDOWS_SYSTEM_OWNERS.has(owner);

/**
 * This account's SID and the owner's of `folder`, read with PowerShell, or
 * undefined when they cannot be read. The path reaches PowerShell in an
 * environment variable, never in the command.
 */
function readWindowsOwner(folder, { run, systemRoot }) {
  const powershell = win32.join(
    systemRoot || "C:\\Windows",
    "System32",
    "WindowsPowerShell",
    "v1.0",
    "powershell.exe",
  );
  const script = [
    "$ErrorActionPreference = 'Stop'",
    "$security = Get-Acl -LiteralPath $env:DURE_OWNER_PATH",
    "$owner = $security.GetOwner([System.Security.Principal.SecurityIdentifier]).Value",
    "$user = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value",
    "[Console]::Out.Write($user + ' ' + $owner)",
  ].join("; ");
  const read = run(powershell, ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script], {
    encoding: "utf8",
    windowsHide: true,
    env: { ...process.env, DURE_OWNER_PATH: folder },
  });
  const match = /^(S-1-[0-9-]+) (S-1-[0-9-]+)$/.exec(String(read.stdout ?? "").trim());
  return read.status === 0 && match ? { user: match[1], owner: match[2] } : undefined;
}

/**
 * Create `folder` on Windows, and any missing folder above it, each with a
 * protected ACL (the owner and SYSTEM, nothing inherited, and passed to what
 * is made inside, as Hmux creates its own folders) set under a temporary
 * name. Before the rename the temporary folder must still be empty and this
 * account's: until its ACL is set it has the one it inherited. A step that
 * fails removes the temporary folder when it is empty, so no folder is left
 * with the ACL it inherited.
 */
function createProtected(folder, options) {
  const parent = dirname(folder);
  if (parent !== folder && !lstatOrNull(parent)) {
    try {
      createProtected(parent, options);
    } catch (error) {
      if (error?.code !== "EEXIST") throw error;
    }
  }
  const staged = `${folder}.dure-new-${randomBytes(6).toString("hex")}`;
  mkdirSync(staged);
  try {
    protectForOwner(staged, options);
    const read = readWindowsOwner(staged, options);
    if (!read || !ownedHere(read) || readdirSync(staged).length !== 0) {
      throw appRootError("dure_root_protect_failed", folder);
    }
    renameSync(staged, folder);
  } catch (error) {
    try {
      rmdirSync(staged);
    } catch {
      // Not empty: what another account put there is not removed, and the
      // refusal stands.
    }
    if (lstatOrNull(folder)) throw appRootError("EEXIST", folder);
    throw error;
  }
}

/** Give `folder` a protected ACL for this account and SYSTEM. */
function protectForOwner(folder, { run, systemRoot }) {
  const system32 = win32.join(systemRoot || "C:\\Windows", "System32");
  const options = { encoding: "utf8", windowsHide: true };
  const user = run(win32.join(system32, "whoami.exe"), ["/user", "/fo", "csv", "/nh"], options);
  const sid = /"(S-1-[0-9-]+)"/.exec(user.stdout ?? "")?.[1];
  if (user.status !== 0 || !sid) throw appRootError("dure_root_protect_failed", folder);
  const granted = run(
    win32.join(system32, "icacls.exe"),
    [folder, "/inheritance:r", "/grant:r", `*${sid}:(OI)(CI)F`, "*S-1-5-18:(OI)(CI)F"],
    options,
  );
  if (granted.status !== 0) throw appRootError("dure_root_protect_failed", folder);
}

export function loadAppControlDescriptor(directory) {
  try { return JSON.parse(readFileSync(join(directory, "server.json"), "utf8")); }
  catch { return null; }
}
