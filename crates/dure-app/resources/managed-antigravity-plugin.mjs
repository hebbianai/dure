import fs from "node:fs";
import { prepareHookExtension } from "./managed-hook-extension.mjs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// This versioned plugin is shared by Dure channels. Each launch selects its
// own reporter, so installing another channel cannot redirect a running
// session, and agy started outside Dure runs it as a no-op. agy loads an
// enabled plugin from <folder>/config/plugins, where the folder is
// ~/.gemini or, on a Dure account, the one the launcher passes, and runs a
// plugin hook from the plugin's directory.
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

export function prepareAntigravityPlugin(directory, environment = process.env, folder = undefined) {
  const home = environment.HOME || os.homedir();
  const agy = folder ?? path.join(home, ".gemini");
  if (!path.isAbsolute(agy)) throw new Error("Antigravity folder must be absolute");
  prepareHookExtension(directory, path.join(agy, "config", "plugins"), files);
  return path.join(directory, "managed-antigravity-hook.mjs");
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  try {
    process.stdout.write(prepareAntigravityPlugin(path.dirname(fileURLToPath(import.meta.url)), process.env, process.argv[2]));
  }
  catch (error) {
    process.stderr.write(`Dure Antigravity launch refused: ${error.message}\n`);
    process.exitCode = 1;
  }
}
