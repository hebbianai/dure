import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, test } from "vitest";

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
  fs.writeFileSync(join(root, "lsof"), `#!/bin/sh
case "$4" in
  *"$BUSY"*) if [ -n "$BUSY" ]; then printf 'p123\\nn%s/database\\n' "$4"; fi ;;
esac
printf 'p%s\\nn%s\\n' "$PPID" "$4"
`, { mode: 0o700 });
});

afterEach(() => fs.rmSync(root, { recursive: true, force: true }));

// WebCore persists the top and client origins, each with two length-prefixed
// 8-bit strings and an optional little-endian uint16 port.
function binaryOrigin(...hosts) {
  const string = (text) => Buffer.concat([Buffer.from([text.length, 0, 0, 0, 1]), Buffer.from(text)]);
  return Buffer.concat(hosts.flatMap((host) => [string("http"), string(host), Buffer.from([1, 0x34, 0x12])]));
}

describe.skipIf(process.platform === "win32")("native QA WebKit stores", () => {
  test("plans without writing, then removes only proven stores and paired caches", () => {
    record();
    const recorded = directory(stores, uuid.toUpperCase());
    const cache = directory(caches, uuid);
    const legacy = directory(stores, other);
    directory(legacy, "IndexedDB/v1/http_127.0.0.1_5151");
    fs.writeFileSync(join(directory(legacy, "LocalStorage"), "http_localhost_5151.localstorage"), "");
    origin(join(legacy, "Origins/top/client"), binaryOrigin("localhost", "[::1]"));
    origin(join(legacy, "OriginStorageManager/site"), "https://[::1]:444");
    const legacyCache = directory(library, "Caches/dure/WebKit/NetworkCache", other);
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
    }
    const mixed = origin(join(stores, uuid), "http://localhost");
    directory(mixed, "IndexedDB/v1/https_remote.example_443");
    const cache = directory(caches, uuid);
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
      clean("--apply");
      expect(fs.readdirSync(stores)).toEqual([]);
    },
  );

  test.each(["WebKit/dure", "Caches/dure"])("one open handle in %s protects the whole pair", (busy) => {
    record();
    env.BUSY = busy;
    for (const name of [uuid, other]) {
      origin(join(stores, name), "http://127.0.0.1:1234");
      directory(caches, name);
    }
    clean("--apply");
    for (const name of [uuid, other]) {
      expect(fs.existsSync(join(stores, name))).toBe(true);
      expect(fs.existsSync(join(caches, name))).toBe(true);
    }
  });

  test.each(["exit 1", "exit 0", "exit 2", 'echo warning >&2; printf "p%s\\nn%s\\n" "$PPID" "$4"'])(
    "refuses incomplete open-file probes (%s)", (probe) => {
      record();
      fs.writeFileSync(join(root, "lsof"), `#!/bin/sh\n${probe}\n`);
      directory(stores, uuid);
      origin(join(stores, other), "http://localhost");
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

  test("protects a live runner between launches even when no handle is open", () => {
    expect(command([runner, "record", identifier]).status).toBe(0);
    const data = origin(join(stores, uuid), "http://localhost");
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
    expect(command([cli, "--apply"]).status).not.toBe(0);
    for (const path of [data, cache]) expect(fs.existsSync(path)).toBe(true);
  });

  test("refuses a replacement directory after planning", async () => {
    const { cleanupStores } = await import("./webkit-stores.mjs");
    const data = origin(join(stores, uuid), "http://localhost");
    const saved = join(root, "saved");
    expect(() => cleanupStores({ library, registry }, {
      apply: true,
      isClosed() {
        fs.renameSync(data, saved);
        origin(data, "https://example.org");
        return true;
      },
    })).toThrow();
    expect(fs.readFileSync(join(data, "origin"), "utf8")).toBe("https://example.org");
    expect(fs.existsSync(saved)).toBe(true);
  });

  test("rejects missing origin metadata alongside valid origins", () => {
    const data = origin(join(stores, uuid), "http://localhost");
    directory(data, "Origins/top/missing");
    const ambiguous = origin(join(stores, other), "http://localhost");
    fs.writeFileSync(join(ambiguous, "Origins.json"), "https://example.org");
    clean("--apply");
    expect(fs.existsSync(data)).toBe(true);
    expect(fs.existsSync(ambiguous)).toBe(true);
  });

  test("uses the caller's Library and private registry unless the flags override them", () => {
    delete env.DURE_QA_WEBKIT_LIBRARY;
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
