import { describe, expect, it } from "vitest";
import { fileTreeContextActions } from "@/lib/files/fileTreeContextActions";

describe("fileTreeContextActions", () => {
  it("opens local directories in a new file-manager window", () => {
    expect(
      fileTreeContextActions({ source: "local", isDirectory: true, platform: "linux" }),
    ).toEqual(["open-directory-window", "reveal"]);
  });

  it("shows a local file where it sits on every platform, and shares it only on macOS", () => {
    expect(
      fileTreeContextActions({ source: "local", isDirectory: false, platform: "macos" }),
    ).toEqual(["reveal", "share"]);
    for (const platform of ["windows", "linux"] as const) {
      expect(
        fileTreeContextActions({ source: "local", isDirectory: false, platform }),
      ).toEqual(["reveal"]);
    }
  });

  it("offers only permanent deletion for SSH paths", () => {
    expect(
      fileTreeContextActions({ source: "ssh", isDirectory: true, platform: "macos" }),
    ).toEqual(["delete-permanently"]);
  });
});
