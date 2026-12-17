// The `dure-orchestration` MCP server of Dure's agy plugin. agy starts it in
// every session while the plugin is enabled, with no shell: Dure's own Node
// runtime, by absolute path, runs this file.
//
// Only a launch Dure made selects a server: Dure's agy launcher sets
// DURE_ANTIGRAVITY_ORCHESTRATION to the channel's own dure-orchestration
// server, and this process hands agy's connection to it. A launch of the
// plugin's first version (DURE_ANTIGRAVITY_HOOK_PATH) never selects it.
// Anywhere else it answers as an MCP server that offers no tools, reads,
// writes and connects to nothing, and ends when agy closes its input. Inside
// a Dure terminal that path says once, on stderr, which variable is missing.
//
// The file avoids newer syntax, so an older Node still runs the server that
// offers nothing. The plugin's files never change within a version:
// changing these bytes takes a new plugin name.
import { spawn } from "node:child_process";
import { constants } from "node:os";
import { isAbsolute } from "node:path";
import { createInterface } from "node:readline";

const SELECTION = "DURE_ANTIGRAVITY_ORCHESTRATION";
const FIRST_VERSION = "DURE_ANTIGRAVITY_HOOK_PATH";
/** Variables only a Dure terminal or a Dure launch sets. */
const DURE_MARKERS = ["HMUX_SESSION_ID", "DURE_ANTIGRAVITY_HOOK_V2_PATH", FIRST_VERSION];
const SIGNALS = ["SIGHUP", "SIGINT", "SIGTERM"];

function isSet(environment, name) {
  return typeof environment[name] === "string" && environment[name] !== "";
}

/** The server this launch selects: `null` when it selects none. */
function selectedServer(environment) {
  if (!isSet(environment, SELECTION) || isSet(environment, FIRST_VERSION)) return null;
  let launch = null;
  try {
    launch = JSON.parse(environment[SELECTION]);
  } catch {
    // Reported below.
  }
  const server = launch !== null && typeof launch === "object" ? launch.mcp : undefined;
  if (
    launch === null || typeof launch !== "object" || launch.schemaVersion !== 1
    || server === null || typeof server !== "object"
    || typeof server.command !== "string" || !isAbsolute(server.command)
    || !Array.isArray(server.args) || !server.args.every((argument) => typeof argument === "string")
  ) {
    throw new Error(`${SELECTION} does not name a server`);
  }
  return server;
}

/** Why a Dure terminal's session offers no tools, naming variables only. */
function unselectedNote(environment) {
  const marker = DURE_MARKERS.find((name) => isSet(environment, name));
  if (marker === undefined) return null;
  if (isSet(environment, FIRST_VERSION)) {
    return `Dure orchestration: ${FIRST_VERSION} is set, so this launch uses the plugin's first version and this server offers no tools.\n`;
  }
  return `Dure orchestration: ${marker} is set but ${SELECTION} is not, so this server offers no tools.\n`;
}

function answer(message) {
  if (message === null || typeof message !== "object" || Array.isArray(message)) {
    return { jsonrpc: "2.0", id: null, error: { code: -32600, message: "Invalid Request" } };
  }
  // A notification gets no answer.
  if (message.id === undefined) return null;
  const reply = { jsonrpc: "2.0", id: message.id };
  if (message.method === "initialize") {
    const params = message.params !== null && typeof message.params === "object" ? message.params : {};
    reply.result = {
      protocolVersion: typeof params.protocolVersion === "string" ? params.protocolVersion : "2025-03-26",
      capabilities: { tools: {} },
      serverInfo: { name: "dure-orchestration", version: "1" },
    };
  } else if (message.method === "tools/list") {
    reply.result = { tools: [] };
  } else if (message.method === "ping") {
    reply.result = {};
  } else {
    reply.error = { code: -32601, message: "Method not found" };
  }
  return reply;
}

function serveNoTools() {
  const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
  lines.on("line", (line) => {
    if (line.trim() === "") return;
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", id: null, error: { code: -32700, message: "Parse error" } })}\n`);
      return;
    }
    let reply;
    if (Array.isArray(message)) {
      // A batch: one answer per request in it, none for notifications alone.
      const replies = message.map(answer).filter((entry) => entry !== null);
      reply = message.length === 0 ? answer(message) : replies.length > 0 ? replies : null;
    } else {
      reply = answer(message);
    }
    if (reply !== null) process.stdout.write(`${JSON.stringify(reply)}\n`);
  });
}

function serve(server) {
  const child = spawn(server.command, server.args, { stdio: "inherit" });
  const forward = {};
  for (const signal of SIGNALS) {
    forward[signal] = () => child.kill(signal);
    process.on(signal, forward[signal]);
  }
  // The server never outlives this process.
  process.on("exit", () => {
    if (child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
  });
  child.on("error", (error) => {
    process.stderr.write(`Dure could not start its orchestration server for this agy session: ${error.message}\n`);
    process.exitCode = 1;
  });
  child.on("exit", (code, signal) => {
    if (signal === null) {
      process.exitCode = code === null ? 1 : code;
      return;
    }
    // A signal that ends a process, the server's like this one's, ends it the
    // same way; a crash of the server is reported as an exit status instead.
    process.exitCode = 128 + (constants.signals[signal] || 0);
    if (SIGNALS.indexOf(signal) === -1) return;
    for (const name of SIGNALS) process.removeListener(name, forward[name]);
    process.kill(process.pid, signal);
  });
}

let server;
try {
  server = selectedServer(process.env);
} catch (error) {
  process.stderr.write(`Dure orchestration: ${error.message}\n`);
  process.exitCode = 1;
}
if (server) {
  serve(server);
} else if (server === null) {
  const note = unselectedNote(process.env);
  if (note !== null) process.stderr.write(note);
  serveNoTools();
}
