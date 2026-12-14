import fs from "node:fs";
import { prepareHookExtension } from "./managed-hook-extension.mjs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// This versioned plugin is shared by Dure channels. Each launch selects its
// own reporter, so installing another channel cannot redirect a running
// session, and agy started outside Dure runs it as a no-op. agy loads an
// enabled plugin from ~/.gemini/config/plugins and runs a plugin hook from
// the plugin's directory.
const name = "dure-lifecycle-v1";
const handler = [{
  type: "command", timeout: 5,
  command: 'if [ -n "$DURE_ANTIGRAVITY_HOOK_PATH" ]; then exec node "$DURE_ANTIGRAVITY_HOOK_PATH"; else printf "{}"; fi',
}];
const hooks = {
  "dure-lifecycle": {
    enabled: true,
    PreInvocation: handler,
    PostToolUse: [{ matcher: "*", hooks: handler }],
    Stop: handler,
  },
};
const files = {
  "plugin.json": JSON.stringify({
    name, version: "1.0.0",
    description: "Tells Dure when an agy session Dure started works and finishes a turn. Does nothing outside Dure.",
  }),
  "hooks.json": JSON.stringify(hooks),
};

export function prepareAntigravityPlugin(directory, environment = process.env) {
  const home = environment.HOME || os.homedir();
  if (!path.isAbsolute(home)) throw new Error("Antigravity home must be absolute");
  prepareHookExtension(directory, path.join(home, ".gemini", "config", "plugins"), files);
  return path.join(directory, "managed-antigravity-hook.mjs");
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  try { process.stdout.write(prepareAntigravityPlugin(path.dirname(fileURLToPath(import.meta.url)))); }
  catch (error) {
    process.stderr.write(`Dure Antigravity launch refused: ${error.message}\n`);
    process.exitCode = 1;
  }
}
