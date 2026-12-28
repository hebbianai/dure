import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import {
  directoryGeneration, directoryGenerationAuthority, directoryIdentity,
} from "../../lib/atomic-directory-move.mjs";
import { installLsofFixture } from "./webkit-lsof-fixture.mjs";
import * as registryTools from "./webkit-store-registry.mjs";
import { binaryLoopbackPair } from "./webkit-origins.mjs";
import { openFileSnapshot, parseOpenFiles } from "./webkit-open-files.mjs";
import { cleanupStores } from "./webkit-stores.mjs";

const runner = join(import.meta.dirname, "webkit-stores.mjs");
const cli = join(import.meta.dirname, "../cleanup-webkit-stores.mjs");
const uuid = "01234567-89ab-cdef-0123-456789abcdef";
const identifier = uuid.replaceAll("-", "");
const other = "12345678-abcd-1234-5678-000000000001";
let root, library, registry, stores, caches, env;

function directory(...parts) {
  const path = join(...parts);
  fs.mkdirSync(path, { recursive: true, mode: 0o700 });
  return path;
}

function origin(store, value) {
  fs.writeFileSync(join(directory(store), "origin"), value);
  return store;
}

const eightDaysAgo = new Date(Date.now() - 8 * 24 * 60 * 60 * 1000);
function ageTree(path, when = eightDaysAgo) {
  for (const entry of fs.readdirSync(path, { withFileTypes: true })) {
    const child = join(path, entry.name);
    if (entry.isDirectory()) ageTree(child, when);
    else if (entry.isFile()) fs.utimesSync(child, when, when);
  }
  fs.utimesSync(path, when, when);
  return path;
}

function command(args, environment = env) {
  return spawnSync(process.execPath, args, { encoding: "utf8", env: environment });
}

function clean(...args) {
  const result = command([cli, "--library", library, "--registry", registry, ...args]);
  expect(result.status, result.stderr).toBe(0);
  return result.stdout;
}

function record(extra = {}) {
  // The shell exits after registration, like a runner lost before cleanup.
  const result = spawnSync("sh", ["-c", 'node "$1" record "$2" && :', "runner", runner, identifier], {
    encoding: "utf8", env: { ...env, ...extra },
  });
  expect(result.status, result.stderr).toBe(0);
}

beforeEach(() => {
  root = fs.realpathSync(fs.mkdtempSync(join(tmpdir(), "webkit-qa-")));
  library = directory(root, "Library");
  registry = join(root, "registry");
  stores = directory(library, "WebKit/dure/WebsiteDataStore");
  caches = directory(library, "Caches/dure/WebKit/WebsiteDataStore");
  env = {
    PATH: `${root}:${process.env.PATH}`,
    HOME: root,
    DURE_QA_WEBKIT_REGISTRY: registry,
    DURE_QA_WEBKIT_LIBRARY: library,
  };
  env.NODE_OPTIONS = installLsofFixture(root, `
if [ "$BUSY" = ".dure-reclaim" ]; then
  printf '%s\\n' "$FIXTURE_FDS" | awk '/^n.*[.]dure-reclaim/ { print "p456\\nf13\\n" $0 "/database" }'
elif [ -n "$BUSY" ]; then
  printf 'p456\\nf13\\nn%s/database\\nf14\\nn%s/database\\n' "$FIRST" "$SECOND"
fi
`);
});

afterEach(() => {
  vi.restoreAllMocks();
  fs.rmSync(root, { recursive: true, force: true });
});

// WebCore persists the top and client origins, each with two length-prefixed
// 8-bit strings and an optional little-endian uint16 port.
function binaryOrigin(...hosts) {
  const string = (text) => Buffer.concat([Buffer.from([text.length, 0, 0, 0, 1]), Buffer.from(text)]);
  return Buffer.concat(hosts.flatMap((host) => [string("http"), string(host), Buffer.from([1, 0x34, 0x12])]));
}

describe.skipIf(process.platform === "win32")("native QA WebKit stores", () => {
  test("matches only exact pid, fd and physical path probes across process and file records", () => {
    const path = join(stores, uuid);
    const probe = `p${process.pid}\nfcwd\nn/elsewhere\nf12\nn${path}\n`;
    const closed = (output) => parseOpenFiles(output, new Map([[12, path]]))?.(path);
    expect(closed(probe + `p456\nf4\nn${path}-backup/db\n`)).toBe(true);
    // Linux lsof can repeat the identical pid/fd/path for every Node thread.
    expect(closed(probe.repeat(7))).toBe(true);
    expect(closed(probe + `f13\nn${path}\n`)).toBe(false);
    expect(closed(probe + `p456\nf4\nn/elsewhere\nf12\nn${path}/NetworkCache/file\n`)).toBe(false);
    for (const invalid of [
      probe.replace("f12", "f11"), probe.replace("f12\n", ""), probe.replace(path, path + "2"),
      probe.replace("p" + process.pid, "p" + (process.pid + 1)), probe.trimEnd(), probe + "invalid\n",
    ]) expect(closed(invalid)).not.toBe(true);
  });

  test.skipIf(process.platform !== "darwin")(
    "verifies idle and busy directories against real macOS lsof",
    () => {
      const data = directory(stores, uuid);
      const file = join(data, "salt");
      fs.writeFileSync(file, "x");
      expect(openFileSnapshot([data])?.(data)).toBe(true);
      const handle = fs.openSync(file, "r");
      try {
        expect(openFileSnapshot([data])?.(data)).toBe(false);
      } finally {
        fs.closeSync(handle);
      }
      expect(openFileSnapshot([data])?.(data)).toBe(true);
    },
  );

  test("shares one live file table during planning and bounds post-claim probes", () => {
    for (let index = 0; index < 12; index++) {
      ageTree(origin(join(stores, index.toString(16).padStart(32, "0")), "http://localhost"));
    }
    const log = () => fs.readFileSync(join(root, "lsof.log"), "utf8").trim().split("\n");
    expect(clean().match(/would remove/gu)).toHaveLength(12);
    expect(log()).toHaveLength(1);
    expect(clean("--apply").match(/removed/gu)).toHaveLength(12);
    expect(log()).toHaveLength(3);
    expect(log().join(" ")).not.toContain("+D");
  });

  test("keeps unrecorded stores written within seven days across store or caches and rechecks after claim", () => {
    const twoHoursAgo = new Date(Date.now() - 2 * 60 * 60 * 1000);
    // 1. Recent file in the unrecorded store itself -> kept ("written recently").
    const recentStore = ageTree(origin(join(stores, other), "http://localhost"), twoHoursAgo);
    // 2. Old unrecorded store with a recent file in its paired cache -> kept ("written recently").
    const secondId = "12345678-abcd-1234-5678-000000000002";
    const oldStore = ageTree(origin(join(stores, secondId), "http://localhost"));
    const recentCache = directory(caches, secondId);
    fs.writeFileSync(join(recentCache, "blob"), "data");
    ageTree(recentCache, twoHoursAgo);
    // 3. Recorded exited store written just now -> no 7-day wait, removed immediately.
    record();
    const recordedStore = origin(join(stores, uuid), "http://localhost");
    const recordedCache = directory(caches, uuid);
    const plan = clean();
    expect(plan).toContain(`kept  WebKit/dure/WebsiteDataStore/${other} (written recently)`);
    expect(plan).toContain(`kept  WebKit/dure/WebsiteDataStore/${secondId} (written recently)`);
    expect(plan).toContain(`kept  Caches/dure/WebKit/WebsiteDataStore/${secondId} (written recently)`);
    expect(plan).toContain(`would remove  WebKit/dure/WebsiteDataStore/${uuid}`);
    clean("--apply");
    expect(fs.existsSync(recentStore)).toBe(true);
    expect(fs.existsSync(oldStore)).toBe(true);
    expect(fs.existsSync(recentCache)).toBe(true);
    expect(fs.existsSync(recordedStore)).toBe(false);
    expect(fs.existsSync(recordedCache)).toBe(false);
    // 4. Old unrecorded store with only a recent .DS_Store still counts as written recently.
    const dsId = "12345678-abcd-1234-5678-000000000003";
    const dsStore = ageTree(origin(join(stores, dsId), "http://localhost"));
    fs.writeFileSync(join(dsStore, ".DS_Store"), "finder");
    expect(clean()).toContain(`kept  WebKit/dure/WebsiteDataStore/${dsId} (written recently)`);
    ageTree(dsStore);
    // 5. Old unrecorded store + cache that receives a late write during the final open-file probe -> rolled back.
    ageTree(recentCache);
    const report = cleanupStores({ library, registry }, {
      apply: true,
      isClosed: (path) => {
        if (path.includes(".dure-reclaim") && fs.existsSync(join(path, "blob"))) {
          fs.writeFileSync(join(path, "blob"), "updated");
        }
        return true;
      },
    });
    expect(report).toContainEqual(expect.objectContaining({
      action: "failed",
      paths: [`WebKit/dure/WebsiteDataStore/${secondId}`, `Caches/dure/WebKit/WebsiteDataStore/${secondId}`],
      reason: "written recently",
    }));
    expect(fs.existsSync(oldStore)).toBe(true);
    expect(fs.existsSync(recentCache)).toBe(true);
    expect(fs.existsSync(dsStore)).toBe(false);
  });

  test("uses the macOS account home even with a disposable HOME", () => {
    const account = join(root, "account");
    const disposable = join(root, "temporary");
    expect(registryTools.defaultLibrary("darwin", {
      userInfo: () => ({ homedir: account }), homedir: () => disposable,
    })).toBe(join(account, "Library"));
  });

  test("rejects every truncated binary origin pair without reading out of bounds", () => {
    const complete = binaryOrigin("[::1]", "localhost");
    expect(binaryLoopbackPair(complete)).toBe(true);
    for (let end = 0; end < complete.length; end++) {
      expect(binaryLoopbackPair(complete.subarray(0, end))).toBe(false);
    }
  });

  test("publishes complete private markers exclusively and cleans up failed publications", () => {
    const link = fs.linkSync;
    const marker = join(registry, identifier + ".store");
    const publish = vi.spyOn(fs, "linkSync").mockImplementation((temp, destination) => {
      expect(fs.readFileSync(temp, "utf8")).toMatch(/^dure-qa-webkit\/v1 app \d+\n$/u);
      expect(fs.statSync(temp).mode & 0o777).toBe(0o600);
      link(temp, destination);
    });
    const entries = registryTools.runStores(identifier, {});
    registryTools.recordStores(registry, entries);
    expect(publish).toHaveBeenCalledOnce();
    expect(() => registryTools.recordStores(registry, entries)).toThrow();
    expect(fs.statSync(marker).nlink).toBe(1);
    expect(fs.readdirSync(registry)).toEqual([identifier + ".store"]);
  });

  test.each(["lstatSync", "readFileSync"])("skips a marker pruned before %s", (operation) => {
    record();
    const original = fs[operation];
    vi.spyOn(fs, operation).mockImplementation((path, ...args) => {
      if (path === join(registry, identifier + ".store")) fs.unlinkSync(path);
      return original(path, ...args);
    });
    expect(registryTools.registeredStores(registry).has(identifier)).toBe(false);
  });

  test("prints help and distinguishes invalid flags from unsafe roots", () => {
    const help = command([cli, "--help"]);
    expect(help.status).toBe(0);
    expect(help.stdout).toContain("--apply");
    const unknown = command([cli, "--bogus"]);
    expect(unknown.status).not.toBe(0);
    expect(unknown.stderr).toContain("--bogus");
    const alias = join(root, "alias");
    fs.symlinkSync(library, alias);
    const unsafe = command([cli, "--library", alias]);
    expect(unsafe.status).not.toBe(0);
    expect(unsafe.stderr).toMatch(/boundary|symlink/iu);
    expect(unsafe.stderr).not.toContain(root);
  });

  test.each(["prepared", "isolated", "removing"])(
    "rechecks the store and cache before recovering a %s transaction", (state) => {
      const data = ageTree(origin(join(stores, uuid), "http://localhost"));
      const cache = ageTree(directory(caches, uuid));
      const claim = directoryGenerationAuthority.claim({
        root: library, rootGeneration: directoryIdentity(library), path: data, generation: directoryGeneration(data),
      });
      const manifest = join(claim.transaction, "claim.json");
      const value = JSON.parse(fs.readFileSync(manifest, "utf8"));
      fs.writeFileSync(manifest, JSON.stringify({ ...value, state }));
      if (state === "removing") {
        fs.writeFileSync(join(claim.quarantine, "partial"), "");
        ageTree(claim.quarantine);
      }
      const before = fs.readFileSync(manifest);
      expect(clean()).toContain("would remove");
      expect(fs.readFileSync(manifest)).toEqual(before);
      expect(fs.existsSync(claim.quarantine)).toBe(true);
      env.BUSY = "cache";
      env.FIRST = cache;
      env.SECOND = cache;
      clean("--apply");
      expect(fs.existsSync(claim.quarantine)).toBe(true);
      expect(fs.existsSync(cache)).toBe(true);
      delete env.BUSY;
      expect(clean("--apply")).toContain("removed");
      expect(fs.existsSync(claim.transaction)).toBe(false);
      expect(fs.existsSync(cache)).toBe(false);
    },
  );

  test("never uses a recovery claim to bypass ownership or origin checks", () => {
    const claims = [join(stores, "Default"), join(stores, uuid),
      join(library, "WebKit/io.hebbian.ade/WebsiteDataStore", other)].map((path) => {
      ageTree(origin(path, path.endsWith(uuid) ? "https://example.org" : "http://localhost"));
      return directoryGenerationAuthority.claim({
        root: library, rootGeneration: directoryIdentity(library), path, generation: directoryGeneration(path),
      });
    });
    clean("--apply");
    for (const claim of claims) expect(fs.existsSync(claim.quarantine)).toBe(true);
  });

  test("attempts every rollback and finishes healthy groups after a failed restore", () => {
    record();
    const data = directory(stores, uuid);
    const cache = directory(caches, uuid);
    const healthy = ageTree(origin(join(stores, other), "http://localhost"));
    const restore = vi.fn((claim) => {
      if (claim.path === cache) throw new Error("injected failure");
      return directoryGenerationAuthority.restore(claim);
    });
    const contents = cleanupStores({ library, registry }, {
      apply: true, authority: { ...directoryGenerationAuthority, restore },
      isClosed: (path) => !path.includes(".dure-reclaim") || fs.existsSync(join(path, "origin")),
    });
    expect(restore).toHaveBeenCalledTimes(2);
    expect(contents).toContainEqual(expect.objectContaining({ action: "failed", reason: expect.stringMatching(/restore/iu) }));
    expect(contents).toContainEqual(expect.objectContaining({ action: "removed" }));
    expect(fs.existsSync(data)).toBe(true);
    expect(fs.existsSync(healthy)).toBe(false);
    clean("--apply");
    expect(fs.existsSync(join(library, ".dure-reclaim"))).toBe(false);
  });

  test("plans without writing, then removes only proven stores and paired caches", () => {
    record();
    const recorded = directory(stores, uuid.toUpperCase());
    const cache = directory(caches, uuid);
    const legacy = directory(stores, other);
    directory(legacy, "IndexedDB/v1/http_127.0.0.1_5151");
    fs.writeFileSync(join(directory(legacy, "LocalStorage"), "http_localhost_5151.localstorage"), "");
    origin(join(legacy, "Origins/top/client"), binaryOrigin("localhost", "[::1]"));
    origin(join(legacy, "OriginStorageManager/site"), "https://[::1]:444");
    ageTree(legacy);
    const legacyCache = ageTree(directory(library, "Caches/dure/WebKit/NetworkCache", other));
    const keep = [
      directory(caches, "Shared"), directory(caches, other.slice(0, -1) + "2"),
      directory(stores, "Default"), directory(stores, other.slice(0, -1) + "3"),
      origin(join(stores, uuid + ".bak"), "http://localhost"),
      ...["io.hebbian.ade", "io.hebbian.ade.dev.1234567890", "unrelated"].map((app) =>
        origin(join(library, "WebKit", app, "WebsiteDataStore", uuid), "http://localhost")),
    ];
    const plan = clean();
    expect(plan).toContain("would remove");
    expect(plan).toContain("--apply");
    expect(plan).toContain(uuid.toUpperCase());
    expect(plan).toContain(other);
    expect(plan).not.toContain(root);
    const selected = [recorded, cache, legacy, legacyCache];
    for (const path of [...selected, ...keep]) expect(fs.existsSync(path)).toBe(true);
    expect(clean("--apply")).toContain("removed");
    for (const path of selected) expect(fs.existsSync(path), path).toBe(false);
    for (const path of [...keep, stores, caches]) expect(fs.existsSync(path), path).toBe(true);
    expect(clean("--apply")).not.toContain("removed ");
  });

  test("keeps ambiguous, mixed, truncated and non-loopback origin records", () => {
    const values = [
      "", "http://localhost.example", "https://localhost@remote.example", "file://localhost",
      "http://127.1", "http://127.0.0.1:80/path", "http://localhost\nhttps://example.org",
      binaryOrigin("localhost", "example.org"), binaryOrigin("example.org", "localhost"),
      binaryOrigin("[::1]"), Buffer.concat([binaryOrigin("localhost", "localhost"), Buffer.of(0)]),
    ];
    for (const [index, value] of values.entries()) {
      const store = directory(stores, other.slice(0, -2) + String(index).padStart(2, "0"));
      directory(store, "IndexedDB/http_127.0.0.1_1234");
      origin(join(store, "Origins/top/client"), value);
      ageTree(store);
    }
    const mixed = origin(join(stores, uuid), "http://localhost");
    directory(mixed, "IndexedDB/v1/https_remote.example_443");
    ageTree(mixed);
    const cache = ageTree(directory(caches, uuid));
    clean("--apply");
    expect(fs.readdirSync(stores)).toHaveLength(values.length + 1);
    expect(fs.existsSync(cache)).toBe(true);
    expect(fs.existsSync(registry)).toBe(false);
  });

  test.each(["LocalStorage", "IndexedDB", "OriginStorageManager"])(
    "accepts an independently proven %s store", (kind) => {
      const store = directory(stores, uuid);
      if (kind === "LocalStorage") {
        fs.writeFileSync(join(directory(store, kind), "http_127.0.0.1_3300.localstorage"), "");
      } else if (kind === "IndexedDB") {
        directory(store, kind, "v1/https_localhost_443");
      } else {
        origin(join(store, kind, "site"), "http://[::1]:5173");
      }
      ageTree(store);
      clean("--apply");
      expect(fs.readdirSync(stores)).toEqual([]);
    },
  );

  test.each(["WebKit/dure", "Caches/dure"])("one open handle in %s protects the whole pair", (busy) => {
    record();
    env.BUSY = busy;
    const parent = busy === "WebKit/dure" ? stores : caches;
    env.FIRST = join(parent, uuid);
    env.SECOND = join(parent, other);
    for (const name of [uuid, other]) {
      ageTree(origin(join(stores, name), "http://127.0.0.1:1234"));
      ageTree(directory(caches, name));
    }
    clean("--apply");
    for (const name of [uuid, other]) {
      expect(fs.existsSync(join(stores, name))).toBe(true);
      expect(fs.existsSync(join(caches, name))).toBe(true);
    }
  });

  test.each(["exit 1", "exit 0", "exit 2", 'echo warning >&2; printf "p%s\\n%s\\n" "$PPID" "$FIXTURE_FDS"'])(
    "refuses incomplete open-file probes (%s)", (probe) => {
      record();
      fs.writeFileSync(join(root, "lsof"), `#!/bin/sh\n${probe}\n`);
      directory(stores, uuid);
      ageTree(origin(join(stores, other), "http://localhost"));
      clean("--apply");
      expect(fs.readdirSync(stores)).toHaveLength(2);
    },
  );

  test("keeps symlinks, their targets and unsafe stores, including linked ancestors", () => {
    const outside = origin(join(root, "outside"), "http://localhost");
    fs.symlinkSync(outside, join(stores, uuid));
    const nested = origin(join(stores, other), "http://localhost");
    fs.symlinkSync(outside, join(nested, "link"));
    clean("--apply");
    expect(fs.lstatSync(join(stores, uuid)).isSymbolicLink()).toBe(true);
    expect(fs.existsSync(nested)).toBe(true);
    const alias = join(root, "alias");
    fs.symlinkSync(library, alias);
    for (const unsafe of [alias, library + "/../Library", "Library"]) {
      expect(command([cli, "--library", unsafe, "--apply"]).status).not.toBe(0);
    }
    fs.symlinkSync(outside, registry);
    expect(command([runner, "record", "a".repeat(32)]).status).not.toBe(0);
    expect(command([cli, "--apply"]).status).not.toBe(0);
    expect(fs.readdirSync(outside)).toEqual(["origin"]);
  });

  test("requires a marker from this runner to retire a store and refuses to adopt existing data", () => {
    const data = directory(stores, uuid);
    expect(command([runner, "retire", identifier]).status).not.toBe(0);
    expect(command([runner, "record", identifier]).status).not.toBe(0);
    expect(fs.existsSync(data)).toBe(true);
    expect(fs.existsSync(registry)).toBe(false);
  });

  test("protects a live runner between launches even when no handle is open and history passes 1,024 markers", () => {
    expect(command([runner, "record", identifier]).status).toBe(0);
    const liveMarker = join(registry, identifier + ".store");
    // Make the live runner's marker the oldest entry in the registry.
    fs.utimesSync(liveMarker, 1, 1);
    const data = ageTree(origin(join(stores, uuid), "http://localhost"));
    // Seed 1,024 exited-runner markers so the next registration triggers pruning past the 1,024 cap.
    const exited = other.replaceAll("-", "");
    const seed = spawnSync("sh", ["-c", 'node "$1" record "$2" && :', "runner", runner, exited], {
      encoding: "utf8", env,
    });
    expect(seed.status, seed.stderr).toBe(0);
    const seedMarker = join(registry, exited + ".store");
    for (let index = 0; index < 1024; index++) {
      const target = join(registry, index.toString(16).padStart(32, "0") + ".store");
      fs.copyFileSync(seedMarker, target);
      fs.chmodSync(target, 0o600);
    }
    expect(command([runner, "record", "f".repeat(32)]).status).toBe(0);
    expect(fs.readdirSync(registry).length).toBeLessThanOrEqual(1024);
    expect(fs.existsSync(liveMarker)).toBe(true);
    clean("--apply");
    expect(fs.existsSync(data)).toBe(true);
    expect(command([runner, "retire", identifier]).status).toBe(0);
    expect(fs.existsSync(data)).toBe(false);
  });

  test("restores both directories if a handle appears during the final probe", () => {
    record();
    const data = directory(stores, uuid);
    const cache = directory(caches, uuid);
    env.BUSY = ".dure-reclaim";
    const result = command([cli, "--apply"]);
    expect(result.status).not.toBe(0);
    expect(result.stdout).toContain("failed");
    expect(result.stdout).toContain(uuid);
    for (const path of [data, cache]) expect(fs.existsSync(path)).toBe(true);
  });

  test("refuses a replacement directory after planning", () => {
    const data = ageTree(origin(join(stores, uuid), "http://localhost"));
    const saved = join(root, "saved");
    const report = cleanupStores({ library, registry }, {
      apply: true,
      isClosed() {
        fs.renameSync(data, saved);
        origin(data, "https://example.org");
        return true;
      },
    });
    expect(report).toMatchObject([{ action: "failed", paths: ["WebKit/dure/WebsiteDataStore/" + uuid] }]);
    expect(fs.readFileSync(join(data, "origin"), "utf8")).toBe("https://example.org");
    expect(fs.existsSync(saved)).toBe(true);
  });

  test("rejects missing origin metadata alongside valid origins", () => {
    const data = origin(join(stores, uuid), "http://localhost");
    directory(data, "Origins/top/missing");
    ageTree(data);
    const ambiguous = origin(join(stores, other), "http://localhost");
    fs.writeFileSync(join(ambiguous, "Origins.json"), "https://example.org");
    ageTree(ambiguous);
    clean("--apply");
    expect(fs.existsSync(data)).toBe(true);
    expect(fs.existsSync(ambiguous)).toBe(true);
  });

  test("uses the caller's Library and private registry unless the flags override them", () => {
    // On macOS, HOME alone cannot redirect WebKit away from the real account.
    if (process.platform !== "darwin") delete env.DURE_QA_WEBKIT_LIBRARY;
    delete env.DURE_QA_WEBKIT_REGISTRY;
    record();
    const marker = join(library, "Application Support/Dure QA/WebKit", identifier + ".store");
    expect(fs.existsSync(marker)).toBe(true);
    const cache = directory(library, "Caches/dure/WebKitCache", uuid);
    env.DURE_QA_WEBKIT_LIBRARY = directory(root, "empty");
    const dry = command([cli, "--library", library]);
    expect(dry.status).toBe(0);
    expect(dry.stdout).toContain("would remove");
    expect(fs.existsSync(cache)).toBe(true);
    expect(command([cli, "--library", library, "--apply"]).status).toBe(0);
    expect(fs.existsSync(cache)).toBe(false);
  });

  test("refuses a linked cache without removing the paired store", () => {
    record();
    const data = directory(stores, uuid);
    const outside = directory(root, "outside");
    fs.symlinkSync(outside, join(caches, uuid));
    clean("--apply");
    expect(fs.existsSync(data)).toBe(true);
    expect(fs.lstatSync(join(caches, uuid)).isSymbolicLink()).toBe(true);
    expect(fs.existsSync(outside)).toBe(true);
  });

  test("rejects malformed identifiers and forged records, and bounds private history", () => {
    for (const id of ["", uuid, identifier.toUpperCase(), identifier.slice(1), "../" + identifier, identifier + "\n"]) {
      expect(command([runner, "record", id]).status).not.toBe(0);
    }
    expect(fs.existsSync(registry)).toBe(false);
    record();
    expect(fs.statSync(registry).mode & 0o777).toBe(0o700);
    const entry = join(registry, identifier + ".store");
    expect(fs.statSync(entry).mode & 0o777).toBe(0o600);
    for (let index = 0; index < 1024; index++) {
      fs.copyFileSync(entry, join(registry, index.toString(16).padStart(32, "0") + ".store"));
    }
    const id = other.replaceAll("-", "");
    expect(command([runner, "record", id]).status).toBe(0);
    expect(fs.readdirSync(registry).length).toBeLessThanOrEqual(1024);
    const marker = join(registry, id + ".store");
    fs.unlinkSync(marker);
    fs.symlinkSync(join(registry, "000000000000000000000000000003ff.store"), marker);
    directory(stores, other);
    clean("--apply");
    expect(fs.existsSync(join(stores, other))).toBe(true);
  });

  test("records the storage smoke's extra window and native restart stores, including orphan caches", () => {
    record({ DURE_QA_WEBVIEW_STORAGE_PROOF: "proof", DURE_QA_STATE_ROOT: root });
    const restart = createHash("sha256").update(`${root}:process`).digest().subarray(0, 16);
    const invert = (bytes) => Buffer.from(bytes.map((byte) => byte ^ 0xff)).toString("hex");
    const extra = invert(Buffer.from(identifier, "hex"));
    directory(stores, extra);
    const native = directory(library, "WebKit/webview_storage_qa/WebsiteDataStore");
    directory(native, restart.toString("hex"));
    const cache = directory(library, "Caches/webview_storage_qa/WebKit", invert(restart));
    expect(fs.readdirSync(registry)).toHaveLength(4);
    clean("--apply");
    expect(fs.readdirSync(stores)).toEqual([]);
    expect(fs.readdirSync(native)).toEqual([]);
    expect(fs.existsSync(cache)).toBe(false);
  });
});
