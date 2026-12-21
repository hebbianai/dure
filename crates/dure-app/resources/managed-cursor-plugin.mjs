import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { prepareHookExtension } from "./managed-hook-extension.mjs";

// A launch-local plugin: no Cursor configuration or repository files change.
// The launcher selects its reporter, so another channel cannot redirect it.
const name = "dure-lifecycle-v1";
const command = 'if [ -n "${DURE_CURSOR_HOOK_PATH:-}" ]; then exec node "$DURE_CURSOR_HOOK_PATH"; else printf "{}"; fi';
const hooks = Object.fromEntries(["sessionStart", "beforeSubmitPrompt", "stop"]
  .map((event) => [event, [{ command, timeout: 3 }]]));
const files = {
  ".cursor-plugin/plugin.json": JSON.stringify({
    name, version: "1.0.0", description: "Reports the lifecycle of Cursor terminals started by Dure.",
    hooks: "./hooks/hooks.json",
  }),
  "hooks/hooks.json": JSON.stringify({ version: 1, hooks }),
};

export function prepareCursorPlugin(directory) {
  const plugins = path.join(directory, "cursor-plugins");
  prepareHookExtension(directory, plugins, files, name);
  return path.join(plugins, name);
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  try {
    let help;
    try {
      help = execFileSync(process.argv[2], ["--help"], {
        encoding: "utf8", timeout: 3000, maxBuffer: 128 * 1024, stdio: ["ignore", "pipe", "pipe"],
      });
    } catch {
      throw new Error("CLI plugin support could not be checked");
    }
    if (!/^\s+--plugin-dir(?:\s|=|$)/mu.test(help)) {
      throw new Error("CLI does not advertise --plugin-dir");
    }
    process.stdout.write(prepareCursorPlugin(path.dirname(fileURLToPath(import.meta.url))));
  }
  catch (error) {
    process.stderr.write(`Dure Cursor lifecycle unavailable: ${error.message}\n`);
    process.exitCode = 1;
  }
}
