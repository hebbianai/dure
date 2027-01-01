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
import { acquireAccountOverlayLock, holdingClaudeFile, holdingClaudeSharedState } from "./account-overlay-lock.mjs";
import { CHECKPOINT_HOOK_COMMAND, HOOK_PROVIDERS } from "./checkpoint-hook.mjs";
import { CODEX_MARK, withoutCodexBlock } from "./codex-dure-server.mjs";
import { keepSettingsCopy, SETTINGS_COPY } from "./kept-settings-copy.mjs";
import {
  isLifecycleHook,
  LIFECYCLE_SCRIPT,
  MCP_NAME,
  MCP_SERVER_SCRIPT,
  relayEntryLayout,
  removeClaudeServer,
  removeHooks,
} from "./orchestration-integration-entries.mjs";
import { assertSafeTarget, closeMadeFolder, dureHomeOf, othersMayChange, RECEIPT, selectedProviders, targetFor } from "./orchestration-integration-target.mjs";

/** Between a payload's name and the process that set it aside to delete it. */
const SET_ASIDE = ".remove-";
/** The same for the payload an update moves away while it puts its own there. */
const REPLACED = ".previous-";
/** Between a file's name and the process that writes a new one beside it. */
const UNFINISHED = ".next-";
/** Between a file's name and the process that writes into the file itself, for
 * the folder with what the file held before. Never deleted by another process. */
const AS_IT_WAS = ".as-it-was-";
const PROCESS_AND_ID = /^(\d+)-[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
/** A provider that writes its settings while Dure does: read them again. */
const WRITE_ATTEMPTS = 3;
/** How many files an error names; a remote answer has room for about this. */
const NAMED_FILES = 3;

/**
 * Checks everything an uninstall of one provider changes and changes nothing:
 * throws when the payload isn't Dure's, or when a file that names the
 * integration can't be read or changed. Returns the removal.
 *
 * The person's own settings go first, together with the payload or not at all.
 * The accounts' copies follow, when no launch can copy the entries there again.
 */
function prepareIntegrationRemoval({ target, global, dureHome, timeoutMs }) {
  const payload = installedPayload(target, installRootPaths(target));
  // Also where its record says the install was, before the home was renamed.
  const installRoots = [...new Set([...installRootPaths(target), ...(payload ? [payload.receipt.installRoot] : [])])];
  // A folder of its own or a project has no copies, and its receipt, also one
  // that was set aside, is what says that Dure was installed there.
  const everywhere = global && !target.staged;
  const settings = () => (payload || everywhere ? settingsFiles(target, installRoots, payload, everywhere && dureHome) : []);
  assertChangeable(settings(), target, payload);

  const remove = (inPlace) => {
    const own = settings().filter(({ account }) => account === undefined);
    // Until all of it is out or put back: putting back writes the file too.
    holdingClaudes(own[0], timeoutMs, () => removeFromHome(target, payload, own, inPlace));
    // The accounts are listed only now: a launch that makes one from here on
    // reads a home without Dure's entries.
    const files = settings();
    removeFromCopies(dureHome, timeoutMs, files.filter(({ account }) => account !== undefined));
    for (const { file } of files) removeUnfinished(file);
  };
  return () => {
    keepingOthersAccess(settings(), (inPlace) => {
      const removing = () => remove(inPlace);
      if (everywhere && target.adapter.nativeConfig === "claude-json") holdingClaudeSharedState({ dureHome, timeoutMs }, removing);
      else removing();
    });
    for (const left of setAsidePayloads(target)) fs.rmSync(left, { recursive: true, force: true });
  };
}

/** Checks the uninstall of every provider in `options` and changes nothing:
 * throws when one can't be done whole. Returns the uninstall, which answers
 * with the targets it took Dure out of. */
export function prepareIntegrationUninstall(options) {
  const removals = selectedProviders(options.provider).map(([provider, adapter]) => {
    const target = targetFor({ ...options, provider, adapter });
    assertSafeTarget(target.installRoot, target.providerRoot, options.installRoot !== undefined);
    const remove = prepareIntegrationRemoval({
      target,
      global: Boolean(options.global),
      dureHome: dureHomeOf(options),
      timeoutMs: options.sharedStateLockTimeoutMs,
    });
    return { target, remove };
  });
  return () => {
    const failed = [];
    for (const { remove } of removals) {
      try {
        remove();
      } catch (error) {
        failed.push(error.message);
      }
    }
    if (failed.length > 0) throw new Error(failed.join(". "));
    return removals.map(({ target }) => target);
  };
}

/** The same for the SessionStart hook an older CLI's `dure hooks install`
 * registered in the person's own settings: checks each file that names it, and
 * returns what takes it out. */
export function prepareCheckpointHookRemoval({ homeDirectory }) {
  const files = HOOK_PROVIDERS.map(({ directory, file }) => path.join(homeDirectory, directory, file));
  const edit = (content) =>
    editJson(content, (settings) => removeHooks(settings, (command) => command === CHECKPOINT_HOOK_COMMAND));
  for (const file of files) {
    try {
      readEntries(file, edit);
    } catch (error) {
      throw new Error(`nothing was removed: Dure's hook can't be taken out of ${file} (${error.message})`);
    }
  }
  return () => keepingOthersAccess(files.map((file) => ({ file })), (inPlace) => {
    for (const file of files) {
      replaceEntries(file, edit, { place: inPlace.get(file) });
      removeUnfinished(file);
    }
  });
}

/** What each settings file of every provider, in the home and in the accounts of
 * `dureHome`, holds besides Dure's entries: a map from the file to a function
 * of its content. One that can't be read as settings is all the person's. */
export function settingsWithoutDure({ homeDirectory, dureHome }) {
  const files = selectedProviders().flatMap(([provider, adapter]) => {
    const target = targetFor({ provider, adapter, homeDirectory, global: true });
    return settingsFiles(target, installRootPaths(target), null, dureHome);
  });
  return new Map(files.map(({ file, edit }) => [file, (content) => {
    try {
      return edit(content);
    } catch {
      return content;
    }
  }]));
}

/** The provider's two settings files, of the person and of every account in
 * `dureHome`, each with what takes Dure's entries out of its content. */
function settingsFiles(target, installRoots, payload, dureHome) {
  const { provider, adapter } = target;
  const ownsServer = (entry) =>
    relayEntryLayout(entry)?.provider === provider ||
    installRoots.some((root) => entry?.args?.[0] === path.join(root, MCP_SERVER_SCRIPT));
  const ownsHook = (command) =>
    isLifecycleHook(command, installRoots) || (payload !== null && command === payload.receipt.lifecycleCommand);
  const withoutServer = target.staged
    ? () => "" // the whole file is Dure's
    : {
        "claude-json": (content) => editJson(content, (settings) => removeClaudeServer(settings, ownsServer)),
        "codex-toml": (content) => withoutCodexBlock(content, ownsServer),
      }[adapter.nativeConfig];
  const withoutHook = (content) => editJson(content, (settings) => removeHooks(settings, ownsHook));
  const config = path.resolve(target.nativeConfigPath);
  const claudeLocks = path.basename(config) === ".claude.json";
  const hooks = path.resolve(target.hookPath);
  return [
    { file: config, edit: withoutServer, claudeLocks, keepsCopy: !target.staged && adapter.nativeConfig === "codex-toml" },
    { file: hooks, edit: withoutHook },
    ...(dureHome ? accountFolders(dureHome, provider) : []).flatMap((account) => {
      const inAccount = (file) => path.join(dureHome, "accounts", account, path.basename(file));
      return [
        { account, file: inAccount(config), edit: withoutServer, claudeLocks },
        { account, file: inAccount(hooks), edit: withoutHook },
      ];
    }),
  ];
}

function assertChangeable(files, target, payload) {
  const refused = [];
  const check = (location, test) => {
    try {
      test();
    } catch (error) {
      refused.push(`${location} (${error.message})`);
    }
  };
  for (const { file, edit } of files) check(file, () => readEntries(file, edit));
  if (payload) {
    check(payload.root, () => assertWritable(path.dirname(payload.root)));
    const skill = installedSkill(target, payload);
    if (skill) check(skill.file, () => assertReplaceable(skill.file));
  }
  if (refused.length === 0) return;
  throw new Error(
    `nothing was removed: Dure's integration can't be taken out of ${listed(refused)}. Run the command again once it can`,
  );
}

/** Runs `work`, which takes Dure's entries out of the settings `entry`, while
 * Claude can't write them, if they are Claude's own file and hold any. */
function holdingClaudes(entry, timeoutMs, work) {
  if (!entry?.claudeLocks || readEntries(entry.file, entry.edit) === null) return work();
  return holdingClaudeFile({ file: entry.file, timeoutMs }, work);
}

function removeFromHome(target, payload, files, inPlace) {
  const undo = [];
  try {
    for (const { file, edit, keepsCopy } of files) {
      const place = inPlace.get(file);
      const change = replaceEntries(file, edit, { place, first: () => keepsCopy && keepSettingsCopy(file) });
      // A newer file than Dure's is the provider's, and stays.
      if (change) undo.push(() => writeWhole(file, change.before, change.mode, () => holds(file, change.after), place));
    }
    if (!payload) return;
    const skill = installedSkill(target, payload);
    if (skill) {
      fs.rmSync(skill.file, { force: true });
      undo.push(() => writeWhole(skill.file, skill.content, skill.mode, () => !fs.existsSync(skill.file)));
    }
    // While the receipt is in its place, an uninstall that is cut short starts
    // over; once it is set aside, only deleting it is left.
    if (!payload.isSetAside) setAside(payload.root);
  } catch (error) {
    for (const putBack of undo.reverse()) putBack();
    throw error;
  }
  try {
    fs.rmdirSync(target.skillRoot);
  } catch (error) {
    // Something of the person's is in it, or another uninstall was first.
    if (!["ENOTEMPTY", "EEXIST", "ENOENT", "ENOTDIR"].includes(error?.code)) throw error;
  }
}

function setAside(root) {
  try {
    fs.renameSync(root, `${root}${SET_ASIDE}${process.pid}-${crypto.randomUUID()}`);
  } catch (error) {
    // Another uninstall got there first.
    if (error?.code !== "ENOENT" || fs.existsSync(root)) throw error;
  }
}

function removeFromCopies(dureHome, timeoutMs, files) {
  const failed = [];
  for (const account of new Set(files.map((entry) => entry.account))) {
    const copies = files.filter((entry) => entry.account === account);
    let release;
    try {
      // Before its files are read: a launch that read the home while it still
      // had Dure's entries writes them here under this lock.
      release = acquireAccountOverlayLock({ dureHome, name: account, label: `account ${account}`, timeoutMs });
    } catch (error) {
      failed.push(...copies.map(({ file }) => `${file} (${error.message})`));
      continue;
    }
    try {
      for (const entry of copies) {
        const { file, edit } = entry;
        try {
          holdingClaudes(entry, timeoutMs, () => replaceEntries(file, edit));
        } catch (error) {
          failed.push(`${file} (${error.message})`);
        }
      }
    } finally {
      release();
    }
  }
  if (failed.length > 0) {
    throw new Error(`Dure's entries are still in ${listed(failed)}. Run the command again to finish`);
  }
}

/** The payload an install put there with its receipt, or the one an uninstall
 * set aside and was cut short before it deleted it. */
function installedPayload(target, installRoots) {
  const receiptAt = (root) => {
    const receipt = contentOf(path.join(root, RECEIPT));
    return receipt && JSON.parse(receipt.toString("utf8"));
  };
  const isOwned = (receipt, isPlace) =>
    receipt?.schemaVersion === 1 && receipt.provider === target.provider &&
    typeof receipt.installRoot === "string" && isPlace(receipt.installRoot);
  const root = ifThere(() => fs.realpathSync(target.installRoot));
  let receipt = null;
  try {
    receipt = root && receiptAt(root);
  } catch {
    throw new Error(
      `nothing was removed: Dure's record ${path.join(target.installRoot, RECEIPT)} is not valid JSON. ` +
        `Delete the folder ${target.installRoot}, then run the command again`,
    );
  }
  if (receipt) {
    // The home can have been renamed since, or a folder on the way become a
    // link: where the payload lies in it is what the record has to agree with.
    const place = path.relative(target.providerRoot, target.installRoot);
    if (isOwned(receipt, (was) => [root, ...installRoots].includes(was) || was.endsWith(path.sep + place))) return { root, receipt };
    throw new Error(`refusing to remove unowned integration root: ${target.installRoot}`);
  }
  for (const root of setAsidePayloads(target)) {
    try {
      const receipt = receiptAt(root);
      if (isOwned(receipt, (was) => installRoots.includes(was))) return { root, receipt, isSetAside: true };
    } catch {
      // Its deletion had begun: what it held of the settings was gone by then.
    }
  }
  return null;
}

function setAsidePayloads(target) {
  const folder = path.dirname(target.installRoot);
  const name = path.basename(target.installRoot);
  if (!fs.existsSync(folder)) return [];
  const isLeft = (entry) =>
    [SET_ASIDE, REPLACED].some((between) => {
      if (!entry.startsWith(name + between)) return false;
      const [, pid] = PROCESS_AND_ID.exec(entry.slice(name.length + between.length)) ?? [];
      // An update that still runs puts its own back if it fails.
      return pid !== undefined && (between === SET_ASIDE || !isRunning(Number(pid)));
    });
  return fs
    .readdirSync(folder, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && isLeft(entry.name))
    .map((entry) => path.join(folder, entry.name));
}

/** Deletes the new file a process was killed beside `file` before it could put
 * it in its place: it holds the person's settings. One whose process still runs
 * is being written. */
function removeUnfinished(file) {
  const folder = path.dirname(file);
  if (!fs.existsSync(folder)) return;
  for (const name of fs.readdirSync(folder)) {
    const [written, id = ""] = name.split(UNFINISHED);
    const [, pid] = PROCESS_AND_ID.exec(id) ?? [];
    const own = `.${path.basename(file)}`;
    if (pid === undefined || (written !== own && !written.startsWith(`${own}${SETTINGS_COPY}`)) || isRunning(Number(pid))) continue;
    fs.rmSync(path.join(folder, name), { force: true });
  }
}

function isRunning(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error?.code !== "ESRCH";
  }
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

/** The skill file an install wrote, or null when it isn't there as it was. */
function installedSkill(target, payload) {
  const file = path.join(target.skillRoot, "SKILL.md");
  const content = contentOf(path.join(payload.root, "SKILL.md"));
  if (!content || !fs.lstatSync(target.skillRoot, { throwIfNoEntry: false })?.isDirectory()) return null;
  const found = fs.lstatSync(file, { throwIfNoEntry: false });
  return found?.isFile() && holds(file, content) ? { file, content, mode: found.mode & 0o7777 } : null;
}

/** What `look` finds, or null when there is nothing: another uninstall can take
 * a file away between any two looks at it. */
function ifThere(look) {
  try {
    return look();
  } catch (error) {
    if (error?.code === "ENOENT" || error?.code === "ENOTDIR") return null;
    throw error;
  }
}

const contentOf = (file) => ifThere(() => fs.readFileSync(file));

/** What `file` holds, and holds without Dure's entries, or null when there are
 * none. One that doesn't name the integration is the person's alone, whatever
 * else is wrong with it. */
function readEntries(file, edit) {
  const found = fs.statSync(file, { throwIfNoEntry: false });
  if (!found?.isFile()) return null;
  const before = contentOf(file);
  if (!before || ![MCP_NAME, LIFECYCLE_SCRIPT, CODEX_MARK, CHECKPOINT_HOOK_COMMAND].some((name) => before.includes(name))) return null;
  const content = before.toString("utf8");
  if (!Buffer.from(content).equals(before)) throw new Error("it is not UTF-8 text");
  const next = edit(content);
  if (next === content) return null;
  if (fs.lstatSync(file, { throwIfNoEntry: false })?.isSymbolicLink()) {
    // The file behind it can be anywhere, such as in a dotfiles repository.
    throw new Error(
      `it is a link to ${ifThere(() => fs.realpathSync(file)) ?? fs.readlinkSync(file)}. ` +
        "Take Dure's entries out of that file yourself, or replace the link with the file",
    );
  }
  if (process.getuid && found.uid !== process.getuid()) throw new Error("it belongs to another user");
  assertReplaceable(file);
  return { before, after: Buffer.from(next), mode: found.mode & 0o7777 };
}

const holds = (file, bytes) => contentOf(file)?.equals(bytes) === true;
const assertWritable = (folder) => fs.accessSync(folder, fs.constants.W_OK | fs.constants.X_OK);

function assertReplaceable(file) {
  ifThere(() => assertWritable(path.dirname(file)));
  try {
    ifThere(() => fs.closeSync(fs.openSync(file, "r+")));
  } catch (error) {
    // A read-only file can be replaced; one the system locks can't.
    if (error?.code === "EPERM") throw new Error("it is locked");
    if (error?.code !== "EACCES") throw error;
  }
}

/** Takes Dure's entries out of `file` after `first`. Returns the change, or null
 * when there was nothing to take out. */
function replaceEntries(file, edit, { first = () => {}, place } = {}) {
  for (let attempt = 0; attempt < WRITE_ATTEMPTS; attempt += 1) {
    const change = readEntries(file, edit);
    if (change === null) return null;
    first();
    if (writeWhole(file, change.after, change.mode, () => holds(file, change.before), place)) return change;
  }
  throw new Error("it kept changing");
}

/**
 * Runs `work` with the settings in `files` that other accounts of a Windows
 * computer may change. They are written where they are: a new file would hide
 * that from the next install. Each comes with an empty folder beside it that
 * only this account can open. Windows is asked here, before `work` takes a lock.
 */
function keepingOthersAccess(files, work) {
  const inPlace = new Map();
  try {
    for (const { file } of files) {
      if (!othersMayChange(file)) continue;
      const folder = `${file}${AS_IT_WAS}${process.pid}-${crypto.randomUUID()}`;
      fs.mkdirSync(folder);
      inPlace.set(file, { folder, copy: path.join(folder, path.basename(file)), hasCopy: false, isWhole: true });
      closeMadeFolder(folder, file);
    }
    return work(inPlace);
  } finally {
    for (const { folder, isWhole } of inPlace.values()) {
      if (isWhole) fs.rmSync(folder, { recursive: true, force: true });
    }
  }
}

/** Writes `file` if `isCurrent` still holds then, and returns whether it did:
 * into the file itself with a `place` of `keepingOthersAccess`, else as a new
 * file beside it that takes its place. */
function writeWhole(file, content, mode, isCurrent, place) {
  if (place) return writeInto(file, content, isCurrent, place);
  const temporary = path.join(
    path.dirname(file),
    `.${path.basename(file)}${UNFINISHED}${process.pid}-${crypto.randomUUID()}`,
  );
  try {
    writeThrough(temporary, "wx", content, mode);
    if (!isCurrent()) return false;
    fs.renameSync(temporary, file);
    return true;
  } finally {
    fs.rmSync(temporary, { force: true });
  }
}

/** Writes over what `file` holds. The copy keeps what it held before Dure's
 * first write, and stays if neither that nor `content` can be written whole. */
function writeInto(file, content, isCurrent, place) {
  if (!isCurrent()) return false;
  const before = fs.readFileSync(file);
  if (!place.hasCopy) {
    writeThrough(place.copy, "wx", before, 0o600);
    place.hasCopy = true;
  }
  place.isWhole = false;
  try {
    writeThrough(file, "r+", content);
  } catch (error) {
    try {
      if (!holds(file, before)) writeThrough(file, "r+", before);
    } catch {
      throw new Error(`${file} couldn't be written (${error.message}) and may be damaged. What it held before is in ${place.copy}`);
    }
    place.isWhole = true;
    throw new Error(`${file} couldn't be written (${error.message}). It holds what it held before`);
  }
  place.isWhole = true;
  return true;
}

/** Writes `content` from the start of `file` and waits until it is on the disk. */
function writeThrough(file, flags, content, mode) {
  const descriptor = fs.openSync(file, flags, 0o600);
  try {
    fs.writeFileSync(descriptor, content);
    // Only now: a file that is emptied first has nothing left if this stops.
    fs.ftruncateSync(descriptor, content.length);
    if (mode !== undefined) fs.fchmodSync(descriptor, mode);
    fs.fsyncSync(descriptor);
  } finally {
    fs.closeSync(descriptor);
  }
}

const listed = (files) =>
  files.length <= NAMED_FILES
    ? files.join(", ")
    : `${files.slice(0, NAMED_FILES).join(", ")} and ${files.length - NAMED_FILES} more`;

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
