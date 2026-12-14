import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  providerLifecycleExtensionLines,
  providerLifecycleExtensionsDependency,
} from "../cli/lib/provider-lifecycle-extensions.mjs";

describe("dure doctor's provider lifecycle extensions", () => {
  it("names where Dure's agy plugin is and the command that takes it out", () => {
    const home = fs.mkdtempSync(path.join(os.tmpdir(), "dure-lifecycle-extensions-"));
    try {
      const absent = providerLifecycleExtensionsDependency({ home });
      expect(absent.ok).toBe(true);
      expect(absent.details).toEqual([{
        provider: "antigravity",
        path: path.join(home, ".gemini/config/plugins/dure-lifecycle-v1"),
        installed: false,
        removeCommand: "agy plugin uninstall dure-lifecycle-v1",
      }]);
      expect(providerLifecycleExtensionLines(absent)).toEqual([]);

      fs.mkdirSync(path.join(home, ".gemini/config/plugins/dure-lifecycle-v1"), { recursive: true });
      const installed = providerLifecycleExtensionsDependency({ home });
      expect(installed.details[0].installed).toBe(true);
      const odd = fs.mkdtempSync(path.join(os.tmpdir(), "dure-lifecycle-extensions-odd-"));
      fs.writeFileSync(path.join(odd, ".gemini"), "not a folder");
      expect(providerLifecycleExtensionsDependency({ home: odd }).details[0].installed).toBe(false);
      fs.rmSync(odd, { recursive: true, force: true });
      expect(providerLifecycleExtensionLines(installed)).toEqual([
        `    antigravity — installed at ${path.join(home, ".gemini/config/plugins/dure-lifecycle-v1")}; ` +
          "remove with: agy plugin uninstall dure-lifecycle-v1 (Dure adds it again when it next starts this provider)",
      ]);
    } finally {
      fs.rmSync(home, { recursive: true, force: true });
    }
  });
});
