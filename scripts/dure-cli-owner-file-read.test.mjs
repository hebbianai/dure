import fs, { chmodSync, closeSync, fstatSync, mkdtempSync, openSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { readVerifiedDescriptorText } from "../cli/lib/fd-verified-read.mjs";
import { readOwnerFile } from "../cli/lib/owner-file-read.mjs";

// A backend publishes its descriptor, and the CLI its other owner files, whole:
// here a new file renamed over the old one, as the backend does. A read that
// overlaps it must return a whole file, the old or the new, instead of reporting
// that the file changed while it was read (#2089).
describe("reading an owner file while a publisher replaces it", () => {
  const realReadSync = fs.readSync;
  const realOpenSync = fs.openSync;
  const cleanups = [];

  afterEach(() => {
    fs.readSync = realReadSync;
    fs.openSync = realOpenSync;
    syncBuiltinESMExports();
    while (cleanups.length > 0) cleanups.pop()();
  });

  function ownerFile(content) {
    const root = mkdtempSync(join(tmpdir(), "dure-owner-file-"));
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    chmodSync(root, 0o700);
    const path = join(root, "control-plane.json");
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
