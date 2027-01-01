import { environmentValue, spawnSync } from "./program-launch.mjs";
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
  readlinkSync,
  realpathSync,
  renameSync,
  rmdirSync,
  statSync,
} from "node:fs";
import { homedir, userInfo } from "node:os";
import { basename, dirname, join, resolve, win32 } from "node:path";

/** The backend profile the app on this computer publishes to. */
export const APP_BACKEND_ID = "local";

export function appControlDirectory(environment = process.env) {
  const channel = environmentValue(environment, "DURE_APP_CHANNEL") ?? environmentValue(environment, "HEBBIAN_APP_CHANNEL") ?? "stable";
  if (!/^[a-z0-9-]{1,64}$/.test(channel)) throw new Error("Invalid Dure app channel.");
  const root = appRootDirectory(environment);
  return channel === "stable" ? root : join(root, "channels", channel);
}

export function appRootDirectory(environment = process.env, homeDirectory = homedir()) {
  return environmentValue(environment, "DURE_HOME") || join(homeDirectory, ".dure");
}

/** The refusals of `ensureAppRoot`: a root this account cannot keep private. */
export const APP_ROOT_REFUSALS = new Set([
  "dure_root_foreign_owner",
  "dure_root_open",
  "dure_root_owner_unread",
  "dure_root_protect_failed",
  "dure_root_unsafe_parent",
]);

/**
 * Every CLI writer calls this before creating the Dure home. Keep the
 * rules in sync with dure_session_runtime::application_home.
 *
 * On Unix, create missing ancestors privately under a safe parent (owned
 * by us or root, sticky if world-writable). Tighten our folder to 0700
 * through an open descriptor. Leave an owned link and target unchanged.
 * On Windows protect each new folder for its owner and SYSTEM before
 * publishing it. Outside our profile an existing folder or junction target
 * must be ours and closed to other accounts, and every link on the way to it
 * must stand in our profile. Its ACL is left alone.
 *
 * Reject non-folders, foreign owners, folders open to others on Windows and
 * unverifiable ownership. Return
 * "created", "private", "tightened", "linked" or "kept".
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
  if (platform === "win32") refuseOpenLinks(root, { profile, realpath });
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
 * Refuses, before a program reads its first record there, a Dure home that
 * another Windows account owns or can open; it makes nothing. Node's stat
 * can't say whose file a record is on Windows, so the home answers for all of
 * them. In this account's profile nothing is read, as in `ensureAppRoot`, and
 * elsewhere it is read once per process. A process that goes on asks again
 * before each request: a home that was missing may be another account's now.
 * Unix records carry their own owner and mode.
 */
export function requireClosedHome(
  environment = process.env,
  {
    platform = process.platform,
    run = spawnSync,
    systemRoot = process.env.SystemRoot,
    profile,
    realpath = realpathSync.native,
  } = {},
) {
  if (platform !== "win32") return;
  for (const root of dureHomes(environment).keys()) {
    refuseOpenLinks(root, { profile, realpath });
    const found = lstatOrNull(root);
    if (found) windowsRoot(root, found, { run, systemRoot, profile, realpath });
  }
}

/**
 * Where the file at `path` on Windows really is, with every link followed, if
 * that is in a Dure home closed to other accounts: undefined elsewhere, and it
 * throws as `requireClosedHome` does for a home that isn't closed. A file
 * elsewhere has no owner Node can read, so what Dure trusts a server by must be
 * in here. Read it at the path this gives: a link outside may lead somewhere
 * else by then.
 */
export function pathInClosedHome(path, environment = process.env) {
  requireClosedHome(environment);
  const real = realOrUndefined(path, realpathSync.native);
  const inside = real !== undefined && [...dureHomes(environment).keys()].some((home) => {
    const folder = realOrUndefined(home, realpathSync.native);
    return folder !== undefined && insideWindowsFolder(real, folder);
  });
  return inside ? real : undefined;
}

/** The folders this environment names as a Dure home, each with the variable
 * that names it or could name another. */
function dureHomes(environment) {
  const orchestration = "DURE_ORCHESTRATION_HOME";
  const named = environmentValue(environment, orchestration, "win32");
  return new Map([...(named ? [[named, orchestration]] : []), [appRootDirectory(environment), "DURE_HOME"]]);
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
    const rows = [...dureHomes(environment)]
      .map(([home, variable]) => windowsRootRow(home, { ...base, variable }, { run, systemRoot, profile, realpath }));
    return rows.find((row) => !row.ok) ?? rows.at(-1);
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

function appRootError(code, root, advice) {
  return Object.assign(new Error(`${code}: ${advice ?? root}`), { code });
}

// Windows Server can give Administrators ownership of a folder made while elevated.
const WINDOWS_ADMINISTRATORS = "S-1-5-32-544";

/** How many links may lead on from one another; Windows itself follows 63. */
const MAX_LINKS = 63;

/** The security read in this process, by folder: its path and which one it is. */
const windowsReads = new Map();

/** `path` without the prefix that hands it to Windows as it stands, where it
 * goes on with a share or a drive letter. */
const withoutPrefix = (path) =>
  path.replace(/^\\\\\?\\UNC\\/i, "\\\\").replace(/^\\\\\?\\(?=[A-Za-z]:)/, "");

/**
 * `value` as Windows compares paths, or undefined when it does not begin with
 * a drive or a share: `.` and `..` resolved, without a `\\?\` prefix, and in
 * any case, one character for one (no `ß` to `SS`).
 */
function windowsCanonical(value) {
  const plain = withoutPrefix(value);
  if (!/^(?:[A-Za-z]:[\\/]|[\\/]{2}[^\\/]+[\\/][^\\/]+)/.test(plain)) return undefined;
  return [...win32.resolve(plain)]
    .map((character) => {
      const upper = character.toUpperCase();
      return upper.length === character.length ? upper : character;
    })
    .join("");
}

/** Compare whole Windows path components on the same drive or share. */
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

/** Whether the resolved folder is under this account's profile, where only this
 * account, administrators and SYSTEM can make anything. */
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

/** Whether `level` is really somewhere else than its parent folder: a drive
 * mounted in a folder, or a junction to a drive by its internal name. Node's
 * lstat shows both as plain folders. */
function leadsElsewhere(level) {
  const real = realOrUndefined(level, realpathSync.native);
  const parent = realOrUndefined(dirname(level), realpathSync.native);
  // Windows names no real path on some drives, such as one in memory, nor for
  // a folder that this account may pass through but not open.
  if (!real || !parent) return lstatSync(level).dev !== statSync(dirname(level)).dev;
  const name = windowsCanonical(join(parent, basename(level)));
  if (windowsCanonical(real) === name) return false;
  // Not so for a short name (`PROGRA~1`), which its folder doesn't list.
  if (windowsCanonical(dirname(real)) !== windowsCanonical(parent)) return true;
  try {
    return readdirSync(parent).some((entry) => windowsCanonical(join(parent, entry)) === name);
  } catch {
    return true;
  }
}

/**
 * Refuses a Windows root that a link outside the profile leads to, whether it
 * is there yet or not: whoever can change the link decides which folder is the
 * home. The way to the profile itself is the system's. Where a link in the
 * profile leads is looked at the same way.
 */
function refuseOpenLinks(root, { profile = accountProfile(), realpath }, followed = 0) {
  const end = profile && windowsCanonical(profile);
  for (let level = resolve(withoutPrefix(root)); dirname(level) !== level; level = dirname(level)) {
    if (end && windowsCanonical(level) === end) return;
    const found = lstatOrNull(level);
    if (!found) continue;
    if (!found.isSymbolicLink() && !(process.platform === "win32" && leadsElsewhere(level))) continue;
    if (followed > MAX_LINKS || !inProfile(realOrUndefined(dirname(level), realpath), { profile, realpath })) {
      throw appRootError("dure_root_open", root,
        `${level} is a link outside your profile, which other accounts may point elsewhere; use the folder it leads to, or one in your profile`);
    }
    if (found.isSymbolicLink()) {
      refuseOpenLinks(resolve(dirname(level), readlinkSync(level)), { profile, realpath }, followed + 1);
    }
  }
}

// Windows can return ENOENT through a junction to a file. Only a link
// whose target is also missing counts as dangling. When a volume lacks
// a drive letter, read the owner through the original path.
function windowsRootOwner(root, found, options) {
  const real = realOrUndefined(root, options.realpath);
  if (!found.isSymbolicLink()) {
    if (!found.isDirectory()) throw appRootError("dure_root_not_a_folder", root);
  } else {
    const folder = statSync(root, { throwIfNoEntry: false });
    if (!folder && !real && !statSync(resolve(dirname(root), readlinkSync(root)), { throwIfNoEntry: false })) {
      return "missing";
    }
    if (!folder?.isDirectory()) throw appRootError("dure_root_not_a_folder", root);
  }
  if (inProfile(real, options)) return "profile";
  return ownedHere(windowsSecurity(root, real ?? root, options)) ? "this-account" : "another-account";
}

/** `target`'s security, read once per process; a read that failed is tried
 * again, and so is a folder made anew at the same path. */
function windowsSecurity(root, target, options) {
  const { dev, ino } = statSync(root, { bigint: true });
  const key = `${dev}:${ino} ${windowsCanonical(target) ?? target}`;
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
  const owner = windowsRootOwner(root, found, options);
  // A link to nothing holds nothing yet; writing through it fails on its own.
  if (owner === "missing") return "linked";
  if (owner === "another-account") throw appRootError("dure_root_foreign_owner", root);
  if (owner === "this-account") {
    const target = realOrUndefined(root, options.realpath) ?? root;
    const read = windowsSecurity(root, target, options);
    if (openTo(read).length > 0) throw appRootError("dure_root_open", root, howToClose(root, target, read));
  }
  return link ? "linked" : "kept";
}

/** Names `dure doctor` gives the groups an open ACL most often lets in. */
const WINDOWS_GROUP_NAMES = new Map([
  ["S-1-1-0", "Everyone"],
  ["S-1-5-11", "Authenticated Users"],
  ["S-1-5-32-545", "Users"],
]);

/** Who else can open the `target` of `root`, and what to do. Closing a folder
 * leaves what another account put in it that account's, so the command that
 * shuts them out is only for an empty one. */
function howToClose(root, target, read) {
  const open = openTo(read);
  const names = open.map((sid) => WINDOWS_GROUP_NAMES.get(sid) ?? sid).join(", ");
  if (!isEmpty(root)) {
    return `other accounts on this computer can open ${target} (${names}) and may have changed what is in it; ` +
      "use a folder in your profile, or a new one";
  }
  const grants = [`"*${read.user}:(OI)(CI)F"`, '"*S-1-5-18:(OI)(CI)F"'].join(" ");
  return `other accounts on this computer can open ${target} (${names}); run: ` +
    `icacls "${target}" /inheritance:r /grant:r ${grants} /remove:g ${open.map((sid) => `*${sid}`).join(" ")}`;
}

function isEmpty(folder) {
  try {
    return readdirSync(folder).length === 0;
  } catch {
    return false;
  }
}

/**
 * `dure doctor`'s row on Windows: the owner as `ensureAppRoot` reads it, and
 * then the ACL, which is what keeps other accounts out. It says which other
 * accounts may read or write the folder, and the icacls line that closes it.
 */
function windowsRootRow(root, { variable, ...base }, options) {
  const refused = (state, guidance) => ({ ...base, ok: false, guidance, details: [{ path: root, state }] });
  const unreadable = ({ code, message }) => {
    if (code === "dure_root_owner_unread") {
      return refused("owner-unread", `the owner of ${root} cannot be read; point ${variable} at a folder in your profile`);
    }
    if (code === "dure_root_not_a_folder") return refused("not-a-folder", `${root} is not a folder`);
    if (code === "dure_root_open") return refused("open", message.slice(`${code}: `.length));
    return refused("unreadable", `${root} cannot be read (${code ?? "unknown error"})`);
  };
  let owner;
  let read;
  let found;
  const target = realOrUndefined(root, options.realpath) ?? root;
  try {
    refuseOpenLinks(root, options);
    found = lstatOrNull(root);
    if (!found) return { ...base, ok: true, details: [{ path: root, state: "missing" }] };
    owner = windowsRootOwner(root, found, options);
    if (owner === "missing") return unreadable({ code: "ENOENT" });
    read = windowsSecurity(root, target, options);
  } catch (error) {
    return unreadable(error);
  }
  if (owner === "another-account" || !ownedHere(read)) {
    return {
      ...base,
      ok: false,
      guidance: `another account on this computer owns ${target}; point ${variable} at a folder you own`,
      details: [{ path: root, target, state: "another-account" }],
    };
  }
  // Another program can let its accounts read a folder in the profile. Dure
  // closes what is in it, entry by entry, so only writing is wrong there.
  const open = openTo(read, owner === "profile" ? WINDOWS_WRITE : WINDOWS_READ_OR_WRITE);
  if (open.length > 0) {
    return {
      ...base,
      ok: false,
      guidance: howToClose(root, target, read),
      details: [{ path: root, target, state: "open", openTo: open }],
    };
  }
  return { ...base, ok: true, details: [{ path: root, target, state: owner }] };
}

const ownedHere = ({ user, owner }) => owner === user || owner === WINDOWS_ADMINISTRATORS;

/** Access that lets an account read or change a folder or what is in it: what
 * Hmux counts as writing (`WRITES` in private_storage/windows/entry.rs), and
 * reading. With the right to write attributes alone, an empty folder can be
 * made a junction. */
const WINDOWS_READ_OR_WRITE =
  0x1 | 0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x1000_0000 | 0x4000_0000 | 0x8000_0000;
const WINDOWS_WRITE = WINDOWS_READ_OR_WRITE & ~(0x1 | 0x8000_0000);

/**
 * Who besides this account may read or write, or has one of `rights`: every
 * account an allowing entry names, other than this account, SYSTEM, the
 * Administrators group, and the creator's placeholders (CREATOR OWNER, OWNER
 * RIGHTS).
 */
function openTo({ user, rules }, rights = WINDOWS_READ_OR_WRITE) {
  const kept = new Set([user, "S-1-5-18", WINDOWS_ADMINISTRATORS, "S-1-3-0", "S-1-3-4"]);
  const open = rules.filter(
    (rule) => rule.allow && !kept.has(rule.sid) && (rule.rights & rights) !== 0,
  );
  return [...new Set(open.map((rule) => rule.sid))];
}

/**
 * Closes `path` on Windows where other accounts could only read it, as a start
 * on the account does, and answers how it stands: `closed`, `changeable` where
 * another account owns it or may change it, which stays as it is, or `unknown`
 * where that can't be read or it couldn't be closed. With `readable` others may
 * go on reading it. With `made`, for an empty folder the caller just made, what
 * its parent lets others change is closed too.
 */
export function closeToOthers(path, {
  file = false, readable = false, made = false, run = spawnSync, systemRoot = process.env.SystemRoot,
} = {}) {
  const read = readWindowsSecurity(path, { run, systemRoot, file });
  if (!read) return "unknown";
  if (!ownedHere(read) || (!made && openTo(read, WINDOWS_WRITE).length > 0)) return "changeable";
  const open = openTo(read);
  if (readable || open.length === 0) return "closed";
  const full = file ? "F" : "(OI)(CI)F";
  run(win32.join(systemRoot || "C:\\Windows", "System32", "icacls.exe"), [
    path, "/inheritance:r", "/grant:r", `*${read.user}:${full}`, `*S-1-5-18:${full}`,
    "/remove:g", ...open.map((sid) => `*${sid}`),
  ], { encoding: "utf8", windowsHide: true });
  const now = readWindowsSecurity(path, { run, systemRoot, file });
  return now && openTo(now).length === 0 ? "closed" : "unknown";
}

/**
 * Why Windows' own ssh doesn't use the private key at `path`: its drive keeps
 * no access lists, another account owns it, or an entry of its access list allows anyone but this account,
 * SYSTEM and the Administrators group anything at all. For the last there is
 * a `command` that closes it, quoted for PowerShell. Undefined where neither
 * holds, or the list can't be read. It starts PowerShell, so it is asked only
 * after a server refused the login.
 */
export function refusedKeyFile(path, { run = spawnSync, systemRoot = process.env.SystemRoot } = {}) {
  const read = readWindowsSecurity(path, { run, systemRoot, file: true });
  if (!read) return undefined;
  // Windows' answer for a drive that keeps no owners and no access lists.
  if (read.owner === "S-1-1-0") {
    return {
      why: `The drive of the key file ${path} can't keep other accounts out, so ssh doesn't use the key. ` +
        "Keep it on a drive formatted with NTFS.",
    };
  }
  if (!ownedHere(read) && read.owner !== "S-1-5-18") {
    return {
      why: `Another account on this computer owns the key file ${path}, so ssh doesn't use it. ` +
        "Choose a key file of your own for this Host.",
    };
  }
  const kept = new Set([read.user, "S-1-5-18", WINDOWS_ADMINISTRATORS]);
  const open = [...new Set(read.rules.filter((rule) => rule.allow && !kept.has(rule.sid)).map((rule) => rule.sid))];
  if (open.length === 0) return undefined;
  const names = open.map((sid) => WINDOWS_GROUP_NAMES.get(sid) ?? sid).join(", ");
  // PowerShell ends such a text at a curly apostrophe too.
  const quoted = (text) => `'${text.replace(/['\u2018-\u201b]/g, "$&$&")}'`;
  return {
    why: `Other accounts on this computer can open the key file ${path} (${names}), so ssh doesn't use it.`,
    command: ["icacls", quoted(path), "/inheritance:r", "/grant:r", quoted(`*${read.user}:F`), quoted("*S-1-5-18:F"),
      "/remove:g", ...open.map((sid) => quoted(`*${sid}`))].join(" "),
  };
}

/** Protected, with entries for this account and SYSTEM alone. */
const privateAcl = ({ user, protected: isProtected, rules }) =>
  isProtected && rules.every((rule) => rule.sid === user || rule.sid === "S-1-5-18");

/**
 * This account's SID, the path owner's, whether its ACL is protected,
 * and its entries: read with PowerShell, or undefined when they cannot be
 * read. The read uses .NET alone, no cmdlet: Windows PowerShell started from
 * PowerShell 7 inherits a module path it cannot load. The path reaches
 * PowerShell in an environment variable, never in the command.
 */
function readWindowsSecurity(path, { run, systemRoot, file = false }) {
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
    file
      ? "$security = [System.IO.File]::GetAccessControl($env:DURE_OWNER_PATH)"
      : "$security = [System.IO.Directory]::GetAccessControl($env:DURE_OWNER_PATH)",
    "$user = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value",
    "[Console]::Out.Write($user + ' ' + $security.GetOwner($sid).Value + ' ' + $security.AreAccessRulesProtected)",
    "foreach ($rule in $security.GetAccessRules($true, $true, $sid)) { [Console]::Out.Write([Environment]::NewLine + $rule.IdentityReference.Value + ' ' + $rule.AccessControlType + ' ' + [int]$rule.FileSystemRights) }",
  ].join("; ");
  const read = run(powershell, ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script], {
    encoding: "utf8",
    windowsHide: true,
    timeout: 30_000,
    env: { ...process.env, DURE_OWNER_PATH: path },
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
  // No Unix mode on Windows. The profile supplies inherited access until
  // protection is set. The backend itself refuses a home others can open.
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
  // What an elevated process makes belongs to the Administrators group, and
  // Hmux keeps its state only in a folder this account owns.
  const owned = granted.status === 0 && run(win32.join(system32, "icacls.exe"), [folder, "/setowner", `*${sid}`], options);
  if (!owned || owned.status !== 0) throw appRootError("dure_root_protect_failed", folder);
}

/** A new private folder, with the same inheritable Windows ACL as the app root. */
export function createPrivateFolder(folder) {
  if (process.platform !== "win32") return mkdirSync(folder, { mode: 0o700 });
  createProtected(folder, { run: spawnSync, systemRoot: process.env.SystemRoot, realpath: realpathSync.native });
}

/** Deletion requires the actual owner's identity, even inside the user's profile. */
export function ownsEntry(path, stat, {
  platform = process.platform, run = spawnSync, systemRoot = process.env.SystemRoot,
} = {}) {
  if (platform !== "win32") return BigInt(stat.uid) === BigInt(process.geteuid());
  const read = readWindowsSecurity(path, { run, systemRoot, file: stat.isFile() });
  return Boolean(read && read.owner === read.user);
}

export function loadAppControlDescriptor(directory) {
  try { return JSON.parse(readFileSync(join(directory, "server.json"), "utf8")); }
  catch { return null; }
}
