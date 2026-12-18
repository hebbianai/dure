// Dure's entries in a provider's own settings: how to know them among the
// person's, and how to take them out again. The same entries are in the
// person's home and in each account's copy of it, so one module reads both.
import path from "node:path";
import { tomlTables } from "./toml-statements.mjs";

/** The file, beside the payload, that says what an install put there. */
export const RECEIPT = "install-receipt.json";
export const MCP_NAME = "dure-orchestration";
export const MCP_SERVER_SCRIPT = "orchestration-mcp-server.mjs";
export const LIFECYCLE_SCRIPT = "orchestration-lifecycle.mjs";
export const CODEX_BLOCK_BEGIN = "# BEGIN DURE ORCHESTRATION MCP";
export const CODEX_BLOCK_END = "# END DURE ORCHESTRATION MCP";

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

/** The hook of the integration in one of `installRoots`, whichever Node an
 * install or update named for it. */
export const isLifecycleHook = (command, installRoots) =>
  typeof command === "string" &&
  installRoots.some((root) => command.endsWith(` ${lifecycleHookArguments(path.join(root, LIFECYCLE_SCRIPT))}`));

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

export function extractCodexBlock(content) {
  const begin = content.indexOf(CODEX_BLOCK_BEGIN);
  const end = content.indexOf(CODEX_BLOCK_END);
  if (begin === -1 && end === -1) return null;
  if (
    begin === -1 ||
    end < begin ||
    content.indexOf(CODEX_BLOCK_BEGIN, begin + 1) !== -1 ||
    content.indexOf(CODEX_BLOCK_END, end + 1) !== -1
  ) {
    throw new Error("Codex orchestration MCP block is invalid");
  }
  return content.slice(begin, end + CODEX_BLOCK_END.length);
}

const namesServer = ([group, name]) => group === "mcp_servers" && name === MCP_NAME;

/**
 * `content` without Dure's server: the block an install marks, or the plain
 * table the app leaves in an account's copy when it writes that without its
 * comments, if `isOwned` says so. Codex keeps what a person allowed for the
 * server's tools in tables below it and refuses to start when those are there
 * without a server, so they go with it, and so do ones left over from an
 * earlier removal. Returns `content` itself when there is nothing to take out.
 */
export function removeCodexServer(content, isOwned) {
  const block = extractCodexBlock(content);
  let rest = block === null ? content : content.replace(block, "");
  const all = tomlTables(rest);
  const tables = all.filter(({ path }) => namesServer(path));
  const server = tables.find((table) => table.path.length === 2);
  // A person can also write a server as keys of the table above it.
  const byKeys = all.some((table) => !namesServer(table.path) && table.keys.some((key) => namesServer([...table.path, ...key])));
  const owned = server
    ? isOwned({ type: "stdio", command: server.values.get("command"), args: server.values.get("args") })
    : tables.length > 0 && !byKeys;
  if (block === null && !owned) return content;
  if (owned) {
    for (const { start, end } of tables.reverse()) {
      rest = rest.slice(0, start) + rest.slice(end).replace(/^(?:[ \t]*\r?\n)+/, "");
    }
  }
  const without = rest.trim();
  return without ? `${without}\n` : "";
}

function shellQuote(value) {
  return `'${value.replaceAll("'", `'"'"'`)}'`;
}
