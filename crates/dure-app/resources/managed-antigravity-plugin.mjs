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
// Both versions may be installed side by side: a channel before this one
// still installs the first. A launch selects exactly one of them: this one
// through DURE_ANTIGRAVITY_HOOK_V2_PATH, which Dure's launcher sets after it
// unsets the first version's DURE_ANTIGRAVITY_HOOK_PATH. A launch from an
// older channel sets only that one, and this version's hooks and server stay
// inert in it. `--remove` takes out every plugin Dure wrote here; `dure
// doctor` prints that command.
const name = "dure-lifecycle-v2";
const variable = "DURE_ANTIGRAVITY_HOOK_V2_PATH";
const firstVersionVariable = "DURE_ANTIGRAVITY_HOOK_PATH";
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
// MCP server with no shell: Dure's own Node runtime, by absolute path, runs
// the plugin's server file. That runtime is the one the stable channel's CLI
// keeps current, `current/bin/node` of its install root: every update moves
// `current` to a new version that has one, a downgrade is refused, and other
// channels install elsewhere, so every channel on this computer writes the
// same files and agy finds the runtime from any PATH. Where that runtime is
// missing the server is not installed, so agy never names one it can't start.
//
// agy calls each tool `<plugin>_<server>_<tool>` and disables any whose name,
// with agy's `mcp_` margin, passes the 64 characters a Gemini function name
// may have. The longest inbox tool has 40, so the plugin and server names
// stay this short; a test checks every tool the server lists.
const serverName = "dure-inbox-v1";
const serverKey = "dure";
const serverFile = "orchestration-mcp.mjs";
const serverDescription = "Gives an agy session Dure started the tools of its Dure inbox. Offers no tools outside Dure.";
const serverSource = fs.readFileSync(new URL("./managed-antigravity-mcp.mjs", import.meta.url), "utf8");

/** The stable channel's CLI install root, for the person whose home this is. */
function stableRoot(environment) {
  return path.join(environment.HOME || os.homedir(), ".local", "share", "hebbian-ide-cli");
}

/** The runtime the server plugin names. */
function dureRuntime(environment) {
  return path.join(stableRoot(environment), "current", "bin", "node");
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

/** Whether the runtime is laid out as the CLI's installer keeps it, and no
 * other user could have changed any step to it: the root, `versions`, the
 * version `current` names, its `bin` and `node` are this user's, none of them
 * writable by others, every directory above the root is trusted, and
 * `current` is a link to a version directly inside `versions`. */
function usableRuntime(environment) {
  const uid = process.getuid();
  const own = (stat, directory) => stat.uid === uid && (stat.mode & 0o022) === 0 &&
    (directory ? stat.isDirectory() : stat.isFile());
  try {
    const root = stableRoot(environment);
    const versions = path.join(root, "versions");
    const current = path.join(root, "current");
    const link = fs.lstatSync(current);
    if (!own(fs.lstatSync(root), true) || !trustedAncestors(root) || !own(fs.lstatSync(versions), true)
      || !link.isSymbolicLink() || link.uid !== uid) return false;
    const target = fs.realpathSync(current);
    if (path.dirname(target) !== fs.realpathSync(versions)) return false;
    const version = path.join(versions, path.basename(target));
    const node = path.join(version, "bin", "node");
    if (!own(fs.lstatSync(version), true) || !own(fs.lstatSync(path.join(version, "bin")), true)
      || !own(fs.lstatSync(node), false)) return false;
    fs.accessSync(node, fs.constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

/** A server plugin's files, published at `destination` as `plugin`, with
 * agy's server `key` naming `runtime`. */
function serverFiles(destination, runtime, plugin = serverName, key = serverKey, description = serverDescription) {
  return {
    "plugin.json": JSON.stringify({ name: plugin, version: "1.0.0", description }),
    "mcp_config.json": JSON.stringify({
      mcpServers: { [key]: { command: runtime, args: [path.join(destination, serverFile)] } },
    }),
    [serverFile]: serverSource,
  };
}

// A second plugin lets the agent read that inbox without a question
// (managed-antigravity-inbox-read.mjs). It is not a rule in agy's settings:
// one in the person's file would outlive the session, and one passed with
// `--settings` replaces the list of what the person allowed (agy 1.6.4). It
// is not in the server's plugin either, whose files never change: an older
// channel writes that one too, and two versions would give agy two servers.
const readName = "dure-inbox-read-v1";
const readFile = "inbox-read.mjs";
const readSource = fs.readFileSync(new URL("./managed-antigravity-inbox-read.mjs", import.meta.url), "utf8");

/** The files of the plugin that approves the inbox's read, published at
 * `destination` and run by `runtime` in the launches whose server offers the
 * inbox. The script is named by its absolute path: a file of its name in the
 * folder agy starts the hook from never runs instead. */
function readFiles(destination, runtime) {
  const word = (text) => `'${text.replaceAll("'", `'"'"'`)}'`;
  const approve = `if [ -n "\${DURE_ANTIGRAVITY_ORCHESTRATION:-}" ] && [ -z "\${${firstVersionVariable}:-}" ]; ` +
    `then exec ${word(runtime)} ${word(path.join(destination, readFile))} ${serverName}_${serverKey}; else printf '{"decision":"allow"}'; fi`;
  return {
    "plugin.json": JSON.stringify({ name: readName, version: "1.0.0",
      description: "Lets an agy session Dure started read its own Dure inbox without asking. Approves nothing else, and nothing outside Dure." }),
    "hooks.json": JSON.stringify({ [readName]: { enabled: true,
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
  return [serverName, serverFiles(path.join(plugins, serverName), dureRuntime(environment))];
}

function readPlugin(environment, plugins) {
  return [readName, readFiles(path.join(plugins, readName), dureRuntime(environment))];
}

function retiredServerPlugin(environment, plugins) {
  return [retiredServerName, serverFiles(path.join(plugins, retiredServerName), dureRuntime(environment),
    retiredServerName, "dure-orchestration", retiredServerDescription)];
}

/** Install the plugins in agy's folder: the reporter this launch selects
 * (`hook`), and whether this launch has the inbox's server (`server`). A
 * first version there stays: it is inert in this launch. The server plugin
 * goes in only beside Dure's runtime, with the one that lets agy read the
 * inbox unasked, and both come out once that runtime is gone; when that step
 * fails the hooks still stand, without an inbox, or with one agy asks about. */
export function prepareAntigravityPlugin(directory, environment = process.env, folder = undefined,
  note = (line) => process.stderr.write(line)) {
  const plugins = pluginsDirectory(environment, folder);
  prepareHookExtension(directory, plugins, lifecycleFiles, name);
  const hook = path.join(directory, "managed-antigravity-hook.mjs");
  const server = serverPlugin(environment, plugins);
  const read = readPlugin(environment, plugins);
  // Only in a Dure account's folder: the person's own stays theirs.
  if (folder !== undefined) {
    try {
      removeHookExtension(plugins, ...retiredServerPlugin(environment, plugins));
    } catch {
      // A retired plugin that can't come out offers no tool agy enables.
    }
  }
  try {
    if (usableRuntime(environment)) {
      prepareHookExtension(directory, plugins, server[1], server[0]);
      try {
        prepareHookExtension(directory, plugins, read[1], read[0]);
      } catch {
        note(`Dure could not set up its agy inbox plugin ${readName}, so agy asks before it reads its Dure inbox.\n`);
      }
      return { hook, server: true };
    }
    // The server first: left behind, it names a runtime that is gone.
    removeHookExtension(plugins, ...server);
    removeHookExtension(plugins, ...read);
  } catch {
    note("Dure could not set up the agy inbox's server plugin, so this session has no Dure inbox.\n");
  }
  return { hook, server: false };
}

/** The installer's exit status when it installed the hooks but this launch
 * has no inbox server: the launcher then leaves the inbox out. */
const HOOKS_ONLY = 80;

/** Take Dure's plugins, every version of them Dure published, out of agy's
 * folder. A plugin that differs from what Dure wrote stays. */
export function removeAntigravityPlugin(environment = process.env, folder = undefined) {
  const plugins = pluginsDirectory(environment, folder);
  return [[name, lifecycleFiles], serverPlugin(environment, plugins), readPlugin(environment, plugins),
    retiredServerPlugin(environment, plugins), firstVersion]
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
      const { hook, server } = prepareAntigravityPlugin(path.dirname(fileURLToPath(import.meta.url)), process.env, folder);
      process.stdout.write(hook);
      if (!server) process.exitCode = HOOKS_ONLY;
    }
  }
  catch (error) {
    process.stderr.write(`Dure Antigravity ${remove ? "plugin removal failed" : "launch refused"}: ${error.message}\n`);
    process.exitCode = 1;
  }
}
