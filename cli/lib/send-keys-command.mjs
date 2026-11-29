import { parseArgs } from "node:util";
import { runBoundedCommand } from "./bounded-command.mjs";
import { matchingAgents } from "./client-registry.mjs";
import { resolveLocalManagedInputBinding } from "./exact-session-input.mjs";
import { controllableHmuxBinding, managedInputFenceJson } from "./managed-input-binding.mjs";
import { supportsHmuxCapability } from "./runtime-diagnostics.mjs";
import { extractDraftGuard, warnUnguardedDelivery } from "./draft-guard-options.mjs";

/** `hmux command-input` guards a key batch with --draft-guard-wait-ms. */
const DRAFT_GUARDED_KEY_CAPABILITY = "draft_guarded_key_input_v1";
/** The Hmux process budget beyond any draft wait it is asked for. */
const KEY_BATCH_TIMEOUT_MS = 15_000;
const MODIFIER = /^(?:Ctrl\+|C-|Alt\+|M-|Shift\+|S-)/;

const HELP = `dure send-keys — Send semantic keys to a local managed agent

Usage: dure send-keys <name|project/name|session-id> <key...> [options]
       dure send-keys <session-id> <key...> --workspace ID [options]

Options:
  --draft-wait SECONDS   Wait up to SECONDS (0-60, default 30) before keys with Enter
                         for unsubmitted user input or an open prompt or dialog to clear
  --ignore-draft         Write keys with Enter even then (Enter answers what is open)
  --workspace ID         Exact local managed Session scope, independent of the registry
  --json                 Print the delivery receipt as JSON
  -h, --help             Show this help

Examples:
  dure send-keys worker C-c
  dure send-keys worker Up Enter --json
  dure send-keys worker Ctrl+Left Shift+Tab
  dure send-keys session-1 Down Enter --workspace workspace-1 --json

Keys: Enter, Tab, Escape (Esc), Backspace, Space, Up, Down, Left, Right,
      Home, End, PageUp, PageDown, Insert, Delete, F1..F12, ASCII letters/digits.
Modifiers: Ctrl+ / C-, Alt+ / M-, Shift+ / S- (combinations allowed).
Use dure send for literal text, files, and stdin; no Enter is added here.

A batch with Enter (or Ctrl+M or Ctrl+J, which submit the same way) is guarded as
dure send and dure enter are: while the user has typed text they have not submitted,
or the agent reports a question or approval prompt, or shows a dialog its program
reports open, it waits up to --draft-wait and then fails with hmux_input_draft_pending
and nothing written. The batch is one Host write, so none of its keys reaches the
prompt either, except each Escape: Escape is never guarded and goes on its own
before the keys after it (in one write, Escape then Enter would read as Alt+Enter).
--ignore-draft writes the keys as typed: Enter then submits what the user typed, or
answers an open prompt or dialog with whatever it has selected, so use it only when
the user asks. Keys without Enter, such as C-c, Escape or arrows, are always written
as typed. A session whose Host predates guarded keys gets them as typed, with a
warning on stderr; restart it to guard them.

Requires a local managed terminal and a current Hmux CLI. Headless Runs do not
need a pane or client registration: use their exact Session ID and --workspace.
--workspace selects an exact Session directly, independent of registry names.
SSH, structured chat input, and standalone terminals are not supported.
The Host encodes keys using the terminal's current keyboard mode.
Up to 64 ordered keys. A guarded batch is one write apart from each Escape; any
other batch is written key by key and is not atomic. JSON reports delivery only,
including a completed prefix on failure. Uncertain keys are never retried.
`;

function failure(code, message, deliveryState = "not_written") {
  return { ok: false, error: { code, message, deliveryState } };
}

function decode(text) {
  try { return JSON.parse(text); } catch { return null; }
}

/** Whether a key submits what stands at the prompt: Enter with any modifier,
 * or Ctrl+M or Ctrl+J, which a terminal without key reporting sends as the
 * same byte. */
function submitsInput(name) {
  let base = name;
  let control = false;
  for (let prefix; (prefix = MODIFIER.exec(base)?.[0]);) {
    control ||= prefix === "Ctrl+" || prefix === "C-";
    base = base.slice(prefix.length);
  }
  return base === "Enter" || (control && /^[mj]$/i.test(base));
}

/** One record per key: consecutive records for keys written one by one.
 * Only a guarded request reports a guarded batch, whose keys share the record
 * of the write they went in: one write (`atomic`), or more where an Escape
 * went on its own. */
function validReceipt(payload, binding, count, guardRequested) {
  const receipt = payload?.receipt;
  if (payload?.schemaVersion !== 1 || payload.ok !== true ||
    payload.sessionId !== binding.sessionId || payload.workspaceId !== binding.workspaceId ||
    receipt?.terminalEpoch !== binding.stopFence.terminalEpoch ||
    !Array.isArray(receipt.keys) || receipt.keys.length !== count) return false;
  const guarded = guardRequested && receipt.draftGuarded === true;
  if (guardRequested ? typeof receipt.draftGuarded !== "boolean" : receipt.draftGuarded !== undefined) return false;
  let previous;
  let oneWrite = true;
  const ordered = receipt.keys.every((record) => {
    if (record?.state !== "written_to_pty" || typeof record.recordId !== "string" ||
      !/^[1-9][0-9]{0,19}$/.test(record.recordId)) return false;
    const id = BigInt(record.recordId);
    const valid = id <= 18_446_744_073_709_551_615n &&
      (previous === undefined || (guarded ? id >= previous : id === previous + 1n));
    oneWrite &&= previous === undefined || id === previous;
    previous = id;
    return valid;
  });
  return ordered && receipt.atomic === (guarded && oneWrite ? true : undefined);
}

const DRAFT_PENDING_HINT = " Retry later (raise --draft-wait to wait longer). --ignore-draft writes the keys" +
  " anyway, and an Enter then answers what is open; use it only when the user asks for that.";

async function sendKeys(args, { loadRegistry, hmuxCommand, channel }) {
  let guard;
  let parsed;
  try {
    guard = extractDraftGuard(args);
    parsed = parseArgs({ args: guard.remaining, allowPositionals: true,
      options: { json: { type: "boolean" }, workspace: { type: "string" } } });
  } catch (error) { return failure("invalid_arguments", error.message); }
  const [name, ...keys] = parsed.positionals;
  if (!name || keys.length < 1 || keys.length > 64 || parsed.values.workspace?.trim() === "") {
    return failure("invalid_arguments", "Specify one recipient and 1..64 keys. See dure send-keys --help.");
  }
  const workspaceId = parsed.values.workspace;
  const matches = workspaceId === undefined ? matchingAgents(loadRegistry(), name) : [];
  if (matches.length > 1) {
    return failure("target_not_unique", "Recipient matches multiple agents; use project/name or an exact Session ID with --workspace.");
  }
  const agent = matches[0];
  const executable = hmuxCommand();
  let binding;
  if (agent) binding = controllableHmuxBinding(agent);
  else {
    if (process.env.DURE_BACKEND_PROFILE?.trim()) {
      return failure("unsupported_target", "Exact Session keys require the local Hmux runtime; a backend profile is not supported.");
    }
    try {
      binding = await resolveLocalManagedInputBinding({sessionId:name, workspaceId, hmuxCommand:executable, channel});
    } catch (error) { return failure(error.code ?? "target_unavailable", error.message); }
  }
  const fence = managedInputFenceJson(binding);
  if (binding?.source !== "local" || !fence) {
    return failure("unsupported_target", "Named keys require a local managed terminal with a complete generation fence.");
  }
  const target = { ...(agent ? {agentId:agent.id} : {}), sessionId: binding.sessionId, workspaceId: binding.workspaceId };
  const probe = await runBoundedCommand([executable, "capabilities", "--json"], { timeoutMs: 2500 });
  const manifest = probe.kind === "success" ? decode(probe.stdout) : null;
  if (!supportsHmuxCapability(manifest, "semantic_key_input_v1")) {
    return { ...failure("capability_unavailable", "Hmux semantic_key_input_v1 is unavailable; update the channel runtime."), target };
  }
  // Only a batch that submits waits for the person; other keys go as typed.
  const draftGuard = keys.some(submitsInput) ? guard.draftGuard : null;
  const guardRequested = Boolean(draftGuard) && supportsHmuxCapability(manifest, DRAFT_GUARDED_KEY_CAPABILITY);
  const result = await runBoundedCommand([executable, "--json", "command-input",
    "--target", binding.sessionId, "--workspace", binding.workspaceId, "--expected-fence-json", fence,
    ...(guardRequested ? ["--draft-guard-wait-ms", String(draftGuard.waitMs)] : []),
    ...keys.flatMap((key) => ["--key", key])],
  { timeoutMs: KEY_BATCH_TIMEOUT_MS + (guardRequested ? draftGuard.waitMs : 0) });
  const payload = decode(result.stdout);
  if (result.kind === "success" && validReceipt(payload, binding, keys.length, guardRequested)) {
    if (draftGuard && payload.receipt.draftGuarded !== true) {
      warnUnguardedDelivery("dure send-keys", name, guardRequested
        ? "its Hmux runtime predates draft-guarded keys. Restart that session"
        : "the selected hmux predates draft-guarded keys. Update Hmux");
    }
    return { ok: true, target, receipt: payload.receipt };
  }
  if (payload?.schemaVersion === 1 && payload.ok === false && typeof payload.error?.code === "string") {
    const error = payload.error.code === "hmux_input_draft_pending"
      ? { ...payload.error, message: `${payload.error.message}.${DRAFT_PENDING_HINT}` }
      : payload.error;
    return { ok: false, target, error, ...(payload.receipt ? { receipt: payload.receipt } : {}) };
  }
  return { ...failure("delivery_outcome_unknown",
    "No valid final key receipt was returned. Inspect the target before sending again.", "outcome_unknown"), target };
}

export async function runSendKeysCommand(args, dependencies) {
  if (args[0] === "--help" || args[0] === "-h") {
    process.stdout.write(HELP);
    return;
  }
  const report = { apiVersion: "dure.send-keys/v1", ...await sendKeys(args, dependencies) };
  if (args.includes("--json")) process.stdout.write(`${JSON.stringify(report)}\n`);
  else if (report.ok) {
    const guarded = report.receipt.atomic === true ? " (one draft-guarded write)"
      : report.receipt.draftGuarded === true ? " (draft-guarded, each Escape on its own)" : "";
    process.stdout.write(`Sent ${report.receipt.keys.length} key(s) · written_to_pty${guarded}\n`);
  }
  if (!report.ok) {
    process.stderr.write(`${report.error.code}: ${report.error.message} (${report.error.deliveryState})\n`);
    process.exitCode = 1;
  }
}
