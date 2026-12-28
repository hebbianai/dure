import { createHash } from "node:crypto";
import fs from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, resolve, sep } from "node:path";

const repository = resolve(import.meta.dirname, "../../..");
const limit = 1024;
const marker = /^([0-9a-f]{32})\.store$/u;
const recordFormat = /^dure-qa-webkit\/v1 (app|fixture) ([1-9]\d{0,9})\n$/u;

export function webKitRoots({
  library = process.env.DURE_QA_WEBKIT_LIBRARY ?? join(homedir(), "Library"),
  registry = process.env.DURE_QA_WEBKIT_REGISTRY ?? join(library, "Application Support", "Dure QA", "WebKit"),
} = {}) {
  for (const path of [library, registry]) {
    if (!isAbsolute(path) || path !== resolve(path) || path === dirname(path) ||
        path === repository || path.startsWith(repository + sep)) {
      throw new Error("Expected an absolute WebKit root outside the repository");
    }
  }
  return { library, registry };
}

// Check each boundary before descending or creating a missing component.
// In particular, realpath alone would follow a redirected Library or registry.
export function directDirectory(path, create = false) {
  if (path === dirname(path)) return true;
  if (!directDirectory(dirname(path), create)) return false;
  let stat = fs.lstatSync(path, { throwIfNoEntry: false });
  if (!stat && create) {
    try {
      fs.mkdirSync(path, { mode: 0o700 });
    } catch (error) {
      if (error.code !== "EEXIST") throw error;
    }
    stat = fs.lstatSync(path);
  }
  if (!stat) return false;
  if (!stat.isDirectory()) throw new Error("Unsafe WebKit directory boundary");
  return true;
}

function privateEntry(stat) {
  return stat.uid === process.getuid() && (stat.mode & 0o077) === 0;
}

function registryExists(root, create = false) {
  if (!directDirectory(root, create)) return false;
  if (!privateEntry(fs.lstatSync(root))) throw new Error("Expected a private QA registry");
  return true;
}

export function registeredStores(root) {
  const stores = new Map();
  if (!registryExists(root)) return stores;
  for (const name of fs.readdirSync(root)) {
    const match = marker.exec(name);
    if (!match) continue;
    const path = join(root, name);
    const stat = fs.lstatSync(path, { throwIfNoEntry: false });
    // A malformed marker is never a reason to fall back to legacy inference.
    stores.set(match[1], null);
    if (!stat?.isFile() || !privateEntry(stat) || stat.nlink !== 1 || stat.size > 64) continue;
    const contents = fs.readFileSync(path, {
      encoding: "utf8", flag: fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW,
    });
    const record = recordFormat.exec(contents);
    if (record) {
      stores.set(match[1], { kind: record[1], pid: Number(record[2]), path, time: stat.mtimeMs });
    }
  }
  return stores;
}

export function storageSmokeIdentifiers(stateRoot, identifier) {
  const invert = (hex) => Buffer.from(hex, "hex").map((byte) => byte ^ 0xff).toString("hex");
  const restart = createHash("sha256").update(stateRoot + ":process").digest("hex").slice(0, 32);
  return { isolated: invert(identifier), restart, isolatedRestart: invert(restart) };
}

export function runStores(identifier, environment = process.env) {
  if (typeof identifier !== "string" || !/^[0-9a-f]{32}$/u.test(identifier)) {
    throw new Error("Expected exactly 32 lowercase hexadecimal characters");
  }
  const stores = new Map([[identifier, "app"]]);
  if (environment.DURE_QA_WEBVIEW_STORAGE_PROOF) {
    const { isolated, restart, isolatedRestart } =
      storageSmokeIdentifiers(environment.DURE_QA_STATE_ROOT, identifier);
    stores.set(isolated, "app");
    stores.set(restart, "fixture");
    stores.set(isolatedRestart, "fixture");
  }
  return stores;
}

// Exclusive markers let concurrent runners record ownership without losing
// one another's updates. Only the runner writes or prunes history.
export function recordStores(root, stores) {
  registryExists(root, true);
  for (const [id, kind] of stores) {
    if (!marker.test(id + ".store")) throw new Error("Invalid WebKit identifier");
    fs.writeFileSync(join(root, id + ".store"), `dure-qa-webkit/v1 ${kind} ${process.ppid}\n`, {
      mode: 0o600, flag: "wx",
    });
  }
  if (fs.readdirSync(root).length <= limit) return;
  const older = [...registeredStores(root)]
    .filter(([id, entry]) => entry && !stores.has(id))
    .map(([, entry]) => entry)
    .sort((a, b) => a.time - b.time);
  for (const { path } of older.slice(0, stores.size - limit)) fs.rmSync(path, { force: true });
}
