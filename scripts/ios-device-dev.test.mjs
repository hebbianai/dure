import assert from "node:assert/strict";
import { test } from "vitest";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  builtApplication,
  refuseSigningOverride,
  SIGNING_OVERRIDE,
  selectPhysicalDevice,
  scrubTauriEnvironment,
} from "./ios-device-dev.mjs";

test("selects the only available physical iPhone", () => {
  const selected = selectPhysicalDevice([
    {
      name: "Simulator",
      identifier: "sim",
      platform: "com.apple.platform.iphonesimulator",
      available: true,
      simulator: true,
    },
    {
      name: "Old phone",
      identifier: "old",
      platform: "com.apple.platform.iphoneos",
      available: false,
      simulator: false,
    },
    {
      name: "Phone",
      identifier: "device-1",
      platform: "com.apple.platform.iphoneos",
      available: true,
      simulator: false,
    },
  ]);

  assert.equal(selected.identifier, "device-1");
});

test("removes desktop Tauri configuration from the mobile build", () => {
  const clean = scrubTauriEnvironment({
    PATH: "/bin",
    TAURI_CONFIG: '{"identifier":"desktop"}',
    TAURI_ENV_TARGET_TRIPLE: "aarch64-apple-darwin",
  });

  assert.deepEqual(clean, { PATH: "/bin" });
});

test("finds the archive's one app bundle whatever productName calls it", () => {
  assert.equal(
    builtApplication("/archive/Products/Applications", ["Dure.app", ".DS_Store"]),
    "/archive/Products/Applications/Dure.app",
  );
  assert.throws(
    () => builtApplication("/archive/Products/Applications", []),
    /found 0: none/,
  );
  assert.throws(
    () => builtApplication("/archive/Products/Applications", ["A.app", "B.app"]),
    /found 2: A.app, B.app/,
  );
});

test("Dure's own builds refuse to run beside a signing override", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "ios-signing-override-"));
  try {
    refuseSigningOverride(root);
    fs.mkdirSync(path.dirname(path.join(root, SIGNING_OVERRIDE)), { recursive: true });
    fs.writeFileSync(path.join(root, SIGNING_OVERRIDE), "DURE_DEVELOPMENT_TEAM = ABCDE12345\n");
    assert.throws(() => refuseSigningOverride(root), /Signing\.local\.xcconfig signs the notification service extension for another team/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
