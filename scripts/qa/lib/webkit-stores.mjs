import fs from "node:fs";
import { basename, dirname, join, relative } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import {
  directoryGeneration, directoryGenerationAuthority, directoryIdentity,
} from "../../lib/atomic-directory-move.mjs";
import { openFileSnapshot } from "./webkit-open-files.mjs";
import { inspectWebKitTree } from "./webkit-origins.mjs";
import {
  directDirectory, ownerGone, recordStores, registeredStores, runStores, webKitRoots,
} from "./webkit-store-registry.mjs";

// The unbundled app and the storage smoke's native example. Installed and
// app:dev bundle identifiers are deliberately outside these namespaces.
const apps = new Map([
  ["dure", "app"],
  ["webview_storage_qa", "fixture"],
  ["dev.dure.webview-storage-qa", "fixture"],
]);
const uuid = /^(?:[a-f0-9]{32}|[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12})$/iu;
const legacyQuietMs = 7 * 24 * 60 * 60 * 1000;

function discover(library, scope, recovered = []) {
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
      // A claim proves an isolated generation, never QA ownership. Require
      // the same original parent, UUID and evidence as an ordinary store.
      function add(name, claim) {
        if (!uuid.test(name)) return;
        const id = name.replaceAll("-", "").toLowerCase();
        if (scope && scope.get(id) !== kind) return;
        const key = app + "/" + id;
        if (!groups.has(key)) groups.set(key, { id, kind, targets: [] });
        groups.get(key).targets.push({ path: join(parent, name), data: parent === data, claim });
      }
      for (const name of fs.readdirSync(parent)) add(name);
      for (const claim of recovered) {
        if (dirname(claim.path) === parent) add(basename(claim.path), claim);
      }
    }
  }
  return groups.values();
}

function storagePath(target) {
  return target.claim?.quarantine ?? target.path;
}

function checkTrees(group, now) {
  let newestWriteMs = -Infinity;
  for (const target of group.targets) {
    const path = storagePath(target);
    if (!directDirectory(path)) throw new Error("missing directory");
    const { origins, newestWriteMs: written } = inspectWebKitTree(path, group.legacy);
    if (group.legacy && target.data && !origins) throw new Error("no proven origins");
    if (written > newestWriteMs) newestWriteMs = written;
  }
  if (group.legacy && (!Number.isFinite(newestWriteMs) || now - newestWriteMs < legacyQuietMs)) {
    const error = new Error("written recently");
    error.reason = "written recently";
    throw error;
  }
}

function plan(group, record, scope, now) {
  const { targets, kind, outcome } = group;
  group.legacy = record === undefined;
  if (scope && (record?.pid !== process.ppid || record.kind !== kind)) {
    return outcome("failed", "missing runner ownership");
  }
  const stores = targets.filter(({ data }) => data);
  const duplicate = new Set(targets.map(({ path }) => path)).size !== targets.length;
  if (duplicate || stores.length > 1 || (group.legacy ? !stores.length : record?.kind !== kind)) {
    return outcome("kept", "unproven ownership or conflicting directory");
  }
  if (!scope && record && !ownerGone(record.pid)) {
    return outcome("kept", "runner may still be active");
  }
  try {
    for (const target of targets) target.generation = directoryGeneration(storagePath(target));
    checkTrees(group, now);
  } catch (error) {
    return outcome("kept", error?.reason ?? "unsafe directory or unverified origins");
  }
  return true;
}

function rollback(group, authority, reason) {
  let restored = true;
  for (const claim of group.newClaims.reverse()) {
    try {
      if (!authority.restore(claim)) restored = false;
    } catch {
      restored = false;
    }
  }
  group.outcome("failed", restored ? reason : "restore incomplete, retry qa:webkit:gc --apply");
}

function applyBatch(batch, { library, rootGeneration, authority, isClosed, clock }) {
  const claimed = [];
  for (const group of batch) {
    group.newClaims = [];
    try {
      for (const target of group.targets) {
        if (target.claim) continue;
        target.claim = authority.claim({
          root: library, rootGeneration, path: target.path, generation: target.generation,
        });
        group.newClaims.push(target.claim);
      }
      claimed.push(group);
    } catch (error) {
      rollback(group, authority, error?.reason ?? "directory changed or claim failed");
    }
  }
  if (!claimed.length) return;
  const closed = isClosed ?? openFileSnapshot(claimed.flatMap(({ targets }) => targets.map(storagePath)));
  for (const group of claimed) {
    try {
      if (!closed || group.targets.some((target) => closed(storagePath(target)) !== true)) {
        rollback(group, authority, "open or unverified after isolation");
        continue;
      }
    } catch {
      rollback(group, authority, "final open-file probe failed");
      continue;
    }
    try {
      checkTrees(group, clock());
    } catch (error) {
      rollback(group, authority, error?.reason ?? "directory changed after isolation");
      continue;
    }
    try {
      // Keep legacy origin evidence until all associated caches are gone.
      for (const target of group.targets.reverse()) authority.remove(target.claim);
      group.outcome("removed");
    } catch {
      group.outcome("failed", "removal incomplete, retry qa:webkit:gc --apply");
    }
  }
}

export function cleanupStores(roots, {
  apply = false, scope, isClosed, authority = directoryGenerationAuthority, now = Date.now,
} = {}) {
  const clock = typeof now === "function" ? now : () => now;
  const { library, registry } = webKitRoots(roots);
  if (!directDirectory(library)) return [];
  const rootGeneration = directoryIdentity(library);
  const report = [];
  let recovered = [];
  if (!scope && directDirectory(join(library, ".dure-reclaim"))) {
    const residues = apply ? authority.recover(library, rootGeneration) : authority.inspect(library, rootGeneration);
    recovered = residues.claims;
    if (residues.conflicts.length) {
      report.push({ action: "failed", paths: [".dure-reclaim"], reason: "unverified recovery transactions" });
    }
  }
  const groups = discover(library, scope, recovered);
  const recorded = registeredStores(registry);
  const candidates = [];
  for (const group of groups) {
    const paths = group.targets.map(({ path }) => relative(library, path));
    group.outcome = (action, reason) => { report.push({ action, paths, reason }); };
    if (plan(group, recorded.get(group.id), scope, clock())) candidates.push(group);
  }
  if (!candidates.length) return report;
  const probes = scope ? candidates.flatMap(({ targets }) => targets.map(storagePath)) : [library];
  const closed = isClosed ?? openFileSnapshot(probes);
  const batch = [];
  let descriptors = 0;
  for (const group of candidates) {
    try {
      if (!closed) {
        group.outcome("kept", "lsof could not verify open files");
        continue;
      }
      if (group.targets.some((target) => closed(storagePath(target)) !== true)) {
        group.outcome("kept", "open files");
        continue;
      }
    } catch {
      group.outcome("kept", "open-file probe failed");
      continue;
    }
    if (!apply) {
      group.outcome("would remove");
      continue;
    }
    // Share the final live table without holding an unbounded number of
    // descriptors or moving every candidate into quarantine at once.
    batch.push(group);
    descriptors += group.targets.length;
    if (descriptors >= 32) {
      applyBatch(batch, { library, rootGeneration, authority, isClosed, clock });
      batch.length = 0;
      descriptors = 0;
    }
  }
  if (batch.length) applyBatch(batch, { library, rootGeneration, authority, isClosed, clock });
  return report;
}

async function retire(roots, scope, waitForWebKit) {
  const deadline = performance.now() + (waitForWebKit ? 3000 : 0);
  for (;;) {
    const report = cleanupStores(roots, { scope, apply: true });
    if (report.some(({ action }) => action === "failed")) throw new Error("WebKit retirement failed");
    if (!report.some(({ action }) => action === "kept")) return;
    if (!report.some(({ reason }) => reason === "open files") || performance.now() + 150 >= deadline) {
      console.error("QA WebKit store preserved. Review with pnpm qa:webkit:gc.");
      return;
    }
    await delay(150);
  }
}

if (import.meta.main) {
  try {
    const [command, identifier, option] = process.argv.slice(2);
    const scope = runStores(identifier);
    const roots = webKitRoots();
    if (command === "record") {
      if (!discover(roots.library, scope).next().done) {
        throw new Error("Refusing an existing WebKit store");
      }
      recordStores(roots.registry, scope);
    } else if (command === "retire") {
      await retire(roots, scope, option === "--wait-for-webkit");
    } else {
      throw new Error("Unknown WebKit runner operation");
    }
  } catch {
    console.error("QA WebKit store operation failed. Check the Library and private registry.");
    process.exitCode = 1;
  }
}
