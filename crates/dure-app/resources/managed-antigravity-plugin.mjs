import { spawnSync } from "node:child_process";
import fs from "node:fs";
import { prepareHookExtension, removeHookExtension } from "./managed-hook-extension.mjs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// This versioned plugin is shared by Dure channels. Each launch selects its
// own reporter and orchestration server, so installing another channel
// cannot redirect a running session, and agy started outside Dure runs it as
// a no-op. agy loads an enabled plugin from <folder>/config/plugins, where
// the folder is ~/.gemini or, on a Dure account, the one the launcher
// passes, and runs a plugin hook from the plugin's directory.
//
// Both lifecycle versions may be installed side by side: a channel before
// this one still installs the first. A launch selects exactly one of them:
// this one through DURE_ANTIGRAVITY_HOOK_V2_PATH, which Dure's launcher sets
// after it unsets the first version's DURE_ANTIGRAVITY_HOOK_PATH. A launch
// from an older channel sets only that one, and this version's hooks and
// server stay inert in it. `--remove` takes out every plugin Dure wrote
// here; `dure doctor` prints that command.
const name = "dure-lifecycle-v2";
const variable = "DURE_ANTIGRAVITY_HOOK_V2_PATH";
const firstVersionVariable = "DURE_ANTIGRAVITY_HOOK_PATH";
const orchestrationV2Variable = "DURE_ANTIGRAVITY_ORCHESTRATION_V2";
const orchestrationV1Variable = "DURE_ANTIGRAVITY_ORCHESTRATION";
const command = `if [ -n "\${${variable}:-}" ] && [ -z "\${${firstVersionVariable}:-}" ]; ` +
  `then exec node "$${variable}"; else printf "{}"; fi`;
const handler = (timeout) => [{ type: "command", timeout, command }];
const hooks = {
  "dure-lifecycle-v2": {
    enabled: true,
    // Opens the session's durable inbox, which talks to the backend.
    SessionStart: handler(30),
    PreInvocation: handler(5),
    PostToolUse: [{ matcher: "*", hooks: handler(5) }],
    Stop: handler(5),
  },
};
const lifecycleFiles = {
  "plugin.json": JSON.stringify({
    name, version: "2.0.0",
    description: "Tells Dure when an agy session Dure started works and finishes a turn, and opens that session's Dure inbox. Does nothing outside Dure.",
  }),
  "hooks.json": JSON.stringify(hooks),
};

// The inbox's tools come from a plugin of their own, which agy starts as an
// MCP server with no shell: Dure's native relay (`current/bin/dure-control-plane`
// of the stable CLI install root), by absolute path, selects this launch's
// server from DURE_ANTIGRAVITY_ORCHESTRATION_V2 and replaces itself with it
// (`exec` on Unix) so no permanent Node wrapper process remains resident.
// Outside Dure, or inside an older channel's launch, it offers no tools.
// Every update moves `current` to a new version, downgrades are refused, and
// other channels install elsewhere, so every channel on this computer writes
// the same files and agy finds the relay from any PATH. Where the stable CLI
// is missing or untrusted the server is not installed, so agy never names one
// it can't start. When a trusted stable CLI predates `mcp-stdio-relay
// --launch-env`, this installer falls back to `dure-inbox-v1` until the
// stable CLI updates, then migrates existing installs to `dure-inbox-v2` on
// the next launch without breaking older Dure channels.
//
// agy calls each tool `<plugin>_<server>_<tool>` and disables any whose name,
// with agy's `mcp_` margin, passes the 64 characters a Gemini function name
// may have. The longest inbox tool has 40, so the plugin and server names
// stay this short; a test checks every tool the server lists.
const serverName = "dure-inbox-v2";
const legacyServerName = "dure-inbox-v1";
const serverKey = "dure";
const legacyServerFile = "orchestration-mcp.mjs";
const serverDescription = "Gives an agy session Dure started the tools of its Dure inbox. Offers no tools outside Dure.";
const legacyServerSource = fs.readFileSync(new URL("./managed-antigravity-mcp.mjs", import.meta.url), "utf8");

/** The stable channel's CLI install root, for the person whose home this is. */
function stableRoot(environment) {
  return path.join(environment.HOME || os.homedir(), ".local", "share", "hebbian-ide-cli");
}

/** One executable inside the stable CLI's `current/bin`. */
function stableBinary(environment, executable) {
  return path.join(stableRoot(environment), "current", "bin", executable);
}

/** Whether every directory above the install root, links resolved, belongs to
 * this user or to root and is writable by no one else unless it is sticky
 * (as /tmp is): a user who could rename a parent could swap the runtime. */
function trustedAncestors(root) {
  const uid = process.getuid();
  let directory = path.dirname(fs.realpathSync(root));
  for (;;) {
    const stat = fs.statSync(directory);
    if (!stat.isDirectory() || (stat.uid !== uid && stat.uid !== 0)) return false;
    if ((stat.mode & 0o022) !== 0 && (stat.mode & 0o1000) === 0) return false;
    const parent = path.dirname(directory);
    if (parent === directory) return true;
    directory = parent;
  }
}

/** The concrete, verified path to `executable` in the stable CLI's current
 * version when laid out as the CLI's installer keeps it and no other user
 * could have changed any step to it, or `null` otherwise: the root,
 * `versions`, the version `current` names, its `bin` and `executable` are
 * this user's, none of them writable by others, every directory above the
 * root is trusted, and `current` is a link to a version directly inside
 * `versions`. */
function usableExecutable(environment, executable) {
  const uid = process.getuid();
  const own = (stat, directory) => stat.uid === uid && (stat.mode & 0o022) === 0 &&
    (directory ? stat.isDirectory() : stat.isFile());
  try {
    const root = stableRoot(environment);
    const versions = path.join(root, "versions");
    const current = path.join(root, "current");
    const link = fs.lstatSync(current);
    if (!own(fs.lstatSync(root), true) || !trustedAncestors(root) || !own(fs.lstatSync(versions), true)
      || !link.isSymbolicLink() || link.uid !== uid) return null;
    const target = fs.realpathSync(current);
    if (path.dirname(target) !== fs.realpathSync(versions)) return null;
    const version = path.join(versions, path.basename(target));
    const bin = path.join(version, "bin");
    const file = path.join(bin, executable);
    if (!own(fs.lstatSync(version), true) || !own(fs.lstatSync(bin), true)
      || !own(fs.lstatSync(file), false)) return null;
    fs.accessSync(file, fs.constants.X_OK);
    return file;
  } catch {
    return null;
  }
}

/** Whether the already-trusted `dure-control-plane` executable advertises
 * `mcp-stdio-relay --launch-env` with fallback support (`--fallback-env`).
 * Only called when `dure-inbox-v2` is not installed yet: the stable CLI
 * refuses downgrades, and a timed-out or failed probe never removes v2. */
function probeLaunchEnvRelay(executable) {
  const run = spawnSync(executable, ["--help"], {
    env: {},
    encoding: "utf8",
    timeout: 3000,
    maxBuffer: 128 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
  });
  if (run.error || run.signal !== null) return "unavailable";
  return /^\s+dure-control-plane mcp-stdio-relay\s+.*--launch-env\b.*--fallback-env\b/mu.test(
    `${run.stdout ?? ""}\n${run.stderr ?? ""}`,
  )
    ? "supported"
    : "older";
}

/** The native relay server plugin's files, naming `controlPlane` directly
 * without any Node wrapper script. When an older channel's launch runs after
 * migration removed `dure-inbox-v1`, `--fallback-env` serves that older
 * launch's server unless `legacyServerConfig` is still present on disk. */
function nativeServerFiles(controlPlane, legacyServerConfig) {
  return {
    "plugin.json": JSON.stringify({ name: serverName, version: "2.0.0", description: serverDescription }),
    "mcp_config.json": JSON.stringify({
      mcpServers: {
        [serverKey]: {
          command: controlPlane,
          args: [
            "mcp-stdio-relay",
            "--launch-env", orchestrationV2Variable,
            "--fallback-env", orchestrationV1Variable,
            "--fallback-unless-path", legacyServerConfig,
            "--retired-env", firstVersionVariable,
            "--marker-env", "HMUX_SESSION_ID",
            "--marker-env", variable,
          ],
        },
      },
    }),
  };
}

/** A legacy Node-wrapper server plugin's files, published at `destination` as
 * `plugin`, with agy's server `key` naming `runtime`. Kept at its exact bytes
 * for automatic migration from `dure-inbox-v1`, older stable CLI fallback,
 * and `--remove`. */
function legacyServerFiles(destination, runtime, plugin = legacyServerName, key = serverKey, description = serverDescription) {
  return {
    "plugin.json": JSON.stringify({ name: plugin, version: "1.0.0", description }),
    "mcp_config.json": JSON.stringify({
      mcpServers: { [key]: { command: runtime, args: [path.join(destination, legacyServerFile)] } },
    }),
    [legacyServerFile]: legacyServerSource,
  };
}

// A second plugin lets the agent read that inbox without a question
// (managed-antigravity-inbox-read.mjs). It is not a rule in agy's settings:
// one in the person's file would outlive the session, and one passed with
// `--settings` replaces the list of what the person allowed (agy 1.6.4). It
// is not in the server's plugin either, whose files never change: an older
// channel writes that one too, and two versions would give agy two servers.
const readName = "dure-inbox-read-v2";
const legacyReadName = "dure-inbox-read-v1";
const readFile = "inbox-read.mjs";
const readSource = fs.readFileSync(new URL("./managed-antigravity-inbox-read.mjs", import.meta.url), "utf8");

/** The files of the plugin that approves the v2 inbox's read, published at
 * `destination` and run by `runtime` in the launches whose native server
 * offers the inbox. The script is named by its absolute path: a file of its
 * name in the folder agy starts the hook from never runs instead. */
function readFiles(destination, runtime) {
  const word = (text) => `'${text.replaceAll("'", `'"'"'`)}'`;
  const approve = `if [ -n "\${${orchestrationV2Variable}:-}\${${orchestrationV1Variable}:-}" ] && [ -z "\${${firstVersionVariable}:-}" ]; ` +
    `then exec ${word(runtime)} ${word(path.join(destination, readFile))} ${serverName}_${serverKey}; else printf '{"decision":"allow"}'; fi`;
  return {
    "plugin.json": JSON.stringify({ name: readName, version: "2.0.0",
      description: "Lets an agy session Dure started read its own Dure inbox without asking. Approves nothing else, and nothing outside Dure." }),
    "hooks.json": JSON.stringify({ [readName]: { enabled: true,
      PreToolUse: [{ matcher: "call_mcp_tool", hooks: [{ type: "command", timeout: 5, command: approve }] }] } }),
    [readFile]: readSource,
  };
}

/** The first inbox-read plugin, exactly as Dure published it for `dure-inbox-v1`. */
function legacyReadFiles(destination, runtime) {
  const word = (text) => `'${text.replaceAll("'", `'"'"'`)}'`;
  const approve = `if [ -n "\${${orchestrationV1Variable}:-}" ] && [ -z "\${${firstVersionVariable}:-}" ]; ` +
    `then exec ${word(runtime)} ${word(path.join(destination, readFile))} ${legacyServerName}_${serverKey}; else printf '{"decision":"allow"}'; fi`;
  return {
    "plugin.json": JSON.stringify({ name: legacyReadName, version: "1.0.0",
      description: "Lets an agy session Dure started read its own Dure inbox without asking. Approves nothing else, and nothing outside Dure." }),
    "hooks.json": JSON.stringify({ [legacyReadName]: { enabled: true,
      PreToolUse: [{ matcher: "call_mcp_tool", hooks: [{ type: "command", timeout: 5, command: approve }] }] } }),
    [readFile]: readSource,
  };
}

/** The server plugin under its first names, whose prefixed tool names were
 * too long for agy to enable any inbox tool (#1925). No release carried it;
 * only builds of #2222 wrote it, and only exactly that comes out: these
 * values are its own, and a test pins the bytes they make. */
const retiredServerName = "dure-orchestration-v1";
const retiredServerDescription = "Gives an agy session Dure started the tools of its Dure inbox. Offers no tools outside Dure.";

/** The first version, exactly as Dure published it: only that is removed. */
const firstVersionHandler = [{
  type: "command", timeout: 5,
  command: 'if [ -n "$DURE_ANTIGRAVITY_HOOK_PATH" ]; then exec node "$DURE_ANTIGRAVITY_HOOK_PATH"; else printf "{}"; fi',
}];
const firstVersion = ["dure-lifecycle-v1", {
  "plugin.json": JSON.stringify({
    name: "dure-lifecycle-v1", version: "1.0.0",
    description: "Tells Dure when an agy session Dure started works and finishes a turn. Does nothing outside Dure.",
  }),
  "hooks.json": JSON.stringify({
    "dure-lifecycle": {
      enabled: true,
      PreInvocation: firstVersionHandler,
      PostToolUse: [{ matcher: "*", hooks: firstVersionHandler }],
      Stop: firstVersionHandler,
    },
  }),
}];

function pluginsDirectory(environment, folder) {
  const home = environment.HOME || os.homedir();
  const agy = folder ?? path.join(home, ".gemini");
  if (!path.isAbsolute(agy)) throw new Error("Antigravity folder must be absolute");
  return path.join(agy, "config", "plugins");
}

function serverPlugin(environment, plugins) {
  return [
    serverName,
    nativeServerFiles(
      stableBinary(environment, "dure-control-plane"),
      path.join(plugins, legacyServerName, "mcp_config.json"),
    ),
  ];
}

function readPlugin(environment, plugins) {
  return [readName, readFiles(path.join(plugins, readName), stableBinary(environment, "node"))];
}

function legacyServerPlugin(environment, plugins) {
  return [legacyServerName, legacyServerFiles(path.join(plugins, legacyServerName), stableBinary(environment, "node"))];
}

function legacyReadPlugin(environment, plugins) {
  return [legacyReadName, legacyReadFiles(path.join(plugins, legacyReadName), stableBinary(environment, "node"))];
}

function retiredServerPlugin(environment, plugins) {
  return [retiredServerName, legacyServerFiles(path.join(plugins, retiredServerName), stableBinary(environment, "node"),
    retiredServerName, "dure-orchestration", retiredServerDescription)];
}

/** Install the plugins in agy's folder: the reporter this launch selects
 * (`hook`), whether this launch has the inbox's server (`server`), and its
 * plugin version (`serverVersion`: 2 for the native relay, 1 for the legacy
 * Node wrapper when the trusted stable CLI predates `--launch-env`, or null).
 * A first lifecycle version there stays: it is inert in this launch. The
 * native server plugin goes in beside a trusted, capable stable
 * `dure-control-plane` and retires exact-match `dure-inbox-v1` automatically,
 * while leaving any existing `dure-inbox-read-v1` in place so already-running
 * v1 sessions keep auto-approval until restart. When the stable runtime is
 * gone or untrusted, both server plugins come out before the read plugins;
 * when that step fails the hooks still stand, without an inbox, or with one
 * agy asks about. */
export function prepareAntigravityPlugin(directory, environment = process.env, folder = undefined,
  note = (line) => process.stderr.write(line)) {
  const plugins = pluginsDirectory(environment, folder);
  prepareHookExtension(directory, plugins, lifecycleFiles, name);
  const hook = path.join(directory, "managed-antigravity-hook.mjs");
  const serverV2 = serverPlugin(environment, plugins);
  const readV2 = readPlugin(environment, plugins);
  const serverV1 = legacyServerPlugin(environment, plugins);
  const readV1 = legacyReadPlugin(environment, plugins);
  // Only in a Dure account's folder: the person's own stays theirs.
  if (folder !== undefined) {
    try {
      removeHookExtension(plugins, ...retiredServerPlugin(environment, plugins));
    } catch {
      // A retired plugin that can't come out offers no tool agy enables.
    }
  }
  try {
    const controlPlane = usableExecutable(environment, "dure-control-plane");
    const node = usableExecutable(environment, "node");
    const hasServerV2 = fs.lstatSync(path.join(plugins, serverName), { throwIfNoEntry: false }) !== undefined;
    if (controlPlane && (hasServerV2 || probeLaunchEnvRelay(controlPlane) === "supported")) {
      prepareHookExtension(directory, plugins, serverV2[1], serverV2[0]);
      try {
        removeHookExtension(plugins, ...serverV1);
      } catch {
        // An older server plugin that can't come out stays inert in v2 launches.
      }
      try {
        if (node) prepareHookExtension(directory, plugins, readV2[1], readV2[0]);
        else removeHookExtension(plugins, ...readV2);
      } catch {
        note(`Dure could not set up its agy inbox plugin ${readName}, so agy asks before it reads its Dure inbox.\n`);
      }
      if (!node) {
        try {
          removeHookExtension(plugins, ...readV1);
        } catch {
          // Keep the v2 server even if an older read plugin cannot come out.
        }
      }
      return { hook, server: true, serverVersion: 2 };
    }
    if (controlPlane) {
      if (node) {
        // Trusted stable CLI predates `--launch-env` or did not answer the probe
        // in time; fall back to `dure-inbox-v1` this time without removing v2.
        prepareHookExtension(directory, plugins, serverV1[1], serverV1[0]);
        try {
          prepareHookExtension(directory, plugins, readV1[1], readV1[0]);
        } catch {
          note(`Dure could not set up its agy inbox plugin ${legacyReadName}, so agy asks before it reads its Dure inbox.\n`);
        }
        return { hook, server: true, serverVersion: 1 };
      }
      return { hook, server: false, serverVersion: null };
    }
    // The servers first: left behind, they name a runtime that is gone.
    removeHookExtension(plugins, ...serverV2);
    removeHookExtension(plugins, ...serverV1);
    let readRemovalError;
    for (const plugin of [readV2, readV1]) {
      try {
        removeHookExtension(plugins, ...plugin);
      } catch (error) {
        readRemovalError ??= error;
      }
    }
    if (readRemovalError) throw readRemovalError;
  } catch {
    note("Dure could not set up the agy inbox's server plugin, so this session has no Dure inbox.\n");
  }
  return { hook, server: false, serverVersion: null };
}

/** The installer's exit status when it installed the hooks but this launch
 * has no inbox server: the launcher then leaves the inbox out. */
const HOOKS_ONLY = 80;
/** The installer's exit status when it fell back to the v1 server plugin
 * because the trusted stable CLI predates `mcp-stdio-relay --launch-env`. */
const LEGACY_SERVER = 81;

/** Take Dure's plugins, every version of them Dure published, out of agy's
 * folder. A plugin that differs from what Dure wrote stays. */
export function removeAntigravityPlugin(environment = process.env, folder = undefined) {
  const plugins = pluginsDirectory(environment, folder);
  return [
    [name, lifecycleFiles],
    serverPlugin(environment, plugins),
    readPlugin(environment, plugins),
    legacyServerPlugin(environment, plugins),
    legacyReadPlugin(environment, plugins),
    retiredServerPlugin(environment, plugins),
    firstVersion,
  ]
    .filter(([version, files]) => removeHookExtension(plugins, version, files))
    .map(([version]) => version);
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  const remove = process.argv[2] === "--remove";
  const folder = process.argv[remove ? 3 : 2];
  try {
    if (remove) {
      const removed = removeAntigravityPlugin(process.env, folder);
      process.stdout.write(removed.length > 0 ? `Removed ${removed.join(", ")}\n` : "No Dure plugin to remove\n");
    } else {
      const { hook, server, serverVersion } = prepareAntigravityPlugin(
        path.dirname(fileURLToPath(import.meta.url)), process.env, folder,
      );
      process.stdout.write(hook);
      if (!server) process.exitCode = HOOKS_ONLY;
      else if (serverVersion === 1) process.exitCode = LEGACY_SERVER;
    }
  }
  catch (error) {
    process.stderr.write(`Dure Antigravity ${remove ? "plugin removal failed" : "launch refused"}: ${error.message}\n`);
    process.exitCode = 1;
  }
}
