// Each account Dure keeps has its own copy of its provider's settings in
// `<DURE_HOME>/accounts/<provider>-<name>`. The app and the backend make it
// from the person's own settings when they start an agent there, so it holds
// Dure's entries too, and nothing takes them out once no agent starts any more.
// `dure integration uninstall` therefore takes them out of every copy.
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { acquireAccountOverlayLock } from "./account-overlay-lock.mjs";
import {
  isLifecycleHook,
  LIFECYCLE_SCRIPT,
  MCP_NAME,
  MCP_SERVER_SCRIPT,
  relayEntryLayout,
  removeClaudeServer,
  removeCodexServer,
  removeHooks,
} from "./orchestration-integration-entries.mjs";

/** A provider that writes its settings while Dure does: read them again. */
const WRITE_ATTEMPTS = 3;

/**
 * Finds Dure's entries for one provider in every account's copy and changes
 * nothing. `homeKeepsServer()` says whether the person's own settings still hold
 * a server by Dure's name after the uninstall: a copy follows those. Throws when
 * a file that names Dure's integration can't be read or changed. Returns the
 * files to change and `remove`, which changes them and can run again.
 */
export function findAccountCopies({ target, dureHome, installRoots, homeKeepsServer, timeoutMs }) {
  const { provider, adapter } = target;
  const ownsServer = (entry) =>
    relayEntryLayout(entry)?.provider === provider ||
    installRoots.some((root) => entry?.args?.[0] === path.join(root, MCP_SERVER_SCRIPT));
  const withoutServer = {
    "claude-json": (content) => editJson(content, (settings) => removeClaudeServer(settings, ownsServer)),
    "codex-toml": (content) => removeCodexServer(content, ownsServer),
  }[adapter.nativeConfig];
  const withoutHook = (content) =>
    editJson(content, (settings) => removeHooks(settings, (command) => isLifecycleHook(command, installRoots)));
  const edits = new Map([
    [path.basename(target.nativeConfigPath), (content) => (homeKeepsServer() ? content : withoutServer(content))],
    [path.basename(target.hookPath), withoutHook],
  ]);

  const copies = [];
  const refused = [];
  for (const account of accountFolders(dureHome, provider)) {
    for (const [name, edit] of edits) {
      const file = path.join(dureHome, "accounts", account, name);
      try {
        if (readCopy(file, edit) !== null) copies.push({ account, file, edit });
      } catch (error) {
        refused.push(`${file} (${error.message})`);
      }
    }
  }
  if (refused.length > 0) {
    throw new Error(
      `nothing was removed: Dure's entries can't be taken out of ${refused.join(", ")}. ` +
        "Repair the file, then run the command again",
    );
  }
  return {
    files: copies.map(({ file }) => file),
    remove() {
      const failed = [];
      for (const { account, file, edit } of copies) {
        try {
          const release = acquireAccountOverlayLock({ dureHome, name: account, label: `account ${account}`, timeoutMs });
          try {
            replaceCopy(file, edit);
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
    },
  };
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

/** What `file` holds and holds without Dure's entries, or null when there are
 * none. One that doesn't name the integration is the person's alone, whatever
 * else is wrong with it. */
function readCopy(file, edit) {
  const found = fs.statSync(file, { throwIfNoEntry: false });
  if (!found?.isFile()) return null;
  const bytes = fs.readFileSync(file);
  if (!bytes.includes(MCP_NAME) && !bytes.includes(LIFECYCLE_SCRIPT)) return null;
  const content = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  const next = edit(content);
  if (next === content) return null;
  if (fs.lstatSync(file).isSymbolicLink()) throw new Error("it is a link");
  if (found.uid !== process.getuid()) throw new Error("it belongs to another user");
  fs.accessSync(path.dirname(file), fs.constants.W_OK | fs.constants.X_OK);
  return { bytes, next, mode: found.mode & 0o7777 };
}

function replaceCopy(file, edit) {
  for (let attempt = 0; attempt < WRITE_ATTEMPTS; attempt += 1) {
    const copy = readCopy(file, edit);
    if (copy === null) return;
    const temporary = path.join(path.dirname(file), `.${path.basename(file)}.next-${process.pid}-${crypto.randomUUID()}`);
    try {
      const descriptor = fs.openSync(temporary, "wx", 0o600);
      try {
        fs.writeFileSync(descriptor, copy.next);
        fs.fchmodSync(descriptor, copy.mode);
        fs.fsyncSync(descriptor);
      } finally {
        fs.closeSync(descriptor);
      }
      if (fs.readFileSync(file).equals(copy.bytes)) {
        fs.renameSync(temporary, file);
        return;
      }
    } finally {
      fs.rmSync(temporary, { force: true });
    }
  }
  throw new Error("it kept changing");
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
