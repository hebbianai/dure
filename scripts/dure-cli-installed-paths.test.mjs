import { spawn } from "node:child_process";
import { once } from "node:events";
import {
  copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  installProgram, pointAtFolder, restoreFolderPointer, WINDOWS,
} from "../cli/lib/installed-paths.mjs";

let root;
beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "dure-installed-paths-"));
});
afterEach(() => rmSync(root, { recursive: true, force: true, maxRetries: 20, retryDelay: 50 }));

const file = (name, text) => {
  writeFileSync(join(root, name), text);
  return join(root, name);
};
const asides = (directory) => readdirSync(directory).filter((name) => name.startsWith(".dure-old-"));

describe("the installed CLI's folder pointer", () => {
  it("points at the new folder and leaves nothing beside it", () => {
    for (const version of ["1", "2"]) {
      mkdirSync(join(root, "versions", version), { recursive: true });
      writeFileSync(join(root, "versions", version, "name"), version);
      pointAtFolder(join("versions", version), join(root, "current"));
      expect(readFileSync(join(root, "current", "name"), "utf8")).toBe(version);
    }
    expect(readdirSync(root).sort()).toEqual(["current", "versions"]);
  });

  it.runIf(WINDOWS)("is put back after an update that stopped halfway", () => {
    mkdirSync(join(root, "versions", "1"), { recursive: true });
    pointAtFolder(join("versions", "1"), join(root, "current"));
    renameSync(join(root, "current"), join(root, ".current-previous"));
    restoreFolderPointer(join(root, "current"));
    expect(existsSync(join(root, "current"))).toBe(true);
  });
});

describe.runIf(WINDOWS)("the installed dure.exe", () => {
  it("is replaced while it runs, and the old one goes with a later update", async () => {
    const installed = join(root, "dure.exe");
    copyFileSync(process.execPath, installed);
    const running = spawn(installed, ["-e", "console.log('up'); setInterval(() => {}, 1000)"], {
      stdio: ["ignore", "pipe", "ignore"],
    });
    try {
      await once(running.stdout, "data");
      installProgram(file("second", "second"), installed);
      expect(readFileSync(installed, "utf8")).toBe("second");
      expect(asides(root)).toHaveLength(1);
      expect(running.exitCode).toBeNull();
    } finally {
      const ended = once(running, "exit");
      running.kill();
      await ended;
    }
    installProgram(file("third", "third"), installed);
    expect(readFileSync(installed, "utf8")).toBe("third");
    installProgram(join(root, "third"), installed);
    expect(asides(root)).toEqual([]);
  });

  it("comes back when an update stopped after it was moved aside", () => {
    const installed = join(root, "dure.exe");
    file(".dure-old-7-100.exe", "older");
    file(".dure-old-7-200.exe", "latest");
    expect(() => installProgram(join(root, "missing"), installed)).toThrow();
    expect(readFileSync(installed, "utf8")).toBe("latest");
    expect(asides(root)).toEqual([]);
  });

  it("stays when the new one can't be read", () => {
    const installed = file("dure.exe", "installed");
    expect(() => installProgram(join(root, "missing"), installed)).toThrow();
    expect(readFileSync(installed, "utf8")).toBe("installed");
  });
});
