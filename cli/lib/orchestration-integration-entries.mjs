// Dure's entries in a provider's own settings: how to know them among the
// person's, and how to take them out again. The same entries are in the
// person's home and in each account's copy of it, so one module reads both.
// codex-dure-server.mjs does it for the server in a Codex config.
import path from "node:path";

/** The file, beside the payload, that says what an install put there. */
export const RECEIPT = "install-receipt.json";
export const MCP_NAME = "dure-orchestration";
export const MCP_SERVER_SCRIPT = "orchestration-mcp-server.mjs";
export const LIFECYCLE_SCRIPT = "orchestration-lifecycle.mjs";

/** The parts of an entry that starts the relay of an installed release, or
 * null for any other entry. */
export function relayEntryLayout(entry) {
  if (entry?.type !== "stdio" || typeof entry.command !== "string" || !Array.isArray(entry.args)) {
    return null;
  }
  const [subcommand, nodeFlag, node, workerFlag, worker, catalogueFlag, catalogue, receiptFlag, receiptJson] =
    entry.args;
  if (
    entry.args.length !== 9 ||
    subcommand !== "mcp-stdio-relay" ||
    nodeFlag !== "--node" ||
    workerFlag !== "--worker" ||
    catalogueFlag !== "--catalogue" ||
    receiptFlag !== "--receipt-json" ||
    ![entry.command, node, worker, catalogue].every(
      (pathname) => typeof pathname === "string" && path.isAbsolute(pathname),
    )
  ) {
    return null;
  }
  // Mirrors the version-bound layout written by immutableOrchestrationIdleWorker.
  const binaryRoot = path.dirname(path.dirname(worker));
  if (
    worker !== path.join(binaryRoot, "lib", MCP_SERVER_SCRIPT) ||
    catalogue !== path.join(binaryRoot, "orchestration-mcp-catalogue.json")
  ) {
    return null;
  }
  const command = path.relative(binaryRoot, entry.command);
  if (command === "" || command.startsWith("..") || path.isAbsolute(command)) return null;
  let integrationReceipt;
  try {
    integrationReceipt = JSON.parse(receiptJson);
  } catch {
    return null;
  }
  if (integrationReceipt?.schemaVersion !== 1 || typeof integrationReceipt.version !== "string") {
    return null;
  }
  return {
    provider: integrationReceipt.provider,
    versionsRoot: path.dirname(path.dirname(binaryRoot)),
    binaryDirectory: path.basename(binaryRoot),
    command,
  };
}

export function lifecycleHookCommand(runtimeExecutable, lifecycleScript) {
  return `${shellQuote(runtimeExecutable)} ${lifecycleHookArguments(lifecycleScript)}`;
}

/** One word of a shell command as shellQuote writes it. */
const QUOTED_WORD = /^'(?:[^']|'"'"')*'$/;

/** The hook of the integration in one of `installRoots`, whichever Node an
 * install or update named for it, and nothing a person put in front of it. */
export const isLifecycleHook = (command, installRoots) =>
  typeof command === "string" &&
  installRoots.some((root) => {
    const rest = ` ${lifecycleHookArguments(path.join(root, LIFECYCLE_SCRIPT))}`;
    return command.endsWith(rest) && QUOTED_WORD.test(command.slice(0, -rest.length));
  });

const lifecycleHookArguments = (script) => `${shellQuote(script)} --event session_start`;

/** Takes out every session-start hook whose command `isOwned`, and what that
 * leaves empty. Returns whether there was one. */
export function removeHooks(settings, isOwned) {
  const groups = settings?.hooks?.SessionStart;
  const holdsOwned = (group) => Array.isArray(group?.hooks) && group.hooks.some((hook) => isOwned(hook?.command));
  if (!Array.isArray(groups) || !groups.some(holdsOwned)) return false;
  settings.hooks.SessionStart = groups
    .map((group) => (holdsOwned(group) ? { ...group, hooks: group.hooks.filter((hook) => !isOwned(hook?.command)) } : group))
    .filter((group, index) => group === groups[index] || group.hooks.length > 0);
  if (settings.hooks.SessionStart.length === 0) delete settings.hooks.SessionStart;
  if (Object.keys(settings.hooks).length === 0) delete settings.hooks;
  return true;
}

/** Takes Dure's server out of a Claude MCP config when `isOwned` says the
 * entry is one. Returns whether it did. */
export function removeClaudeServer(settings, isOwned) {
  const servers = settings.mcpServers;
  if (!servers || !Object.hasOwn(servers, MCP_NAME) || !isOwned(servers[MCP_NAME])) return false;
  delete servers[MCP_NAME];
  if (Object.keys(servers).length === 0) delete settings.mcpServers;
  return true;
}

function shellQuote(value) {
  return `'${value.replaceAll("'", `'"'"'`)}'`;
}
