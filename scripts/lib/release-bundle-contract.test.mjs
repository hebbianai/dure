import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { expect, test } from "vitest";
import { requireHmuxPrograms } from "./release-bundle-contract.mjs";

test.skipIf(process.platform === "win32")("a release bundle's Hmux programs are files or links that lead to one", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-bundle-"));
  try {
    const macos = path.join(root, "MacOS");
    const payload = path.join(root, "Resources");
    fs.mkdirSync(macos);
    fs.mkdirSync(payload);
    const program = (directory, name) => fs.writeFileSync(path.join(directory, name), "#!/bin/sh\n", { mode: 0o755 });
    program(macos, "hmux");
    program(payload, "hmux-runtime");
    fs.symlinkSync("../Resources/hmux-runtime", path.join(macos, "hmux-runtime"));
    expect(() => requireHmuxPrograms(macos)).not.toThrow();
    fs.chmodSync(path.join(payload, "hmux-runtime"), 0o644);
    expect(() => requireHmuxPrograms(macos)).toThrow(/release_bundle_program_missing: .*hmux-runtime/);
    fs.rmSync(path.join(payload, "hmux-runtime"));
    expect(() => requireHmuxPrograms(macos)).toThrow(/release_bundle_program_missing: .*hmux-runtime/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
