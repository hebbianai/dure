import { afterEach, describe, expect, it, vi } from "vitest";
import {
  backendModuleCommand,
  runBackendModuleCommand,
} from "../cli/lib/backend-module-commands.mjs";

afterEach(() => vi.restoreAllMocks());

describe("commands that reach the backend through their own module", () => {
  it("names the command run for itself and for dure help", () => {
    expect(backendModuleCommand("storage", ["reclaim", "--yes"])).toEqual({
      name: "storage",
      args: ["reclaim", "--yes"],
    });
    expect(backendModuleCommand("help", ["claims"])).toEqual({ name: "claims", args: ["--help"] });
    expect(backendModuleCommand("help", ["reservations"])).toEqual({ name: "reservations", args: ["--help"] });
    expect(backendModuleCommand("reserve", ["staging-db", "--for", "15m"])).toEqual({
      name: "reserve",
      args: ["staging-db", "--for", "15m"],
    });
    expect(backendModuleCommand("goal", [])).toEqual({ name: "goal", args: [] });
    expect(backendModuleCommand("help", [])).toBeNull();
    expect(backendModuleCommand("ls", [])).toBeNull();
    expect(backendModuleCommand("toString", [])).toBeNull();
  });

  it("exits 0 after help and 2 on a usage error, before any backend is chosen", async () => {
    const written = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const resolveBackend = vi.fn();
    expect(
      await runBackendModuleCommand(backendModuleCommand("help", ["goal"]), { resolveBackend }),
    ).toBe(0);
    expect(written.mock.calls[0][0]).toMatch(/^dure goal/u);
    const errors = [];
    expect(
      await runBackendModuleCommand(
        backendModuleCommand("storage", ["--bogus"]),
        { resolveBackend },
        (text) => errors.push(text),
      ),
    ).toBe(2);
    expect(errors[0]).toMatch(/^Unknown option --bogus for dure storage\./u);
    expect(resolveBackend).not.toHaveBeenCalled();
  });
});
