import { execFileSync } from "node:child_process";
import fs from "node:fs";
import { prepareHookExtension, providerInstalledHookExtension, removeHookExtension } from "./managed-hook-extension.mjs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

function extension(version, command) {
  const name = `dure-lifecycle-v${version}`;
  const hooks = Object.fromEntries(["SessionStart", "BeforeAgent", "BeforeModel", "AfterModel", "BeforeTool",
    "AfterTool", "Notification", "AfterAgent", "SessionEnd"].map((event) => [event, [{ hooks: [{
      type: "command", name: "dure-gemini-lifecycle", command, timeout: 3000,
    }] }]]));
  return [name, {
    "gemini-extension.json": JSON.stringify({ name, version: `${version}.0.0` }),
    "hooks/hooks.json": JSON.stringify({ hooks }),
  }];
}

// Keep v1 byte-for-byte compatible with older channels. Their launchers
// select v1 even if they inherited a v2 path from an outer session.
const first = extension(1, 'if [ -n "$DURE_GEMINI_HOOK_PATH" ]; then exec node "$DURE_GEMINI_HOOK_PATH"; else printf "{}"; fi');
const second = extension(2, 'if [ -n "$DURE_GEMINI_HOOK_V2_PATH" ] && [ -z "$DURE_GEMINI_HOOK_PATH" ]; ' +
  'then exec node "$DURE_GEMINI_HOOK_V2_PATH"; else printf "{}"; fi');

/** Local source for `gemini extensions install`. Only Gemini installs it. */
export function prepareGeminiExtensionSource(directory) {
  const sources = path.join(directory, "gemini-extensions");
  const [name, files] = second;
  prepareHookExtension(directory, sources, files, name);
  return path.join(sources, name);
}

function geminiVersion(executable) {
  try {
    return execFileSync(executable, ["--version"], {
      encoding: "utf8", timeout: 8000, killSignal: "SIGKILL", maxBuffer: 128 * 1024, stdio: ["ignore", "pipe", "ignore"],
    });
  } catch {
    return "";
  }
}

// Preview builds use the installation policy of their numeric release.
const release = /^(?:gemini(?: cli)?\s+)?v?(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[a-z0-9-]+(?:\.[a-z0-9-]+)*)?(?:\+[a-z0-9-]+(?:\.[a-z0-9-]+)*)?$/iu;

function selectExtension(directory, environment, version = "0.0.0") {
  const match = release.exec(version.trim());
  if (!match) return;
  const home = environment.GEMINI_CLI_HOME || environment.HOME || os.homedir();
  if (!path.isAbsolute(home)) throw new Error("Gemini home must be absolute");
  const extensions = path.join(home, ".gemini", "extensions");
  const installed = (entry) => providerInstalledHookExtension(extensions, ...entry, ".gemini-extension-install.json");
  const [, major, minor, patch] = match.map(Number);
  if (major === 0 && (minor < 74 || (minor === 74 && patch < 1))) {
    const [name, files] = first;
    if (!installed(first)) prepareHookExtension(directory, extensions, files, name);
    return "v1";
  }

  // Since 0.74.1 Gemini skips unregistered copies and warns on every start.
  // A failed cleanup or source publication must not disable an existing install.
  try { removeHookExtension(extensions, ...first); } catch { /* Leave inaccessible files alone. */ }
  try { prepareGeminiExtensionSource(directory); } catch { /* The source is only needed for installation. */ }
  if (installed(second)) return "v2";
  if (installed(first)) return "v1";
}

/** Direct callers without a CLI keep the original v1 reporter path contract. */
export function prepareGeminiExtension(directory, environment = process.env, version) {
  if (selectExtension(directory, environment, version)) return path.join(directory, "managed-gemini-hook.mjs");
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  const directory = path.dirname(fileURLToPath(import.meta.url));
  const executable = process.argv[2];
  try {
    process.stdout.write(executable === undefined ? prepareGeminiExtension(directory)
      : selectExtension(directory, process.env, geminiVersion(executable)) ?? "");
  } catch (error) {
    process.stderr.write(`Dure Gemini lifecycle unavailable: ${error.message}\n`);
    process.exitCode = 1;
  }
}
