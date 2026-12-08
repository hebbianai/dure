import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { formatAppExitLines, inspectAppExit } from "../cli/lib/app-run-record.mjs";
import { createDiagnosticReport, formatDiagnosticReport } from "../cli/lib/runtime-diagnostics.mjs";

const temporaryDirectories = [];

afterEach(() => {
  for (const directory of temporaryDirectories.splice(0)) {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

// `src-tauri/src/app_run_record.rs` writes exactly these shapes.
const { fileName, runs, exits } = JSON.parse(
  fs.readFileSync(new URL("../src-tauri/tests/fixtures/app-runs-v1.json", import.meta.url), "utf8"),
);
const [quit, restart, , quitRequested] = exits;
const { latest } = runs;

function controlDirectory(record, mode = 0o600) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "dure-app-exit-"));
  temporaryDirectories.push(directory);
  if (record) {
    const file = path.join(directory, fileName);
    fs.writeFileSync(file, JSON.stringify(record), { mode });
    fs.chmodSync(file, mode);
  }
  return directory;
}

function inspect(record, { app = { state: "not_running" }, alive = [], bootedAtMs = 0, mode } = {}) {
  return inspectAppExit({
    controlDirectory: controlDirectory(record && { ...runs, previous: null, ...record }, mode),
    app,
    isAlive: (pid) => alive.includes(pid),
    bootedAtMs,
  });
}

describe("app run record", () => {
  it("reads the file the app writes as it is", () => {
    const lastExit = inspectAppExit({
      controlDirectory: controlDirectory(runs), app: { state: "running", processId: latest.processId },
    });
    expect(lastExit).toEqual({
      processId: 41,
      packageVersion: "0.2.98",
      startedAtMs: 1796670000000,
      cause: "restart",
      exitedAtMs: 1796675999000,
      requestedBy: [],
    });
  });

  it.each([
    [0, "quit in the app"],
    [1, "restarted itself"],
    [2, "closed its last window"],
    [3, "quit on request from osascript (pid 900), started by zsh (pid 800)"],
  ])("describes exit %i the app writes", (index, words) => {
    const lastExit = inspect({ latest: { ...latest, exit: exits[index] } });
    expect(formatAppExitLines(lastExit)).toEqual([
      `  last_exit: ${words} at 2026-12-07T21:39:34.000Z (version 0.2.99, pid 42)`,
    ]);
  });

  it("says so when nobody is named as having asked", () => {
    const { requestedBy: _, ...unnamed } = quitRequested;
    const lastExit = inspect({ latest: { ...latest, exit: unnamed } });
    expect(formatAppExitLines(lastExit)[0]).toContain("quit on request from the system or an unknown process at ");
  });

  it("reports a quit before the app published its descriptor", () => {
    const lastExit = inspect(
      { latest: { ...latest, processId: 43, exit: quit }, previous: { ...latest, exit: restart } },
      { app: { state: "stale_descriptor", processId: 42 } },
    );
    expect(lastExit).toMatchObject({ cause: "quit", processId: 43 });
  });

  it("says when the latest run ended without an exit", () => {
    const lastExit = inspect({ latest, previous: { ...latest, processId: 41, exit: quit } });
    expect(lastExit).toMatchObject({ cause: "unrecorded", processId: 42, exitedAtMs: null });
    expect(formatAppExitLines(lastExit)).toEqual([
      "  last_exit: ended without an exit record (it was killed, crashed or lost power); started 2026-12-07T20:40:00.000Z (version 0.2.99, pid 42)",
    ]);
  });

  it("reports the run before the one that is going, also when that one was killed", () => {
    const going = { ...latest, processId: 43 };
    const restarted = { latest: going, previous: { ...latest, exit: restart } };
    expect(inspect(restarted, { alive: [43] })).toMatchObject({ cause: "restart", processId: 42 });
    expect(inspect({ latest: going, previous: latest }, { alive: [43] })).toMatchObject({
      cause: "unrecorded",
      processId: 42,
    });
    expect(inspect({ latest: going }, { alive: [43] })).toBeNull();
  });

  it("does not take a process that reuses the id after a reboot for the app", () => {
    const record = { latest, previous: { ...latest, processId: 41, exit: quit } };
    const rebooted = { alive: [42], bootedAtMs: latest.startedAtMs + 1 };
    expect(inspect(record, rebooted)).toMatchObject({ cause: "unrecorded", processId: 42 });
    expect(inspect(record, { ...rebooted, app: { state: "running", processId: 42 } })).toMatchObject({
      cause: "quit",
      processId: 41,
    });
  });

  it("ignores records it cannot trust", () => {
    expect(inspect()).toBeNull();
    expect(inspect({ schemaVersion: 2, latest: { ...latest, exit: quit } })).toBeNull();
    expect(inspect({ latest: { ...latest, exit: { ...quit, cause: "other" } } })).toBeNull();
    expect(inspect({ latest: { ...latest, exit: { ...quit, atMs: 9e15 } } })).toBeNull();
    expect(formatAppExitLines(null)).toEqual(["  last_exit: none recorded"]);
  });

  it.skipIf(process.platform === "win32")("ignores a record other users can read", () => {
    expect(inspect({ latest: { ...latest, exit: quit } }, { mode: 0o644 })).toBeNull();
  });

  it("reads a record on Windows, where every file looks open to all", () => {
    const platform = vi.spyOn(process, "platform", "get").mockReturnValue("win32");
    try {
      expect(inspect({ latest: { ...latest, exit: quit } }, { mode: 0o666 })).toMatchObject({ cause: "quit" });
    } finally {
      platform.mockRestore();
    }
  });

  it("appears in the app section of the diagnostics report", () => {
    const lastExit = inspect({ latest: { ...latest, exit: quit } });
    const report = createDiagnosticReport({
      cli: { pathMatchesCurrent: true },
      app: { state: "not_running", compatibility: { state: "unavailable", mode: null }, lastExit },
      hmux: { compatible: true },
    });
    expect(report.app.lastExit).toEqual(lastExit);
    const text = formatDiagnosticReport(report);
    expect(text.indexOf("  last_exit: quit in the app")).toBeGreaterThan(text.indexOf("app:"));
    expect(text.indexOf("  last_exit: quit in the app")).toBeLessThan(text.indexOf("webview:"));
  });
});
