import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { holdingClaudeFile } from "../cli/lib/account-overlay-lock.mjs";

// The rule by which Dure takes Claude's own lock on a `.claude.json`. The app
// and the backend (crates/dure-app/provider-profile/src/claude_file_lock.rs)
// run the same rows.
const rule = JSON.parse(
  fs.readFileSync(new URL("../crates/dure-app/provider-profile/testdata/claude-file-lock.json", import.meta.url), "utf8"),
);
const roots = [];

afterEach(() => {
  vi.restoreAllMocks();
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

function home() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-lock-"));
  roots.push(root);
  return { file: path.join(root, ".claude.json"), lock: path.join(root, rule.lock) };
}

describe("Claude's lock on its own file", () => {
  it.each(rule.cases.map((entry) => [entry.name, entry]))("%s", async (_name, { found, takes, waits = true }) => {
    const { file, lock } = home();
    let gone;
    if (found) {
      fs.mkdirSync(lock);
      const touched = new Date(Date.now() - found.ageMs);
      fs.utimesSync(lock, touched, touched);
    }
    if (found?.goneAfterMs) {
      const remove = `setTimeout(() => fs.rmdirSync(process.argv[1]), ${found.goneAfterMs})`;
      gone = new Promise((resolve) => spawn(process.execPath, ["-e", remove, lock]).once("exit", resolve));
    }
    const held = () => holdingClaudeFile({ file, timeoutMs: found?.goneAfterMs || !waits ? 10_000 : 50 }, () => fs.existsSync(lock));
    if (takes) expect(held()).toBe(true);
    else expect(held).toThrow(waits ? /is busy/ : `delete the folder ${lock}, then try again`);
    expect(fs.existsSync(lock)).toBe(!takes);
    await gone;
  }, 20_000);

  it("waits as long as the app does", () => {
    const { file, lock } = home();
    fs.mkdirSync(lock);
    const start = Date.now();
    let now = start;
    vi.spyOn(Date, "now").mockImplementation(() => now);
    vi.spyOn(Atomics, "wait").mockImplementation((_array, _index, _value, wait) => {
      now += wait;
      fs.utimesSync(lock, new Date(now), new Date(now)); // a Claude still holds it
      return "timed-out";
    });
    expect(() => holdingClaudeFile({ file }, () => {})).toThrow(/is busy/);
    expect(now - start).toBe(rule.waitMs);
  });

  it("takes a lock as left behind when the app does", () => {
    const { file, lock } = home();
    fs.mkdirSync(lock);
    const touched = 1_700_000_000_000;
    fs.utimesSync(lock, new Date(touched), new Date(touched));
    const now = vi.spyOn(Date, "now");
    const taking = (age) => () => {
      now.mockReturnValue(touched + age);
      holdingClaudeFile({ file, timeoutMs: 0 }, () => {});
    };
    expect(taking(rule.leftBehindMs - 1)).toThrow(/is busy/);
    expect(taking(rule.leftBehindMs)).toThrow(/left Claude's lock behind/);
  });

  it("gives the lock back when the work fails, and leaves one another process made since", () => {
    const { file, lock } = home();
    expect(() => holdingClaudeFile({ file }, () => { throw new Error("full disk"); })).toThrow("full disk");
    expect(fs.existsSync(lock)).toBe(false);
    holdingClaudeFile({ file }, () => {
      fs.rmdirSync(lock);
      fs.mkdirSync(lock);
      fs.utimesSync(lock, 1, 1);
    });
    expect(fs.existsSync(lock)).toBe(true);
  });
});
