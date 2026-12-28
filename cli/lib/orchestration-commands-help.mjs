// The `dure orchestration` commands, which reach the durable interaction
// service from the shell, in the command-help.mjs shape.

/** The `dure orchestration` subcommands; `dure orch` is the same group. */
export const ORCH_COMMANDS = Object.freeze({
  command: "dure orchestration",
  title: "dure orchestration — durable interaction service client",
  rows: [
    {
      name: "events-canary",
      usage: [
        "dure orchestration events-canary --session-file PATH [--backend ID] [--after N] [--limit N] [--timeout-ms N] [--json]",
      ],
      summary: ["Observe an existing exact session's events without enrolling, acknowledging or repairing it"],
    },
    {
      name: "invoke",
      usage: ["dure orchestration invoke <method> '<body-json>' [--backend ID] [--json]"],
      summary: ["Call the same versioned API on local, SSH or hosted backends"],
    },
    {
      name: "tool",
      usage: ["dure orchestration tool <tool-name> ['<arguments-json>'] [--provider claude|codex|antigravity|cursor] [--json]"],
      summary: ["Run a dure-orchestration MCP tool when the MCP server is unavailable"],
    },
    {
      name: "status",
      usage: ["dure orchestration status [--json] [--repo PATH] [--backend ID] [--timeout-ms N] [--cache-ms N]"],
      summary: ["Read combined CI and host status independently of the app"],
    },
    {
      name: "health",
      usage: ["dure orchestration health [--json] [--repo PATH] [--backend ID] [--timeout-ms N] [--cache-ms N]"],
      summary: ["Exit 0 healthy, 1 degraded, 2 unknown"],
    },
  ],
  notes: [
    {
      about: ["events-canary"],
      text: `events-canary's --session-file must contain WorkflowSessionGenerationV1 from the
selected session receipt.
Defaults: after=0, limit=10 (maximum 128), timeout-ms=10000 (maximum 30000).
An empty window does not certify prompt delivery or a usable pane.`,
    },
    {
      about: ["invoke"],
      text: `invoke reaches the selected local or SSH backend; DURE_ORCHESTRATION_ENDPOINT
selects a hosted HTTPS authority instead. Methods are dotted, for example
interaction.open, interaction.get, interaction.progress, interaction.answer,
events.read, dispatch.complete, dispatch.context.get. The body is the method's
body without the MCP wrapper. events.read with an acknowledgement does not move
the local cursor checkpoint; use 'orchestration tool orchestration_events_read'
for that.
dispatch.deadline.set: exact target, writeCapability, expectedDispatchRevision,
  idempotencyKey, dueAtMs (Unix ms or null to clear), changedAtMs, schemaVersion: 1.
dispatch.deadline.get: exact target, readCapability, schemaVersion: 1.
Copy capabilities/revision from dispatch context; see 'dure skills get dure orchestration'.
Overdue deadlines queue coordinator attention; they never interrupt a worker.`,
    },
    {
      about: ["tool"],
      text: `tool runs one dure-orchestration MCP tool from the shell when the provider could
not connect the MCP server. Arguments are the MCP tool's own (default {}), and
the same handler runs, so orchestration_context_get_current resolves this
Session and orchestration_events_read
'{"acknowledgement":{"through":N,"idempotencyKey":"K"}}' advances the local
cursor checkpoint. The provider defaults to the one this shell runs under
(Claude Code, or an Antigravity or Cursor session Dure started) or the only installed
integration.`,
    },
    {
      about: ["tool", "invoke"],
      text: `Context lookup failures include reasonCode and disposition. retry_same keeps
the current Dispatch; it does not authorize a reset or a new Run. If the reason
is hmux_runtime_identity_changed, restart the Dure app that owns the backend
and reconnect the tools before retrying. See 'dure skills get dure orchestration'.`,
    },
    { text: "dure orch runs the same commands." },
  ],
});

const RETIRED_MAILBOX_COMMANDS = new Set(["send", "inbox", "check", "ask", "task", "gate", "reset", "dispatch"]);

/** Why `dure orchestration <name>` is refused when `name` was a subcommand of
 * the file mailbox, retired with it; undefined for any other name. */
export function fileMailboxRefusal(name) {
  if (!RETIRED_MAILBOX_COMMANDS.has(name)) return undefined;
  return (
    `orchestration subcommand '${name}' was retired with the file mailbox; it never reads or writes ~/.dure/orchestration.json.\n` +
    "Use 'dure orchestration invoke' or the shared MCP client; terminal input is not an orchestration transport."
  );
}
