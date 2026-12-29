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

function policy(version) {
  const match = release.exec(version.trim());
  if (!match) return;
  const [, major, minor, patch] = match.map(Number);
  return major === 0 && (minor < 74 || (minor === 74 && patch < 1)) ? "legacy" : "registered";
}

function extensionsAt(home) {
  if (!path.isAbsolute(home)) throw new Error("Gemini home must be absolute");
  return path.join(home, ".gemini", "extensions");
}

function installed(extensions, entry) {
  return providerInstalledHookExtension(extensions, ...entry, ".gemini-extension-install.json", { groupWritable: entry === second });
}

function registered(extensions) {
  if (installed(extensions, second)) return "v2";
  if (installed(extensions, first)) return "v1";
}

function canInstallInto(extensions) {
  try {
    for (const folder of [path.dirname(extensions), extensions]) {
      const stat = fs.lstatSync(folder, { throwIfNoEntry: false });
      if (!stat) continue;
      if (!stat.isDirectory() || (process.platform !== "win32" && (stat.uid !== process.getuid() || (stat.mode & 0o002) !== 0))) {
        return false;
      }
    }
    return true;
  } catch {
    return false;
  }
}

// Only the backend asks. A Settings visit can precede the first agent, so
// publish the install source here too, without touching any Gemini home.
function missingHomes(directory, executable, dureHome) {
  const mode = policy(geminiVersion(executable));
  if (!mode) return null;
  if (mode !== "registered") return [];
  prepareGeminiExtensionSource(directory);
  const homes = new Set([process.env.GEMINI_CLI_HOME || process.env.HOME || os.homedir()]);
  const accounts = path.join(dureHome, "accounts");
  const owned = (folder) => {
    const stat = fs.lstatSync(folder, { throwIfNoEntry: false });
    return stat?.isDirectory() && stat.uid === process.getuid();
  };
  if (owned(accounts)) {
    for (const name of fs.readdirSync(accounts).sort()) {
      const folder = path.join(accounts, name);
      if (/^gemini-[\p{L}\p{N}_-]+$/u.test(name) && owned(folder)) homes.add(folder);
    }
  }
  return [...homes].filter((home) => {
    const extensions = extensionsAt(home);
    return canInstallInto(extensions) && !registered(extensions);
  });
}

function selectExtension(directory, environment, version = "0.0.0") {
  const mode = policy(version);
  if (!mode) return;
  const extensions = extensionsAt(environment.GEMINI_CLI_HOME || environment.HOME || os.homedir());
  if (mode === "legacy") {
    const [name, files] = first;
    if (!installed(extensions, first)) prepareHookExtension(directory, extensions, files, name);
    return "v1";
  }

  // Since 0.74.1 Gemini skips unregistered copies and warns on every start.
  // A failed cleanup or source publication must not disable an existing install.
  try { removeHookExtension(extensions, ...first); } catch { /* Leave inaccessible files alone. */ }
  try { prepareGeminiExtensionSource(directory); } catch { /* The source is only needed for installation. */ }
  return registered(extensions);
}

/** Direct callers without a CLI keep the original v1 reporter path contract. */
export function prepareGeminiExtension(directory, environment = process.env, version) {
  if (selectExtension(directory, environment, version)) return path.join(directory, "managed-gemini-hook.mjs");
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  const directory = path.dirname(fileURLToPath(import.meta.url));
  const executable = process.argv[2];
  try {
    if (executable === "--status") {
      process.stdout.write(JSON.stringify(missingHomes(directory, process.argv[3], process.argv[4])));
    } else {
      process.stdout.write(executable === undefined ? prepareGeminiExtension(directory)
        : selectExtension(directory, process.env, geminiVersion(executable)) ?? "");
    }
  } catch (error) {
    process.stderr.write(`Dure Gemini lifecycle unavailable: ${error.message}\n`);
    process.exitCode = 1;
  }
}
