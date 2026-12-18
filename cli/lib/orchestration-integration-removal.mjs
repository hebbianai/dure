// `dure integration uninstall`. Dure's entries are in the person's own settings
// and in the copy of them each account has in `<DURE_HOME>/accounts`. The app
// and the backend make that copy when they start an agent there, and nothing
// takes the entries out again once no agent starts. One rule says which entries
// are Dure's in all of these files, and it needs no receipt: an uninstall that
// was cut short, or that ran before Dure knew the copies, finishes when it runs
// again.
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { acquireAccountOverlayLock, holdingClaudeSharedState } from "./account-overlay-lock.mjs";
import {
  isLifecycleHook,
  LIFECYCLE_SCRIPT,
  MCP_NAME,
  MCP_SERVER_SCRIPT,
  RECEIPT,
  relayEntryLayout,
  removeClaudeServer,
  removeCodexServer,
  removeHooks,
} from "./orchestration-integration-entries.mjs";

/** Between a payload's name and the process that set it aside to delete it. */
const SET_ASIDE = ".remove-";
/** A provider that writes its settings while Dure does: read them again. */
const WRITE_ATTEMPTS = 3;

/**
 * Checks everything an uninstall of one provider changes and changes nothing:
 * throws when the payload isn't Dure's, or when a file that names the
 * integration can't be read or changed. Returns the removal.
 *
 * The person's own settings go first, together with the payload or not at all.
 * The accounts' copies follow, when no launch can copy the entries there again.
 */
export function prepareIntegrationRemoval({ target, global, dureHome, timeoutMs }) {
  const installRoots = installRootPaths(target);
  const payload = installedPayload(target, installRoots);
  // A folder of its own or a project has no copies, and its receipt, also one
  // that was set aside, is what says that Dure was installed there.
  const everywhere = global && !target.staged;
  const files = [];
  if (payload || everywhere) {
    const edits = entryEdits(target, installRoots, payload?.receipt);
    files.push(...edits.map(([file, edit]) => ({ file, edit })));
    for (const account of everywhere ? accountFolders(dureHome, target.provider) : []) {
      const folder = path.join(dureHome, "accounts", account);
      files.push(...edits.map(([file, edit]) => ({ account, file: path.join(folder, path.basename(file)), edit })));
    }
  }
  const changes = changeable(files, payload);

  const remove = () => {
    removeFromHome(target, payload, changes.filter(({ account }) => account === undefined));
    removeFromCopies(dureHome, timeoutMs, changes.filter(({ account }) => account !== undefined));
  };
  return () => {
    if (payload || changes.length > 0) {
      const shared = everywhere && target.adapter.nativeConfig === "claude-json";
      if (shared) holdingClaudeSharedState({ dureHome, timeoutMs }, remove);
      else remove();
    }
    for (const left of setAsidePayloads(target)) fs.rmSync(left, { recursive: true, force: true });
  };
}

/** The provider's two settings files, each with what takes Dure's entries out
 * of its content. */
function entryEdits(target, installRoots, receipt) {
  const ownsServer = (entry) =>
    relayEntryLayout(entry)?.provider === target.provider ||
    installRoots.some((root) => entry?.args?.[0] === path.join(root, MCP_SERVER_SCRIPT));
  const ownsHook = (command) =>
    isLifecycleHook(command, installRoots) || (receipt !== undefined && command === receipt.lifecycleCommand);
  const withoutServer = target.staged
    ? () => "" // the whole file is Dure's
    : {
        "claude-json": (content) => editJson(content, (settings) => removeClaudeServer(settings, ownsServer)),
        "codex-toml": (content) => removeCodexServer(content, ownsServer),
      }[target.adapter.nativeConfig];
  return [
    [path.resolve(target.nativeConfigPath), withoutServer],
    [path.resolve(target.hookPath), (content) => editJson(content, (settings) => removeHooks(settings, ownsHook))],
  ];
}

/** The files among `files` that hold Dure's entries. Throws when one of them,
 * or the payload, can't be changed. */
function changeable(files, payload) {
  const refused = [];
  const check = (location, test) => {
    try {
      return test();
    } catch (error) {
      refused.push(`${location} (${error.message})`);
      return false;
    }
  };
  const changes = files.filter(({ file, edit }) => check(file, () => readEntries(file, edit) !== null));
  if (payload) check(payload.root, () => assertWritable(path.dirname(payload.root)) ?? true);
  if (refused.length === 0) return changes;
  throw new Error(
    `nothing was removed: Dure's integration can't be taken out of ${refused.join(", ")}. Run the command again once it can`,
  );
}

function removeFromHome(target, payload, changes) {
  const written = [];
  const skill = path.join(target.skillRoot, "SKILL.md");
  try {
    for (const { file, edit } of changes) {
      const before = replaceEntries(file, edit);
      if (before) written.push({ file, ...before });
    }
    if (!payload) return;
    if (isInstalledSkill(target.skillRoot, skill, payload.root)) {
      const before = { file: skill, bytes: fs.readFileSync(skill), mode: fs.statSync(skill).mode & 0o7777 };
      fs.rmSync(skill);
      written.push(before);
    }
    // While the receipt is in its place, an uninstall that is cut short starts
    // over; once it is set aside, only deleting it is left.
    if (payload.root === payload.receipt.installRoot) {
      fs.renameSync(payload.root, `${payload.root}${SET_ASIDE}${process.pid}-${crypto.randomUUID()}`);
    }
  } catch (error) {
    for (const { file, bytes, mode } of written) writeWhole(file, bytes, mode, () => true);
    throw error;
  }
  if (fs.existsSync(target.skillRoot) && fs.readdirSync(target.skillRoot).length === 0) fs.rmdirSync(target.skillRoot);
}

function removeFromCopies(dureHome, timeoutMs, changes) {
  const failed = [];
  for (const { account, file, edit } of changes) {
    try {
      const release = acquireAccountOverlayLock({ dureHome, name: account, label: `account ${account}`, timeoutMs });
      try {
        replaceEntries(file, edit);
      } finally {
        release();
      }
    } catch (error) {
      failed.push(`${file} (${error.message})`);
    }
  }
  if (failed.length > 0) {
    throw new Error(`Dure's entries are still in ${failed.join(", ")}. Run the command again to finish`);
  }
}

/** The payload an install put there with its receipt, or the one an uninstall
 * set aside and was cut short before it deleted it. */
function installedPayload(target, installRoots) {
  const receiptAt = (root) => JSON.parse(fs.readFileSync(path.join(root, RECEIPT), "utf8"));
  const isOwned = (receipt, roots) =>
    receipt?.schemaVersion === 1 && receipt.provider === target.provider && roots.includes(receipt.installRoot);
  if (fs.existsSync(path.join(target.installRoot, RECEIPT))) {
    const root = fs.realpathSync(target.installRoot);
    const receipt = receiptAt(root);
    if (isOwned(receipt, [root])) return { root, receipt };
    throw new Error(`refusing to remove unowned integration root: ${target.installRoot}`);
  }
  for (const root of setAsidePayloads(target)) {
    try {
      const receipt = receiptAt(root);
      if (isOwned(receipt, installRoots)) return { root, receipt };
    } catch {
      // Its deletion had begun: what it held of the settings was gone by then.
    }
  }
  return null;
}

function setAsidePayloads(target) {
  const folder = path.dirname(target.installRoot);
  const prefix = `${path.basename(target.installRoot)}${SET_ASIDE}`;
  if (!fs.existsSync(folder)) return [];
  return fs
    .readdirSync(folder, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && entry.name.startsWith(prefix))
    .filter(({ name }) => /^\d+-[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(name.slice(prefix.length)))
    .map(({ name }) => path.join(folder, name));
}

/** The install root by the path Dure uses and by the one an install resolved it
 * to, also when the folder itself is gone. */
function installRootPaths(target) {
  const parent = path.dirname(target.installRoot);
  const name = path.basename(target.installRoot);
  const resolved = fs.existsSync(parent)
    ? fs.realpathSync(parent)
    : fs.existsSync(target.providerRoot)
      ? path.resolve(fs.realpathSync(target.providerRoot), path.relative(target.providerRoot, parent))
      : parent;
  return [...new Set([path.resolve(target.installRoot), path.join(resolved, name)])];
}

/** The account folders Dure made for `provider`. It never makes a link. */
function accountFolders(dureHome, provider) {
  const accounts = path.join(dureHome, "accounts");
  if (process.platform === "win32" || !fs.lstatSync(accounts, { throwIfNoEntry: false })?.isDirectory()) return [];
  return fs
    .readdirSync(accounts, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && entry.name.startsWith(`${provider}-`))
    .map(({ name }) => name)
    .sort();
}

const isInstalledSkill = (folder, skill, payloadRoot) => {
  const installed = path.join(payloadRoot, "SKILL.md");
  return (
    fs.lstatSync(folder, { throwIfNoEntry: false })?.isDirectory() === true &&
    fs.lstatSync(skill, { throwIfNoEntry: false })?.isFile() === true &&
    fs.existsSync(installed) &&
    fs.readFileSync(skill).equals(fs.readFileSync(installed))
  );
};

/** What `file` holds, and holds without Dure's entries, or null when there are
 * none. One that doesn't name the integration is the person's alone, whatever
 * else is wrong with it. */
function readEntries(file, edit) {
  const found = fs.statSync(file, { throwIfNoEntry: false });
  if (!found?.isFile()) return null;
  const bytes = fs.readFileSync(file);
  if (!bytes.includes(MCP_NAME) && !bytes.includes(LIFECYCLE_SCRIPT)) return null;
  const content = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  const next = edit(content);
  if (next === content) return null;
  if (fs.lstatSync(file).isSymbolicLink()) throw new Error("it is a link");
  if (process.getuid && found.uid !== process.getuid()) throw new Error("it belongs to another user");
  assertWritable(path.dirname(file));
  return { bytes, next, mode: found.mode & 0o7777 };
}

const assertWritable = (folder) => fs.accessSync(folder, fs.constants.W_OK | fs.constants.X_OK);

/** Takes Dure's entries out of `file`. Returns what it held, or null when there
 * was nothing to take out. */
function replaceEntries(file, edit) {
  for (let attempt = 0; attempt < WRITE_ATTEMPTS; attempt += 1) {
    const read = readEntries(file, edit);
    if (read === null) return null;
    const unchanged = () => fs.readFileSync(file).equals(read.bytes);
    if (writeWhole(file, read.next, read.mode, unchanged)) return { bytes: read.bytes, mode: read.mode };
  }
  throw new Error("it kept changing");
}

/** Writes a new file beside `file` and puts it in its place if `isCurrent`
 * still holds then. Returns whether it did. */
function writeWhole(file, content, mode, isCurrent) {
  const temporary = path.join(path.dirname(file), `.${path.basename(file)}.next-${process.pid}-${crypto.randomUUID()}`);
  try {
    const descriptor = fs.openSync(temporary, "wx", 0o600);
    try {
      fs.writeFileSync(descriptor, content);
      fs.fchmodSync(descriptor, mode);
      fs.fsyncSync(descriptor);
    } finally {
      fs.closeSync(descriptor);
    }
    if (!isCurrent()) return false;
    fs.renameSync(temporary, file);
    return true;
  } finally {
    fs.rmSync(temporary, { force: true });
  }
}

/** `content` as `change` leaves it, or `content` itself when it changed none. */
function editJson(content, change) {
  let settings;
  try {
    settings = JSON.parse(content);
  } catch {
    // Node's own message quotes the file, which can hold a person's secrets.
    throw new Error("it is not valid JSON");
  }
  if (!settings || typeof settings !== "object" || Array.isArray(settings)) throw new Error("it holds no settings");
  return change(settings) ? `${JSON.stringify(settings, null, 2)}\n` : content;
}
