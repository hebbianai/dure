import fs from "node:fs";
import { prepareHookExtension, windowsHookArguments, windowsHookEnvironment } from "./managed-hook-extension.mjs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// This versioned extension is shared by Dure channels. Each launch selects its
// own reporter, so installing another channel cannot redirect a running session.
const windows = process.platform === "win32";
const name = windows ? "dure-lifecycle-windows-v1" : "dure-lifecycle-v1";
// Keep exec on Unix. The reporter identifies the Qwen process by its parent PID.
const command = windows ? "node.exe"
  : 'if [ -n "$DURE_QWEN_HOOK_PATH" ]; then exec node "$DURE_QWEN_HOOK_PATH"; else printf "{}"; fi';
const hooks = Object.fromEntries(["SessionStart", "UserPromptSubmit", "PreToolUse",
  "PostToolUse", "PostToolUseFailure", "Notification", "PermissionDenied", "Stop",
  "StopFailure", "SessionEnd"].map((event) => [event, [{ hooks: [{
    type: "command", command, timeout: 3,
    // With `args` Qwen Code starts the program itself. Through cmd it would
    // escape the quotes of a line, which cmd then takes literally.
    ...(windows && { args: windowsHookArguments("DURE_QWEN_HOOK_PATH"), env: windowsHookEnvironment }),
  }] }]]));
const files = {
  "qwen-extension.json": JSON.stringify({ name, version: "1.0.0" }),
  "hooks/hooks.json": JSON.stringify({ hooks }),
};

export function prepareQwenExtension(directory, environment = process.env) {
  // Like Qwen Code itself, which ignores a HOME that somebody set on Windows.
  const home = environment.QWEN_HOME || path.join((!windows && environment.HOME) || os.homedir(), ".qwen");
  if (!path.isAbsolute(home)) throw new Error("Qwen home must be absolute");
  prepareHookExtension(directory, path.join(home, "extensions"), files, name);
  // The Windows hook never records a PID-based restart.
  if (windows) return path.join(directory, "managed-qwen-hook.mjs");
  // A normal exit has no following start to consume its end. Retire only
  // our own records from earlier days, outside the shared extension.
  const cutoff = Date.now() - 86_400_000;
  for (const entry of fs.readdirSync(directory)) {
    if (!/^managed-qwen-hook\.mjs\.[\da-f]{64}\.ended$/u.test(entry)) continue;
    const file = path.join(directory, entry);
    const stat = fs.lstatSync(file, { throwIfNoEntry: false });
    if (stat?.isFile() && stat.uid === process.getuid() && stat.mtimeMs < cutoff) fs.rmSync(file, { force: true });
  }
  return path.join(directory, "managed-qwen-hook.mjs");
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  try { process.stdout.write(prepareQwenExtension(path.dirname(fileURLToPath(import.meta.url)))); }
  catch (error) {
    process.stderr.write(`Dure Qwen launch refused: ${error.message}\n`);
    process.exitCode = 1;
  }
}
