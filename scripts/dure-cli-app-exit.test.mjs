import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { formatAppExitLines, inspectAppExit } from "../cli/lib/app-exit-record.mjs";
import { createDiagnosticReport, formatDiagnosticReport } from "../cli/lib/runtime-diagnostics.mjs";

const temporaryDirectories = [];

afterEach(() => {
  for (const directory of temporaryDirectories.splice(0)) {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

const EXITED_AT = Date.UTC(2026, 11, 7, 21, 39, 34);

function controlDirectory(record, mode = 0o600) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "dure-app-exit-"));
  temporaryDirectories.push(directory);
  if (record) {
    const file = path.join(directory, "app-exit.json");
    fs.writeFileSync(file, JSON.stringify({
      schemaVersion: 1, processId: 42, packageVersion: "0.2.99", exitedAtMs: EXITED_AT, ...record,
    }), { mode });
    fs.chmodSync(file, mode);
  }
  return directory;
}

const stale = { state: "stale_descriptor", processId: 42 };
const gone = () => false;

describe("app exit record", () => {
  it("names the process that asked the app to quit and what started it", () => {
    const lastExit = inspectAppExit({
      controlDirectory: controlDirectory({
        cause: "quit_requested",
        requestedBy: [
          { processId: 900, name: "osascript" },
          { processId: 800, name: "zsh" },
          { processId: 700, name: "hmux-runtime" },
        ],
      }),
      app: stale,
      isAlive: gone,
    });

    expect(lastExit).toMatchObject({ cause: "quit_requested", processId: 42, exitedAtMs: EXITED_AT });
    expect(formatAppExitLines(lastExit)).toEqual([
      "  last_exit: quit on request from osascript (pid 900), started by zsh (pid 800), hmux-runtime (pid 700) at 2026-12-07T21:39:34.000Z (version 0.2.99, pid 42)",
    ]);
  });

  it.each([
    ["quit", "quit in the app"],
    ["restart", "restarted itself"],
    ["windows_closed", "closed its last window"],
    ["quit_requested", "quit on request from the system or an unknown process"],
  ])("describes a %s exit", (cause, words) => {
    const lastExit = inspectAppExit({ controlDirectory: controlDirectory({ cause }), app: stale, isAlive: gone });
    expect(formatAppExitLines(lastExit)[0]).toContain(`last_exit: ${words} at `);
  });

  it("says when the app that last ran left no record", () => {
    const lastExit = inspectAppExit({
      controlDirectory: controlDirectory({ cause: "restart", processId: 41 }), app: stale, isAlive: gone,
    });
    expect(lastExit).toMatchObject({ cause: "unrecorded", processId: 42, exitedAtMs: null });
    expect(formatAppExitLines(lastExit)[0]).toContain("ended without an exit record");
  });

  it("keeps the previous exit while a newer app runs", () => {
    const lastExit = inspectAppExit({
      controlDirectory: controlDirectory({ cause: "restart", processId: 41 }),
      app: { state: "running", processId: 42 },
      isAlive: () => true,
    });
    expect(lastExit).toMatchObject({ cause: "restart", processId: 41 });
  });

  it("ignores records it cannot trust", () => {
    const app = { state: "not_running" };
    expect(inspectAppExit({ controlDirectory: controlDirectory(), app })).toBeNull();
    expect(inspectAppExit({ controlDirectory: controlDirectory({ cause: "other" }), app })).toBeNull();
    expect(formatAppExitLines(null)).toEqual(["  last_exit: none recorded"]);
  });

  it.skipIf(process.platform === "win32")("ignores a record other users can read", () => {
    expect(inspectAppExit({
      controlDirectory: controlDirectory({ cause: "quit" }, 0o644), app: { state: "not_running" },
    })).toBeNull();
  });

  it("appears in the app section of the diagnostics report", () => {
    const lastExit = inspectAppExit({ controlDirectory: controlDirectory({ cause: "quit" }), app: stale, isAlive: gone });
    const report = createDiagnosticReport({
      cli: { pathMatchesCurrent: true },
      app: { ...stale, compatibility: { state: "unavailable", mode: null }, lastExit },
      hmux: { compatible: true },
    });
    expect(report.app.lastExit).toEqual(lastExit);
    const text = formatDiagnosticReport(report);
    expect(text.indexOf("  last_exit: quit in the app")).toBeGreaterThan(text.indexOf("app:"));
    expect(text.indexOf("  last_exit: quit in the app")).toBeLessThan(text.indexOf("webview:"));
  });
});
