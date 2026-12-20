import { spawn } from "node:child_process";
import { once } from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, test } from "vitest";
import { processesCarrying, removeBackendAliases, stopDisposableRoot } from "./disposable-root-processes.mjs";

const folders = [];
const temporary = () => {
  const folder = fs.mkdtempSync(path.join(os.tmpdir(), "disposable-root-"));
  folders.push(folder);
  return folder;
};
afterEach(() => {
  for (const folder of folders.splice(0)) fs.rmSync(folder, { recursive: true, force: true });
});

describe("a disposable root's processes", () => {
  test.skipIf(process.platform !== "linux")("are found by the mark only they carry, and stopped", async () => {
    const root = temporary();
    const mark = `QA_DISPOSABLE_ROOT=${root}`;
    const child = spawn("sleep", ["30"], { env: { ...process.env, QA_DISPOSABLE_ROOT: root }, stdio: "ignore" });
    const other = spawn("sleep", ["30"], { env: { ...process.env, QA_DISPOSABLE_ROOT: `${root}-other` }, stdio: "ignore" });
    try {
      await Promise.all([once(child, "spawn"), once(other, "spawn")]);
      expect(processesCarrying([mark])).toEqual([child.pid]);
      const exited = once(child, "exit");
      await stopDisposableRoot({ root, dureHome: path.join(root, "home", ".dure"), marks: [mark], settleMs: 100 });
      await exited;
      expect(processesCarrying([mark])).toEqual([]);
      expect(other.exitCode).toBeNull();
    } finally {
      child.kill("SIGKILL");
      other.kill("SIGKILL");
    }
  });

  test("lose only the backend aliases that point into the root", () => {
    const root = temporary();
    const aliases = temporary();
    fs.symlinkSync(path.join(root, "home", ".dure", "backend"), path.join(aliases, "ours"));
    fs.symlinkSync(path.join(`${root}-other`, "backend"), path.join(aliases, "theirs"));
    fs.writeFileSync(path.join(aliases, "file"), "");
    removeBackendAliases(root, aliases);
    expect(fs.readdirSync(aliases).sort()).toEqual(["file", "theirs"]);
  });
});
