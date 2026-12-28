import fs, { chmodSync, closeSync, fstatSync, mkdtempSync, openSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { profileCatalogStaging } from "../cli/lib/profile-file-staging.mjs";
import { readVerifiedDescriptorText, readVerifiedOwnerBytes } from "../cli/lib/fd-verified-read.mjs";
import { readOwnerFile } from "../cli/lib/owner-file-read.mjs";

// A backend publishes its descriptor, and the CLI its other owner files, whole:
// here a new file renamed over the old one, as the backend does. A read that
// overlaps it must return a whole file, the old or the new, instead of reporting
// that the file changed while it was read (#2089).
describe("reading an owner file while a publisher replaces it", () => {
  const realReadSync = fs.readSync;
  const realOpenSync = fs.openSync;
  const realUnlinkSync = fs.unlinkSync;
  const cleanups = [];

  afterEach(() => {
    vi.restoreAllMocks();
    fs.readSync = realReadSync;
    fs.openSync = realOpenSync;
    fs.unlinkSync = realUnlinkSync;
    syncBuiltinESMExports();
    while (cleanups.length > 0) cleanups.pop()();
  });

  function ownerFile(content, name = "control-plane.json") {
    const root = mkdtempSync(join(tmpdir(), "dure-owner-file-"));
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    chmodSync(root, 0o700);
    const path = join(root, name);
    writeFileSync(path, content, { mode: 0o600 });
    return path;
  }

  function publish(path, content) {
    const temporary = `${path}.publishing`;
    // Every retry needs an observable rename, not just the first one. Wait
    // for the filesystem clock to move past the current inode's ctime before
    // replacing it. The temporary file observes that clock without changing
    // the bytes or timestamps of the descriptor under test.
    const before = statSync(path, { bigint: true }).ctimeNs;
    const deadline = performance.now() + 1_000;
    const sleeper = new Int32Array(new SharedArrayBuffer(4));
    for (;;) {
      writeFileSync(temporary, content, { mode: 0o600 });
      if (statSync(temporary, { bigint: true }).ctimeNs > before) break;
      if (performance.now() >= deadline) throw new Error("Fixture filesystem clock did not advance");
      Atomics.wait(sleeper, 0, 0, 1);
    }
    renameSync(temporary, path);
  }

  // Publishes the next of `contents` inside each read call until none is left.
  function publishDuringReads(path, contents) {
    let published = 0;
    fs.readSync = function readDuringPublish(...args) {
      if (published < contents.length) publish(path, contents[published++]);
      return realReadSync.apply(this, args);
    };
    syncBuiltinESMExports();
    return () => published;
  }

  const content = `{"generation":"local-v1-00000000000000000000000000000000","processId":42}\n`;

  const staging = ".backend-profiles-12345678-1234-4abc-8123-123456789abc.tmp";
  const readWindows = (path, maximum = 1024) => readOwnerFile(path, maximum, { platform: "win32" });
  function linkedCatalog(name = staging, age = 120_000) {
    const path = ownerFile(content, "backend-profiles.json");
    const other = join(dirname(path), name);
    fs.linkSync(path, other);
    const written = new Date(Date.now() - age);
    fs.utimesSync(path, written, written);
    return { path, other };
  }

  it("removes only the stale staging name and reopens the catalog", () => {
    const { path, other } = linkedCatalog();
    const before = statSync(path, { bigint: true });
    expect(readWindows(path)).toBe(content);
    expect(fs.existsSync(other)).toBe(false);
    expect(statSync(path, { bigint: true })).toMatchObject({ ino: before.ino, nlink: 1n });
  });

  it("waits through the Windows retries and never cleans up twice", () => {
    const { path, other } = linkedCatalog();
    const next = other.replace("4abc", "4abd");
    const waits = vi.spyOn(Atomics, "wait").mockReturnValue("timed-out");
    let removals = 0;
    fs.unlinkSync = (target) => {
      realUnlinkSync(target);
      if (++removals === 1) fs.linkSync(path, next);
    };
    syncBuiltinESMExports();
    expect(() => readWindows(path))
      .toThrow(expect.objectContaining({ code: "local_backend_descriptor_changed" }));
    expect(waits).toHaveBeenCalledTimes(5);
    expect(removals).toBe(1);
    expect(statSync(next).nlink).toBe(2);
  });

  it.each([
    ["a writer still at work", staging, 0],
    ["an unrelated name", "other", 120_000],
    ["a non-v4 UUID", staging.replace("4abc", "1abc"), 120_000],
    ["a trailing suffix", staging + ".bak", 120_000],
    ["another publisher", staging.replace("backend-profiles", "replacement"), 120_000],
  ])("refuses a catalog with %s", (_, name, age) => {
    const { path, other } = linkedCatalog(name, age);
    expect(() => readWindows(path)).toThrow(expect.objectContaining({ code: "local_backend_descriptor_changed" }));
    expect(statSync(other).nlink).toBe(2);
  });

  it("checks the Windows owner only for an old staging name of the same file", () => {
    const { path, other } = linkedCatalog("unrelated");
    const staged = join(dirname(path), staging);
    const ownsEntry = vi.fn(() => false);
    const read = () => readVerifiedOwnerBytes(path, 1024, {
      platform: "win32",
      staging: { ...profileCatalogStaging(path), ownsEntry },
      refuse: (reason) => { throw new Error(reason); },
    });
    vi.spyOn(Atomics, "wait").mockReturnValue("timed-out");
    expect(read).toThrow("changed");
    writeFileSync(staged, content, { mode: 0o600 });
    expect(read).toThrow("changed");
    expect(ownsEntry).not.toHaveBeenCalled();
    fs.unlinkSync(staged);
    renameSync(other, staged);
    expect(read).toThrow("changed");
    expect(ownsEntry).toHaveBeenCalledTimes(1);
    expect(statSync(staged).nlink).toBe(2);
  });

  it("leaves three names and an unrelated staging file alone", () => {
    const { path, other } = linkedCatalog();
    fs.linkSync(path, join(dirname(path), "third"));
    expect(() => readWindows(path)).toThrow(expect.objectContaining({ code: "local_backend_descriptor_unsafe" }));
    expect(statSync(other).nlink).toBe(3);
    fs.unlinkSync(other);
    const different = content.replace("42", "43");
    writeFileSync(other, different, { mode: 0o600 });
    fs.linkSync(other, join(dirname(path), "different"));
    const written = statSync(path).mtime;
    fs.utimesSync(other, written, written);
    expect(() => readWindows(path)).toThrow(expect.objectContaining({ code: "local_backend_descriptor_changed" }));
    expect(fs.readFileSync(other, "utf8")).toBe(different);
    expect(statSync(other).nlink).toBe(2);
    expect(statSync(path).nlink).toBe(2);
  });

  it("leaves a symbolic link with a staging name alone", () => {
    const { path } = linkedCatalog("unrelated");
    const staged = join(dirname(path), staging);
    if (process.platform === "win32") fs.symlinkSync(dirname(path), staged, "junction");
    else fs.symlinkSync(path, staged);
    expect(() => readWindows(path)).toThrow(expect.objectContaining({ code: "local_backend_descriptor_changed" }));
    expect(fs.lstatSync(staged).isSymbolicLink()).toBe(true);
    expect(statSync(path).nlink).toBe(2);
  });

  it("never cleans up during an intent read or for an oversized file", () => {
    const { path, other } = linkedCatalog();
    const intent = (platform) => readOwnerFile(path, 1024, { intent: true, platform });
    expect(() => intent("win32")).toThrow(expect.objectContaining({ code: "local_backend_replacement_intent_changed" }));
    if (process.platform !== "win32") expect(intent("linux")).toBe(content);
    expect(statSync(other).nlink).toBe(2);
    expect(() => readWindows(path, 1)).toThrow();
    expect(statSync(other).nlink).toBe(2);
  });

  it("accepts a second reader winning the race to unlink", () => {
    const { path, other } = linkedCatalog();
    let second;
    fs.unlinkSync = (target) => {
      fs.unlinkSync = realUnlinkSync;
      syncBuiltinESMExports();
      second = readWindows(path);
      realUnlinkSync(target);
    };
    syncBuiltinESMExports();
    try {
      expect(readWindows(path)).toBe(content);
    } catch (error) {
      expect(error.code).toBe("local_backend_descriptor_changed");
    }
    expect(second).toBe(content);
    expect(fs.existsSync(other)).toBe(false);
  });

  it("sees the replacement as a change on the file it opened", () => {
    // Why a retry is needed: the rename changes the replaced file's ctime, which
    // the identity re-check compares, although that file's bytes never changed.
    const path = ownerFile(content);
    const descriptor = openSync(path, "r");
    cleanups.push(() => closeSync(descriptor));
    const before = fstatSync(descriptor, { bigint: true });
    publishDuringReads(path, [content]);
    expect(readVerifiedDescriptorText(descriptor, before)).toBeNull();
  });

  it("returns the file when the same bytes are published during the read", () => {
    const path = ownerFile(content);
    const published = publishDuringReads(path, [content]);
    expect(readOwnerFile(path, 16 * 1024)).toBe(content);
    expect(published()).toBe(1);
  });

  it("returns the new file when new bytes are published during the read", () => {
    const path = ownerFile(content);
    const next = content.replace('"processId":42', '"processId":43');
    publishDuringReads(path, [next]);
    expect(readOwnerFile(path, 16 * 1024)).toBe(next);
  });

  it("still refuses a file that changes during every attempt", () => {
    const path = ownerFile(content);
    publishDuringReads(path, Array.from({ length: 20 }, () => content));
    let attempts = 0;
    fs.openSync = function countOpens(...args) {
      if (args[0] === path) attempts += 1;
      return realOpenSync.apply(this, args);
    };
    syncBuiltinESMExports();
    let failure;
    try {
      readOwnerFile(path, 16 * 1024);
    } catch (error) {
      failure = error;
    }
    expect(failure?.code).toBe("local_backend_descriptor_changed");
    // It gives up after three attempts, each replaced while it read, instead of spinning.
    expect(attempts).toBe(3);
  });
});
