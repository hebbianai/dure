import fs from "node:fs";
import { join } from "node:path";

const host = /^(?:127\.0\.0\.1|localhost|\[::1\])$/iu;
const originUrl = /^https?:\/\/(127\.0\.0\.1|localhost|\[::1\])(?::(\d{1,5}))?\/?$/iu;
const databaseName = /^https?_(127\.0\.0\.1|localhost|\[::1\]|\[%3a%3a1\]|%5b%3a%3a1%5d)_(\d{1,5})(?:\.localstorage(?:-wal|-shm|-journal)?)?$/i;

function loopbackDatabase(name) {
  const match = databaseName.exec(name);
  return !!match && Number(match[2]) <= 65535;
}

// WebCorePersistentCoders writes a ClientOrigin as two SecurityOriginData
// values. Accept only the known ASCII encoding, including both optional ports.
// A string search could miss a different client embedded by a local top frame.
export function binaryLoopbackPair(bytes) {
  let offset = 0;
  function string() {
    if (offset + 5 > bytes.length) return null;
    const length = bytes.readUInt32LE(offset);
    offset += 4;
    if (bytes[offset++] !== 1 || length > 9 || offset + length > bytes.length) return null;
    const value = bytes.toString("latin1", offset, offset + length);
    offset += length;
    return value;
  }
  for (let index = 0; index < 2; index++) {
    if (!["http", "https"].includes(string()) || !host.test(string())) return false;
    if (offset >= bytes.length) return false;
    const hasPort = bytes[offset++];
    if (hasPort === 1) {
      if (offset + 2 > bytes.length) return false;
      offset += 2;
    } else if (hasPort !== 0) return false;
  }
  return offset === bytes.length;
}

function loopbackFile(path) {
  const descriptor = fs.openSync(path, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
  try {
    const stat = fs.fstatSync(descriptor);
    if (!stat.isFile() || !stat.size || stat.size > 4096) return false;
    const bytes = fs.readFileSync(descriptor);
    if (bytes.includes(0)) return binaryLoopbackPair(bytes);
    return bytes.toString("latin1").replace(/\r?\n$/u, "").split(/\r?\n/u).every((line) => {
      const match = originUrl.exec(line);
      return !!match && Number(match[2] ?? 0) <= 65535;
    });
  } finally {
    fs.closeSync(descriptor);
  }
}

const originContainers = new Set(["Origins", "Default", "OriginStorageManager", "CacheStorage"]);

// Inspect every origin, including partitioned subdirectories, and measure the
// newest write time across the tree. Unknown or incomplete origin records veto
// the whole store even after a positive match.
export function inspectWebKitTree(root, legacy) {
  const rootStat = fs.lstatSync(root);
  const device = rootStat.dev;
  let newestFileMs = -Infinity;
  let newestDirMs = rootStat.mtimeMs;
  function visit(directory, container, covered = false) {
    let origins = 0;
    const entries = fs.readdirSync(directory);
    const insideOrigin = covered || entries.includes("origin");
    const hashed = originContainers.has(container) && !insideOrigin;
    const database = container === "LocalStorage" || container === "IndexedDB";
    for (const name of entries) {
      const path = join(directory, name);
      const stat = fs.lstatSync(path);
      if (stat.dev !== device || (!stat.isDirectory() && !stat.isFile())) {
        throw new Error("unsafe WebKit entry");
      }
      if (name === ".DS_Store" && stat.isFile()) continue;
      if (stat.isFile() && stat.mtimeMs > newestFileMs) newestFileMs = stat.mtimeMs;
      if (stat.isDirectory() && stat.mtimeMs > newestDirMs) newestDirMs = stat.mtimeMs;
      if (!legacy) {
        if (stat.isDirectory()) visit(path);
        continue;
      }
      if (name === "origin") {
        if (!stat.isFile() || !loopbackFile(path)) throw new Error("unproven origin");
        origins++;
        continue;
      }
      if (database && stat.isDirectory() && /^v[01]$/u.test(name)) {
        origins += visit(path, container, covered);
        continue;
      }
      const knownDatabase = loopbackDatabase(name);
      if (knownDatabase) {
        if (database) origins++;
      } else if (
        (database && !covered) ||
        (/^origin/iu.test(name) && !(stat.isDirectory() && originContainers.has(name))) ||
        /^(?:https?_|[a-z][a-z0-9+.-]*_.*_\d+)|\.localstorage/iu.test(name)
      ) {
        throw new Error("unproven database origin");
      }
      if (hashed && stat.isFile() && name !== "salt") throw new Error("unknown origin data");
      if (stat.isDirectory()) {
        const inherited = !originContainers.has(name) && (insideOrigin || knownDatabase);
        const children = visit(path, hashed ? container : name, inherited);
        if (hashed && !children) throw new Error("missing origin");
        origins += children;
      }
    }
    return origins;
  }
  const origins = visit(root);
  return { origins, newestWriteMs: Number.isFinite(newestFileMs) ? newestFileMs : newestDirMs };
}
