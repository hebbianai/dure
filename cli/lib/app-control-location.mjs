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
import { homedir, userInfo } from "node:os";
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
  "dure_root_protect_failed",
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
 *   inherited by what is made in it, and is checked before it takes its
 *   name (`checkStaged`).
 * - A folder this account owns: made `0700` through a descriptor opened
 *   without following a link. On Windows its ACL is left as it is.
 * - Owned by another account: refused (`dure_root_foreign_owner`), nothing
 *   changed. On Windows the Administrators group counts as this account, a
 *   folder in this account's profile is not read (`windowsRootOwner`), and
 *   one whose owner cannot be read is refused (`dure_root_owner_unread`).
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
    profile,
    realpath = realpathSync.native,
  } = {},
) {
  if (!lstatOrNull(root)) {
    try {
      if (platform === "win32") createProtected(root, { run, systemRoot, profile, realpath });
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
 * the app and the CLI leave a link to it. On Windows its owner is judged as
 * `ensureAppRoot` judges it, and its ACL is read (`windowsRootRow`).
 */
export function appRootDependency(
  environment = process.env,
  {
    platform = process.platform,
    geteuid = process.geteuid,
    run = spawnSync,
    systemRoot = process.env.SystemRoot,
    profile,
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
 * The Administrators group counts as this account on Windows, also as the
 * folder's owner: Windows Server gives it what an elevated process makes, and
 * it can read every account's files already. LocalSystem does not own a Dure
 * folder.
 */
const WINDOWS_ADMINISTRATORS = "S-1-5-32-544";

/** The security read in this process, by folder. */
const windowsReads = new Map();

/**
 * `value` as Windows compares paths, or undefined when it does not begin with
 * a drive or a share: `.` and `..` resolved, without a `\\?\` prefix, and in
 * any case, one character for one (no `ß` to `SS`).
 */
function windowsCanonical(value) {
  const plain = value.replace(/^\\\\\?\\UNC\\/i, "\\\\").replace(/^\\\\\?\\/, "");
  if (!/^(?:[A-Za-z]:[\\/]|[\\/]{2}[^\\/]+[\\/][^\\/]+)/.test(plain)) return undefined;
  return [...win32.resolve(plain)]
    .map((character) => {
      const upper = character.toUpperCase();
      return upper.length === character.length ? upper : character;
    })
    .join("");
}

/**
 * Whether `path` is `folder` or inside it, as Windows compares paths. A name
 * that only begins the same (`C:\Users\me2` for `C:\Users\me`) is not inside,
 * and neither is a path without a drive or a share.
 */
export function insideWindowsFolder(path, folder) {
  const inner = windowsCanonical(path);
  const outer = windowsCanonical(folder)?.replace(/\\+$/, "");
  if (inner === undefined || !outer) return false;
  return inner === outer || inner.startsWith(`${outer}\\`);
}

/** This account's profile folder as the system has it, not `USERPROFILE`. */
function accountProfile() {
  try {
    return userInfo().homedir;
  } catch {
    return undefined;
  }
}

/**
 * Whether the real path `real` is inside this account's profile, where only
 * this account, administrators and SYSTEM can make anything.
 */
function inProfile(real, { profile = accountProfile(), realpath }) {
  if (!real || !profile) return false;
  try {
    return insideWindowsFolder(real, realpath(profile));
  } catch {
    return false;
  }
}

function realOrUndefined(path, realpath) {
  try {
    return realpath(path);
  } catch {
    return undefined;
  }
}

function danglingLink(path) {
  if (!lstatOrNull(path)?.isSymbolicLink()) return false;
  try {
    statSync(path);
    return false;
  } catch (error) {
    return error?.code === "ENOENT";
  }
}

/**
 * Who owns the folder at `root` on Windows, after links and junctions:
 * - "profile": its real path is inside this account's profile, so its owner
 *   is not read;
 * - "this-account" or "another-account": read with PowerShell once per
 *   process; a read that fails throws `dure_root_owner_unread`;
 * - "missing": a link to nothing.
 * When Windows cannot name the real path (a folder on a volume with no drive
 * letter), the owner is read through `root` itself.
 */
function windowsRootOwner(root, options) {
  const real = realOrUndefined(root, options.realpath);
  if (real === undefined && danglingLink(root)) return "missing";
  if (inProfile(real, options)) return "profile";
  return ownedHere(windowsSecurity(root, real ?? root, options)) ? "this-account" : "another-account";
}

/** `target`'s security, read once per process; a read that failed is tried again. */
function windowsSecurity(root, target, options) {
  const key = windowsCanonical(target) ?? target;
  let read = windowsReads.get(key);
  if (!read) {
    read = readWindowsSecurity(target, options);
    if (!read) throw appRootError("dure_root_owner_unread", root);
    windowsReads.set(key, read);
  }
  return read;
}

/** The existing root on Windows; see `ensureAppRoot`. */
function windowsRoot(root, found, options) {
  const link = found.isSymbolicLink();
  if (!link && !found.isDirectory()) throw appRootError("dure_root_not_a_folder", root);
  const owner = windowsRootOwner(root, options);
  // A link to nothing holds nothing yet; writing through it fails on its own.
  if (owner === "missing") return "linked";
  if (owner === "another-account") throw appRootError("dure_root_foreign_owner", root);
  if (link && !statSync(root).isDirectory()) throw appRootError("dure_root_not_a_folder", root);
  return link ? "linked" : "kept";
}

/** Names `dure doctor` gives the groups an open ACL most often lets in. */
const WINDOWS_GROUP_NAMES = new Map([
  ["S-1-1-0", "Everyone"],
  ["S-1-5-11", "Authenticated Users"],
  ["S-1-5-32-545", "Users"],
]);

/**
 * `dure doctor`'s row on Windows: the owner as `ensureAppRoot` reads it, and
 * then the ACL, which is what keeps other accounts out. It says which other
 * accounts may read or write the folder, and the icacls line that closes it.
 */
function windowsRootRow(root, base, options) {
  if (!lstatOrNull(root)) return { ...base, ok: true, details: [{ path: root, state: "missing" }] };
  const unreadable = (code) => ({
    ...base,
    ok: false,
    guidance:
      code === "dure_root_owner_unread"
        ? `the owner of ${root} cannot be read; point DURE_HOME at a folder in your profile`
        : `${root} cannot be read (${code ?? "unknown error"})`,
    details: [{ path: root, state: code === "dure_root_owner_unread" ? "owner-unread" : "unreadable" }],
  });
  let owner;
  let read;
  const target = realOrUndefined(root, options.realpath) ?? root;
  try {
    owner = windowsRootOwner(root, options);
    if (owner === "missing") return unreadable("ENOENT");
    read = windowsSecurity(root, target, options);
  } catch (error) {
    return unreadable(error?.code);
  }
  if (owner === "another-account") {
    return {
      ...base,
      ok: false,
      guidance: `another account on this computer owns ${target}; point DURE_HOME at a folder you own`,
      details: [{ path: root, target, state: "another-account" }],
    };
  }
  const open = openTo(read);
  if (open.length > 0) {
    const names = open.map((sid) => WINDOWS_GROUP_NAMES.get(sid) ?? sid).join(", ");
    const grants = [`"*${read.user}:(OI)(CI)F"`, '"*S-1-5-18:(OI)(CI)F"'].join(" ");
    const removed = open.map((sid) => `*${sid}`).join(" ");
    return {
      ...base,
      ok: false,
      guidance:
        `other accounts on this computer can open ${target} (${names}); run: ` +
        `icacls "${target}" /inheritance:r /grant:r ${grants} /remove:g ${removed}`,
      details: [{ path: root, target, state: "open", openTo: open }],
    };
  }
  return { ...base, ok: true, details: [{ path: root, target, state: owner }] };
}

const ownedHere = ({ user, owner }) => owner === user || owner === WINDOWS_ADMINISTRATORS;

/** Access that lets an account read or change a folder or what is in it. */
const WINDOWS_READ_OR_WRITE =
  0x1 | 0x2 | 0x4 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x1000_0000 | 0x4000_0000 | 0x8000_0000;

/**
 * Who besides this account may read or write: every account an allowing
 * entry names, other than this account, SYSTEM, the Administrators group,
 * and the creator's placeholders (CREATOR OWNER, OWNER RIGHTS).
 */
function openTo({ user, rules }) {
  const kept = new Set([user, "S-1-5-18", WINDOWS_ADMINISTRATORS, "S-1-3-0", "S-1-3-4"]);
  const open = rules.filter(
    (rule) => rule.allow && !kept.has(rule.sid) && (rule.rights & WINDOWS_READ_OR_WRITE) !== 0,
  );
  return [...new Set(open.map((rule) => rule.sid))];
}

/** Protected, with entries for this account and SYSTEM alone. */
const privateAcl = ({ user, protected: isProtected, rules }) =>
  isProtected && rules.every((rule) => rule.sid === user || rule.sid === "S-1-5-18");

/**
 * This account's SID, the owner's of `folder`, whether its ACL is protected,
 * and its entries: read with PowerShell, or undefined when they cannot be
 * read. The read uses .NET alone, no cmdlet: Windows PowerShell started from
 * PowerShell 7 inherits a module path it cannot load. The path reaches
 * PowerShell in an environment variable, never in the command.
 */
function readWindowsSecurity(folder, { run, systemRoot }) {
  const powershell = win32.join(
    systemRoot || "C:\\Windows",
    "System32",
    "WindowsPowerShell",
    "v1.0",
    "powershell.exe",
  );
  const script = [
    "$ErrorActionPreference = 'Stop'",
    "$sid = [System.Security.Principal.SecurityIdentifier]",
    "$security = [System.IO.Directory]::GetAccessControl($env:DURE_OWNER_PATH)",
    "$user = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value",
    "[Console]::Out.Write($user + ' ' + $security.GetOwner($sid).Value + ' ' + $security.AreAccessRulesProtected)",
    "foreach ($rule in $security.GetAccessRules($true, $true, $sid)) { [Console]::Out.Write([Environment]::NewLine + $rule.IdentityReference.Value + ' ' + $rule.AccessControlType + ' ' + [int]$rule.FileSystemRights) }",
  ].join("; ");
  const read = run(powershell, ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script], {
    encoding: "utf8",
    windowsHide: true,
    timeout: 30_000,
    env: { ...process.env, DURE_OWNER_PATH: folder },
  });
  if (read.status !== 0) return undefined;
  const [head = "", ...lines] = String(read.stdout ?? "").trim().split(/\r?\n/);
  const top = /^(S-1-[0-9-]+) (S-1-[0-9-]+) (True|False)$/.exec(head);
  const rules = lines.map((line) => /^(S-1-[0-9-]+) (Allow|Deny) (-?[0-9]+)$/.exec(line));
  if (!top || rules.some((rule) => !rule)) return undefined;
  return {
    user: top[1],
    owner: top[2],
    protected: top[3] === "True",
    rules: rules.map(([, sid, type, rights]) => ({ sid, allow: type === "Allow", rights: Number(rights) | 0 })),
  };
}

/**
 * Create `folder` on Windows, and any missing folder above it, each with a
 * protected ACL (the owner and SYSTEM, nothing inherited, and passed to what
 * is made inside, as Hmux creates its own folders) set under a temporary
 * name. A step that fails removes the temporary folder when it is empty, so
 * no folder is left with the ACL it inherited.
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
    checkStaged(staged, folder, options);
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

/**
 * Before the staged folder takes its name: until its ACL was set it had the
 * one it inherited. Outside the profile it must still be this account's, with
 * a protected ACL for this account and SYSTEM alone; inside it no other
 * account could change it, so that is not read. Either way it must be empty.
 */
function checkStaged(staged, folder, options) {
  if (!inProfile(realOrUndefined(staged, options.realpath), options)) {
    const read = readWindowsSecurity(staged, options);
    if (!read) throw appRootError("dure_root_owner_unread", folder);
    if (!ownedHere(read) || !privateAcl(read)) throw appRootError("dure_root_foreign_owner", folder);
  }
  if (readdirSync(staged).length !== 0) throw appRootError("dure_root_foreign_owner", folder);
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

/** A new private folder, with the same inheritable Windows ACL as the app root. */
export function createPrivateFolder(folder) {
  if (process.platform !== "win32") return mkdirSync(folder, { mode: 0o700 });
  createProtected(folder, { run: spawnSync, systemRoot: process.env.SystemRoot, realpath: realpathSync.native });
}

/** Deletion requires the actual owner's identity, even inside the user's profile. */
export function ownsFolder(folder, stat) {
  if (process.platform !== "win32") return stat.uid === process.geteuid();
  const read = readWindowsSecurity(folder, { run: spawnSync, systemRoot: process.env.SystemRoot });
  return Boolean(read && read.owner === read.user);
}

export function loadAppControlDescriptor(directory) {
  try { return JSON.parse(readFileSync(join(directory, "server.json"), "utf8")); }
  catch { return null; }
}
