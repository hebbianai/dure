// The locks Dure takes before it writes into an account's own copy of a
// provider's settings (lock_profile in crates/dure-app/provider-profile): one
// for each account folder, and one for the Claude state every account shares.
// Whoever rewrites such a file takes the same lock, so that neither writer
// puts back a copy it read before the other one wrote.
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "./program-launch.mjs";

const CLAUDE_SHARED_STATE = "claude-shared-state-v1";
const LOCK_TIMEOUT_MS = 15_000;
const DARWIN_O_EXLOCK = 0x20;
const LOCK_POLL = new Int32Array(new SharedArrayBuffer(4));

/** Takes the lock `name` and returns its release. `label` is what the error
 * calls it when another writer keeps it. */
export function acquireAccountOverlayLock({ dureHome, name, label, timeoutMs = LOCK_TIMEOUT_MS }) {
  // The sync runs on macOS and Linux, and only for an account root the app
  // created. Without one there is no sync to serialize with.
  if (process.platform !== "darwin" && process.platform !== "linux") return () => {};
  const accounts = path.join(dureHome, "accounts");
  if (!fs.lstatSync(accounts, { throwIfNoEntry: false })?.isDirectory()) return () => {};
  const lockDirectory = path.join(accounts, ".overlay-locks");
  const lockPath = path.join(lockDirectory, `${name}.lock`);
  try {
    fs.mkdirSync(lockDirectory, { mode: 0o700 });
  } catch (error) {
    if (error?.code !== "EEXIST") throw error;
  }
  const directory = fs.lstatSync(lockDirectory);
  if (!directory.isDirectory() || directory.uid !== process.getuid()) {
    throw new Error(`refusing untrusted ${label} lock directory: ${lockDirectory}`);
  }
  return holdFileLock(lockPath, { label, timeoutMs, busy: `${label} is busy; try again: ${lockPath}` }) ?? (() => {});
}

/** Holds the flock(2) lock on `lockPath`, alone, and returns what gives it
 * back. Throws with the words of `busy` after `timeoutMs`. Null without
 * flock(1), which a Linux account may not have: then nothing is locked. */
export function holdFileLock(lockPath, { label, timeoutMs, busy }) {
  const flags = fs.constants.O_RDWR | fs.constants.O_CREAT | fs.constants.O_NOFOLLOW;
  if (process.platform === "darwin") {
    // O_EXLOCK takes the same flock(2) lock the sync holds.
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      try {
        const descriptor = fs.openSync(lockPath, flags | DARWIN_O_EXLOCK | fs.constants.O_NONBLOCK, 0o600);
        return () => fs.closeSync(descriptor);
      } catch (error) {
        if (error?.code !== "EAGAIN" && error?.code !== "EWOULDBLOCK") throw error;
      }
      if (Date.now() >= deadline) throw new Error(busy);
      Atomics.wait(LOCK_POLL, 0, 0, 25);
    }
  }
  const descriptor = fs.openSync(lockPath, flags, 0o600);
  // flock(2) locks belong to the open file description, so the lock flock(1)
  // takes on the inherited descriptor stays held until this process closes it.
  const locked = spawnSync("flock", ["-x", "-w", String(timeoutMs / 1000), "3"], {
    stdio: ["ignore", "ignore", "pipe", descriptor],
    encoding: "utf8",
  });
  if (locked.status === 0) return () => fs.closeSync(descriptor);
  fs.closeSync(descriptor);
  if (locked.error?.code === "ENOENT") return null;
  if (locked.status === 1) throw new Error(busy);
  throw new Error(`could not lock ${label}: ${locked.error?.message ?? locked.stderr.trim()}`);
}

/** Runs `work` while the desktop app's Claude shared-state sync can't. The sync
 * keeps the same servers in every account and in the person's own
 * `~/.claude.json`, and replace-writes those files under this lock. A reading, a
 * writing and any rollback of them belong in one `work`: what a sync wrote
 * before it is kept, and no sync reads a change that is half done. */
export function holdingClaudeSharedState({ dureHome, timeoutMs }, work) {
  const release = acquireAccountOverlayLock({ dureHome, name: CLAUDE_SHARED_STATE, label: "Claude shared state", timeoutMs });
  try {
    return work();
  } finally {
    release();
  }
}
