import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  LIFECYCLE_EXTENSION_LOCATIONS,
  providerLifecycleExtensionLines,
  providerLifecycleExtensionsDependency,
} from "../cli/lib/provider-lifecycle-extensions.mjs";

const resources = fileURLToPath(new URL("../crates/dure-app/resources/", import.meta.url));

describe("dure doctor's provider lifecycle extensions", () => {
  it("includes both Gemini versions in cleanup without offering an installation in doctor", () => {
    const home = fs.mkdtempSync(path.join(os.tmpdir(), "dure-gemini-extensions-"));
    try {
      for (const name of ["dure-lifecycle-v1", "dure-lifecycle-v2"]) {
        const location = `.gemini/extensions/${name}`;
        expect(LIFECYCLE_EXTENSION_LOCATIONS).toContain(location);
        fs.mkdirSync(path.join(home, location), { recursive: true });
      }
      const dependency = providerLifecycleExtensionsDependency({ home, controlDirectory: null });
      expect(providerLifecycleExtensionLines(dependency)).toEqual([]);
    } finally {
      fs.rmSync(home, { recursive: true, force: true });
    }
  });

  it("names each version of Dure's agy plugin and the provider's command when no Dure app is here", () => {
    const home = fs.mkdtempSync(path.join(os.tmpdir(), "dure-lifecycle-extensions-"));
    const plugin = (name) => path.join(home, `.gemini/config/plugins/${name}`);
    try {
      const absent = providerLifecycleExtensionsDependency({ home, controlDirectory: path.join(home, "no-app") });
      expect(absent.ok).toBe(true);
      expect(absent.details).toEqual([
        "dure-lifecycle-v2", "dure-inbox-v2", "dure-inbox-read-v2",
        "dure-inbox-v1", "dure-inbox-read-v1", "dure-orchestration-v1", "dure-lifecycle-v1",
      ].map((name) => ({
        provider: "antigravity",
        name,
        path: plugin(name),
        installed: false,
        removeCommand: `agy plugin uninstall ${name}`,
      })));
      expect(providerLifecycleExtensionLines(absent)).toEqual([]);

      fs.mkdirSync(plugin("dure-lifecycle-v2"), { recursive: true });
      const installed = providerLifecycleExtensionsDependency({ home, controlDirectory: null });
      expect(installed.details.map((detail) => detail.installed)).toEqual([true, false, false, false, false, false, false]);
      const odd = fs.mkdtempSync(path.join(os.tmpdir(), "dure-lifecycle-extensions-odd-"));
      fs.writeFileSync(path.join(odd, ".gemini"), "not a folder");
      expect(providerLifecycleExtensionsDependency({ home: odd, controlDirectory: null }).details.some((detail) => detail.installed)).toBe(false);
      fs.rmSync(odd, { recursive: true, force: true });
      expect(providerLifecycleExtensionLines(installed)).toEqual([
        `    antigravity plugin dure-lifecycle-v2 — installed at ${plugin("dure-lifecycle-v2")}; ` +
          "remove with: agy plugin uninstall dure-lifecycle-v2 (Dure adds it again when it next starts this provider)",
        // What the plugins can't do, said beside them.
        "      Without Dure's stable CLI on this computer, agy gets no inbox server plugin and shows no error, " +
          "and tracked messages to agy agents are not available.",
        "      If the Dure install is deleted by hand, agy shows one server that fails to start until Dure's " +
          "next agy launch removes that plugin.",
      ]);
      // An older Dure's first version, beside it, is listed too.
      fs.mkdirSync(plugin("dure-lifecycle-v1"), { recursive: true });
      expect(providerLifecycleExtensionLines(providerLifecycleExtensionsDependency({ home, controlDirectory: null })))
        .toHaveLength(4);
    } finally {
      fs.rmSync(home, { recursive: true, force: true });
    }
  });

  it("prints the channel installer's removal, which removes every plugin Dure wrote when run as printed", async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-lifecycle-remove-"));
    try {
      const home = path.join(root, "home");
      // A channel folder whose path needs quoting, as the app writes it.
      const control = path.join(root, "channel 'dev'");
      fs.mkdirSync(home, { mode: 0o700 });
      fs.mkdirSync(control, { mode: 0o700 });
      // Dure's runtime, where the stable channel's CLI keeps it.
      const installRoot = path.join(home, ".local/share/hebbian-ide-cli");
      fs.mkdirSync(path.join(installRoot, "versions/build-1/bin"), { recursive: true, mode: 0o755 });
      fs.copyFileSync(process.execPath, path.join(installRoot, "versions/build-1/bin/node"), fs.constants.COPYFILE_FICLONE);
      fs.chmodSync(path.join(installRoot, "versions/build-1/bin/node"), 0o755);
      fs.writeFileSync(
        path.join(installRoot, "versions/build-1/bin/dure-control-plane"),
        "#!/bin/sh\nprintf '       dure-control-plane mcp-stdio-relay --launch-env <VAR> [--fallback-env <VAR>]\\n' >&2\nexit 2\n",
        { mode: 0o755 },
      );
      fs.symlinkSync("versions/build-1", path.join(installRoot, "current"));
      for (const file of ["managed-antigravity-plugin.mjs", "managed-antigravity-mcp.mjs", "managed-antigravity-inbox-read.mjs",
        "managed-hook-extension.mjs", "managed-antigravity-hook.mjs", "managed-hook-report.mjs"]) {
        fs.copyFileSync(path.join(resources, file), path.join(control, file));
      }
      const installer = path.join(control, "managed-antigravity-plugin.mjs");
      const install = spawnSync(process.execPath, [installer], { env: { HOME: home }, encoding: "utf8" });
      expect(install.status, install.stderr).toBe(0);
      const { prepareHookExtension } = await import("../crates/dure-app/resources/managed-hook-extension.mjs");
      const handler = [{ type: "command", timeout: 5,
        command: 'if [ -n "$DURE_ANTIGRAVITY_HOOK_PATH" ]; then exec node "$DURE_ANTIGRAVITY_HOOK_PATH"; else printf "{}"; fi' }];
      prepareHookExtension(control, path.join(home, ".gemini/config/plugins"), {
        "plugin.json": JSON.stringify({ name: "dure-lifecycle-v1", version: "1.0.0",
          description: "Tells Dure when an agy session Dure started works and finishes a turn. Does nothing outside Dure." }),
        "hooks.json": JSON.stringify({ "dure-lifecycle": { enabled: true, PreInvocation: handler,
          PostToolUse: [{ matcher: "*", hooks: handler }], Stop: handler } }),
      }, "dure-lifecycle-v1");

      const dependency = providerLifecycleExtensionsDependency({ home, controlDirectory: control });
      // The retired server names are not installed on a fresh v2 setup.
      expect(dependency.details.map((detail) => detail.installed)).toEqual([true, true, true, false, false, false, true]);
      const [command] = new Set(dependency.details.map((detail) => detail.removeCommand));
      expect(command).toBe(`node '${root}/channel '"'"'dev'"'"'/managed-antigravity-plugin.mjs' --remove`);
      const removed = spawnSync("/bin/sh", ["-c", command],
        { env: { HOME: home, PATH: `${path.dirname(process.execPath)}:/usr/bin:/bin` }, encoding: "utf8" });
      expect([removed.status, removed.stdout])
        .toEqual([0, "Removed dure-lifecycle-v2, dure-inbox-v2, dure-inbox-read-v2, dure-lifecycle-v1\n"]);
      expect(fs.readdirSync(path.join(home, ".gemini/config/plugins"))).toEqual([]);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
