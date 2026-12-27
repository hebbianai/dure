// Reads the records a local backend keeps in its store, without the backend:
// for `dure diagnostics` (#2891) and the account switch table (#2675).
// The store is usually the live one of a running backend, so it is opened
// read-only by URI (`mode=ro`) and never copied: the backend may write while
// this reads, which `immutable` would not allow for.
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

/** The URI that opens `file` read-only. */
export function storeUrl(file) {
  const url = pathToFileURL(resolve(file));
  url.searchParams.set("mode", "ro");
  return url;
}

/**
 * Node's own SQLite. The CLI also runs on Node versions without it, where
 * this fails, and on Node 22, which says on every load that it is
 * experimental: nothing a person who runs a `dure` command can act on.
 */
async function loadSqlite() {
  const { emitWarning } = process;
  process.emitWarning = (warning, ...rest) => {
    if (rest[0] !== "ExperimentalWarning") emitWarning.call(process, warning, ...rest);
  };
  try {
    return await import("node:sqlite");
  } finally {
    process.emitWarning = emitWarning;
  }
}

/**
 * `file` opened read-only: a write through it fails. A read that finds the
 * store busy waits up to `timeout` ms.
 */
export async function openStoreReadOnly(file, { timeout = 5_000 } = {}) {
  const { DatabaseSync } = await loadSqlite();
  return new DatabaseSync(storeUrl(file), { readOnly: true, timeout });
}

/** What `read` returns, with every query in it seeing one moment of a live store. */
export function inSnapshot(store, read) {
  store.exec("BEGIN");
  try {
    return read(store);
  } finally {
    store.exec("COMMIT");
  }
}

export function hasTable(store, name) {
  return store.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?").get(name) !== undefined;
}

/** Which login a profile names, for comparison only; never printed. */
function login(profile) {
  if (profile?.kind === "provider_default") return "provider default";
  if (profile?.kind === "credential_reference" && typeof profile.reference_id === "string") {
    return `account ${profile.reference_id}`;
  }
  return undefined;
}

/**
 * The record in one row of `agent_runtime_transitions`, or `null` when it
 * can't be read. `movesAccount` is whether it changes the agent's login: the
 * record names the logins on both sides, and another provider's login is
 * always another account.
 */
export function readTransitionRecord(row) {
  let record;
  try {
    record = JSON.parse(row.record_json);
  } catch {
    return null;
  }
  const intent = record?.intent;
  const from = login(intent?.source?.executionProfile);
  const to = login(intent?.targetExecutionProfile);
  if (!from || !to || typeof row.state !== "string") return null;
  return { record, intent, targetLogin: to, movesAccount: from !== to || intent.targetProviderId !== undefined };
}
