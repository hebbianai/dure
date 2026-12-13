import { expect, test } from "vitest";
import { iosAppStoreBuildArguments } from "./ios-app-store-build.mjs";
import { parseBuildStorageCommand } from "./run-with-build-storage.mjs";

test("the App Store build asks for its own storage class and passes its arguments on", () => {
  const { kind, command, args } = parseBuildStorageCommand(
    iosAppStoreBuildArguments(["--verbose"]),
  );
  expect(kind).toBe("ios-release");
  expect([command, ...args]).toEqual([
    "corepack", "pnpm", "--dir", "mobile", "tauri", "ios", "build",
    "--export-method", "app-store-connect", "--verbose",
  ]);
});
