import { describe, expect, it } from "vitest";
import { startableCommand } from "./startable-command.mjs";

const COREPACK = { command: "corepack", args: ["pnpm", "exec", "vitest"] };

describe("startableCommand", () => {
  it("starts a command as it is outside Windows", () => {
    for (const platform of ["darwin", "linux"]) {
      expect(startableCommand(COREPACK, { platform, environment: {} })).toEqual(COREPACK);
    }
  });

  it("starts corepack through the command interpreter on Windows", () => {
    expect(
      startableCommand(COREPACK, { platform: "win32", environment: { ComSpec: "C:\\cmd.exe" } }),
    ).toEqual({
      command: "C:\\cmd.exe",
      args: ["/d", "/s", "/c", "corepack", "pnpm", "exec", "vitest"],
    });
    expect(
      startableCommand(COREPACK, { platform: "win32", environment: { COMSPEC: "D:\\cmd.exe" } })
        .command,
    ).toBe("D:\\cmd.exe");
    expect(startableCommand(COREPACK, { platform: "win32", environment: {} }).command).toBe(
      "cmd.exe",
    );
  });

  it("starts an executable as it is on Windows", () => {
    const node = { command: "C:\\node\\node.exe", args: ["scripts/x.mjs"] };
    expect(startableCommand(node, { platform: "win32", environment: {} })).toEqual(node);
  });
});
