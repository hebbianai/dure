import { spawnSync } from "node:child_process";
import fs from "node:fs";
import { join, relative } from "node:path";
import {
  directoryGeneration, directoryGenerationAuthority, directoryIdentity,
} from "../../lib/atomic-directory-move.mjs";
import { resolveLsofExecutable } from "../../lib/unix-process-tools.mjs";
import { inspectWebKitTree } from "./webkit-origins.mjs";
import {
  directDirectory, recordStores, registeredStores, runStores, webKitRoots,
} from "./webkit-store-registry.mjs";

// The unbundled app and the storage smoke's native example. Installed and
// app:dev bundle identifiers are deliberately outside these namespaces.
const apps = new Map([
  ["dure", "app"],
  ["webview_storage_qa", "fixture"],
  ["dev.dure.webview-storage-qa", "fixture"],
]);
const uuid = /^(?:[a-f0-9]{32}|[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12})$/iu;

function discover(library, scope) {
  const groups = new Map();
  for (const [app, kind] of apps) {
    if (scope && ![...scope.values()].includes(kind)) continue;
    const data = join(library, "WebKit", app, "WebsiteDataStore");
    const cache = join(library, "Caches", app);
    for (const parent of [
      data,
      join(cache, "WebsiteDataStore"),
      join(cache, "WebKit"),
      join(cache, "WebKitCache"),
      join(cache, "WebKit/WebsiteDataStore"),
      join(cache, "WebKit/NetworkCache"),
      join(cache, "WebKit/CacheStorage"),
      join(cache, "WebKit/Storage"),
      join(cache, "WebKit/WebKitCache"),
    ]) {
      if (!directDirectory(parent)) continue;
      for (const name of fs.readdirSync(parent)) {
        if (!uuid.test(name)) continue;
        const id = name.replaceAll("-", "").toLowerCase();
        if (scope && scope.get(id) !== kind) continue;
        const key = app + "/" + id;
        if (!groups.has(key)) groups.set(key, { id, kind, targets: [] });
        groups.get(key).targets.push({ path: join(parent, name), data: parent === data });
      }
    }
  }
  return groups.values();
}

function ownerGone(pid) {
  try {
    process.kill(pid, 0);
    return false;
  } catch (error) {
    return error.code === "ESRCH";
  }
}

export function confirmedClosed(path, executable = resolveLsofExecutable()) {
  if (!executable) return false;
  // +D can return 1 for unmatched children. Require a positive control:
  // exactly our directory handle, no other files, processes or diagnostics.
  const fd = fs.openSync(path, fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW);
  try {
    const result = spawnSync(executable, ["-nP", "-Fpn", "+D", path], {
      encoding: "utf8", timeout: 10_000,
    });
    return !result.error && !result.signal && [0, 1].includes(result.status) &&
      result.stderr === "" && result.stdout === `p${process.pid}\nn${path}\n`;
  } finally {
    fs.closeSync(fd);
  }
}

function check(targets, legacy, isClosed) {
  for (const { path, data } of targets) {
    if (!directDirectory(path)) throw new Error("missing directory");
    const origins = inspectWebKitTree(path, legacy);
    if (legacy && data && !origins) throw new Error("no proven origins");
    if (isClosed(path) !== true) throw new Error("open or unverified");
  }
}

function removeGroup(library, targets, legacy, isClosed) {
  const rootGeneration = directoryIdentity(library);
  const claims = [];
  try {
    for (const target of targets) {
      claims.push(directoryGenerationAuthority.claim({
        root: library, rootGeneration, path: target.path, generation: target.generation,
      }));
    }
    // Recheck after the generation-checked move closes the original names.
    // An open cache protects the data as well, and vice versa.
    check(claims.map(({ quarantine }, i) => ({ path: quarantine, data: targets[i].data })), legacy, isClosed);
  } catch (error) {
    for (const claim of claims.reverse()) directoryGenerationAuthority.restore(claim);
    throw error;
  }
  for (const claim of claims) directoryGenerationAuthority.remove(claim);
}

export function cleanupStores(roots, {
  apply = false, scope, isClosed = confirmedClosed,
} = {}) {
  const { library, registry } = webKitRoots(roots);
  const groups = discover(library, scope);
  const recorded = registeredStores(registry);
  const report = [];
  for (const { id, kind, targets } of groups) {
    const record = recorded.get(id);
    const legacy = !recorded.has(id);
    const paths = targets.map(({ path }) => relative(library, path));
    const stores = targets.filter(({ data }) => data);
    if (scope && (record?.pid !== process.ppid || record.kind !== kind)) {
      throw new Error("Missing runner ownership");
    }
    const ambiguous = stores.length > 1 || (legacy && !stores.length);
    if (ambiguous || (!legacy && record?.kind !== kind)) {
      report.push({ action: "kept", paths, reason: "unproven ownership" });
      continue;
    }
    if (!scope && record && !ownerGone(record.pid)) {
      report.push({ action: "kept", paths, reason: "runner may still be active" });
      continue;
    }
    try {
      for (const target of targets) target.generation = directoryGeneration(target.path);
      check(targets, legacy, isClosed);
    } catch {
      report.push({ action: "kept", paths, reason: "unsafe, open or unverified" });
      continue;
    }
    if (apply) removeGroup(library, targets, legacy, isClosed);
    report.push({ action: apply ? "removed" : "would remove", paths });
  }
  return report;
}

if (import.meta.main) {
  try {
    const [command, identifier] = process.argv.slice(2);
    const scope = runStores(identifier);
    const roots = webKitRoots();
    if (command === "record") {
      if (!discover(roots.library, scope).next().done) {
        throw new Error("Refusing an existing WebKit store");
      }
      recordStores(roots.registry, scope);
    } else if (command === "retire") {
      const report = cleanupStores(roots, { scope, apply: true });
      if (report.some(({ action }) => action === "kept")) {
        console.error("QA WebKit store preserved. Review with pnpm qa:webkit:gc.");
      }
    } else {
      throw new Error("Unknown WebKit runner operation");
    }
  } catch {
    console.error("QA WebKit store operation failed. Check the Library and private registry.");
    process.exitCode = 1;
  }
}
