import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { prepareHookExtension } from "./managed-hook-extension.mjs";
import { managedOrchestrationLaunch } from "./managed-orchestration-launch.mjs";

// A launch-local plugin: no Cursor configuration or repository files change.
// The launcher selects its reporter, so another channel cannot redirect it.
const name = "dure-lifecycle-v2";
const command = 'if [ -n "${DURE_CURSOR_HOOK_V2_PATH:-}" ]; then exec node "$DURE_CURSOR_HOOK_V2_PATH"; else printf "{}"; fi';
const hooks = Object.fromEntries(["sessionStart", "beforeSubmitPrompt", "stop"]
  .map((event) => [event, [{ command, timeout: 3 }]]));
const files = {
  ".cursor-plugin/plugin.json": JSON.stringify({
    name, version: "2.0.0", description: "Reports the lifecycle of Cursor terminals started by Dure.",
    hooks: "./hooks/hooks.json",
  }),
  "hooks/hooks.json": JSON.stringify({ version: 1, hooks }),
};

export function prepareCursorPlugin(directory, environment = process.env) {
  const plugins = path.join(directory, "cursor-plugins");
  const launch = managedOrchestrationLaunch("DURE_CURSOR_ORCHESTRATION", environment);
  let selected = files;
  let folder = name;
  if (launch) {
    const mcp = JSON.stringify({ mcpServers: { "dure-orchestration": launch.mcp } });
    // A channel update may select different immutable server files. Keep
    // each published tree intact, with a stable plugin/tool namespace.
    folder = `dure-orchestration-v1-${createHash("sha256").update(mcp).digest("hex").slice(0, 16)}`;
    selected = {
      ".cursor-plugin/plugin.json": JSON.stringify({
        name: "dure-orchestration-v1", version: "1.0.0",
        description: "Connects Cursor terminals started by Dure to their lifecycle and Work inbox.",
        hooks: "./hooks/hooks.json", mcpServers: "./mcp.json",
      }),
      "hooks/hooks.json": JSON.stringify({ version: 1, hooks: {
        ...hooks, sessionStart: [{ command, timeout: 30 }],
      } }),
      "mcp.json": mcp,
    };
  }
  prepareHookExtension(directory, plugins, selected, folder);
  return path.join(plugins, folder);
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
