import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, it, vi } from "vitest";
import { environmentDoctorLines } from "../cli/lib/environment-doctor-lines.mjs";
import { installWindowsCliPath, windowsCliPathProblem } from "../cli/lib/windows-cli-path.mjs";

const home = "C:\\Users\\Pat";
const bin = "C:\\Program Files\\Dure\\resources\\dure-cli\\versions\\1.0.0+a\\bin";
const app = { home, channel: "stable", platform: "win32", environment: {}, node: bin + "\\node.exe" };

it("only the installed stable Windows app asks its own companion to add the command", () => {
  const run = vi.fn(() => ({ status: 0 }));
  for (const other of [
    { platform: "darwin" }, { platform: "linux" }, { channel: "dev-local" }, { channel: "test" },
    { environment: { NODE_ENV: "test" } }, { environment: { VITEST: "true" } },
    { node: "C:\\server\\bin\\node.exe" },
  ]) installWindowsCliPath({ ...app, ...other, run });
  expect(run).not.toHaveBeenCalled();
  installWindowsCliPath({ ...app, run });
  expect(run).toHaveBeenCalledExactlyOnceWith(bin + "\\dure-control-plane.exe",
    ["windows-cli-path", "install", home], expect.objectContaining({ windowsHide: true, timeout: expect.any(Number) }));
  expect(() => installWindowsCliPath({ ...app, run: () => ({ status: 1 }) })).not.toThrow();
});

it("doctor names the folder once when the installed command has no PATH receipt", () => {
  const profile = mkdtempSync(join(tmpdir(), "dure-path-"));
  try {
    const root = join(profile, ".local", "share", "hebbian-ide-cli");
    const commands = join(root, "current", "commands");
    const check = (channel = "stable", platform = "win32") => windowsCliPathProblem({ home: profile, channel, platform });
    expect(check()).toEqual([]);
    mkdirSync(commands, { recursive: true });
    writeFileSync(join(commands, "dure.exe"), "");
    expect(check("dev-local")).toEqual([]);
    expect(check("stable", "linux")).toEqual([]);
    expect(environmentDoctorLines({ dependencies: check() })).toEqual([
      expect.stringContaining(`Dure could not update your user PATH, so add ${commands} to it.`),
    ]);
    mkdirSync(join(root, "bin"));
    writeFileSync(join(root, "bin", ".windows-cli-path"), "added");
    expect(check()).toEqual([]);
  } finally {
    rmSync(profile, { recursive: true, force: true });
  }
});
