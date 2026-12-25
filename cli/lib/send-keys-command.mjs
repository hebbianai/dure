import { parseArgs } from "node:util";
import { listedAgentBackend } from "./backend-query-context.mjs";
import { runBoundedCommand } from "./bounded-command.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { locateAgent } from "./agent-current-session.mjs";
import { CAPABILITY_MISSING } from "./backend-request-failure.mjs";
import { resolveLocalManagedInputBinding } from "./exact-session-input.mjs";
import { ambiguousSelectionText, chooseLiveAgent, runtimeStateLabel } from "./run-agent-selection.mjs";
import { controllableHmuxBinding, managedInputFenceJson } from "./managed-input-binding.mjs";
import { supportsHmuxCapability } from "./runtime-diagnostics.mjs";
import { extractKeysDraftGuard, warnUnguardedDelivery } from "./draft-guard-options.mjs";
import { sessionCensus, wholeSessionPair } from "./session-pair.mjs";
import { idBeginning, shortForm } from "./short-id.mjs";

/** `hmux command-input` guards each submitting key of a batch, with the keys
 * before it, as one write with --draft-guard-wait-ms. */
const DRAFT_GUARDED_KEY_CAPABILITY = "draft_guarded_key_input_v1";
/** It also guards the keys after the last submitting key through the last
 * digit, which chooses an option without Enter, where the session's Host
 * guards keys; elsewhere the receipt names that digit (`unguardedKeyIndex`). */
const DRAFT_GUARDED_OPTION_KEY_CAPABILITY = "draft_guarded_option_key_input_v1";
/** The Hmux process budget beyond any draft wait it is asked for. */
const KEY_BATCH_TIMEOUT_MS = 15_000;
const MODIFIER = /^(?:Ctrl\+|C-|Alt\+|M-|Shift\+|S-)/;

const HELP = `dure send-keys — Send semantic keys to a local managed agent

Usage: dure send-keys <name|project/name|session-id> <key...> [options]
       dure send-keys <session-id> <key...> --workspace ID [options]

Options:
  --draft-wait SECONDS   Wait up to SECONDS (0-60, default 30) before keys with Enter or
                         a digit for unsubmitted user input or an open prompt or dialog
                         to clear
  --ignore-draft         Write those keys as typed even then: they answer the user's open
                         question or dialog, so use it only when the user asked you to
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

Enter (or Ctrl+M or Ctrl+J, which submit the same way) is guarded as dure enter is,
together with the keys before it: they are one Host write, admitted only while the
user has no typed text they have not submitted, the agent reports no question or
approval prompt, no dialog its program reports is open, and nothing their last Enter
opened may still be on screen. Otherwise it waits up to
--draft-wait and fails with hmux_input_draft_pending, so none of those keys reaches
the prompt. Each Enter makes its own write ('y Enter n Enter' is two), so a refusal
leaves the earlier writes done and reports the keyIndex to resend from. A digit picks
an option in a dialog without Enter, so after the last Enter the keys through the
last digit are one more guarded write ('Down 2' is one). Keys after those, and
batches with neither, such as C-c, Escape or arrows, are written as typed. Escape
cannot go before Enter or a digit in one write (a program reads it with the next
key, Escape then Enter as Alt+Enter): send it on its own first, as in
'dure send-keys worker Escape', then 'dure send-keys worker Up Enter'.
--ignore-draft writes every key as typed: Enter then submits what the user typed,
and Enter or a digit answers an open question, approval prompt or dialog meant for the
user. It is the one way past such a dialog (dure send and dure enter --ignore-draft wait
for it and never answer it), so use it only when the user asked you to answer it, and
never for a question whether to trust a folder: only the user answers that. A session whose Host predates guarded keys gets them as typed, with a warning on stderr;
restart it to guard them.

Requires a local managed terminal and a current Hmux CLI. Headless Runs do not
need a pane or client registration: use their exact Session ID and --workspace.
--workspace selects an exact Session directly, independent of registry names.
SSH, structured chat input, and standalone terminals are not supported.
The Host encodes keys using the terminal's current keyboard mode.
Up to 64 ordered keys; only a batch that is one guarded write is atomic. JSON reports
delivery only, including a completed prefix on failure. Uncertain keys are never
retried.
`;

function failure(code, message, deliveryState = "not_written") {
  return { ok: false, error: { code, message, deliveryState } };
}

function decode(text) {
  try { return JSON.parse(text); } catch { return null; }
}

/** A key name without its modifiers, and whether Ctrl is among them. */
function baseKey(name) {
  let base = name;
  let control = false;
  for (let prefix; (prefix = MODIFIER.exec(base)?.[0]);) {
    control ||= prefix === "Ctrl+" || prefix === "C-";
    base = base.slice(prefix.length);
  }
  return { base, control };
}

/** Whether a key submits what stands at the prompt: Enter with any modifier,
 * or Ctrl+M or Ctrl+J, which a terminal without key reporting sends as the
 * same byte. */
function submitsInput(name) {
  const { base, control } = baseKey(name);
  return base === "Enter" || (control && /^[mj]$/i.test(base));
}

/** Whether a key chooses an option in a dialog: one that submits, which
 * confirms the option selected, or a digit with any modifier, which picks its
 * numbered option without Enter, as Claude Code's dialogs take `1`. Hmux
 * guards the same keys. */
function choosesOption(name) {
  return submitsInput(name) || /^[0-9]$/.test(baseKey(name).base);
}

/** The index of the first digit after the batch's last submitting key,
 * which only an hmux that guards digits guards, or undefined. */
function digitAfterLastSubmit(keys) {
  const after = keys.findLastIndex(submitsInput) + 1;
  const index = keys.slice(after).findIndex(choosesOption);
  return index < 0 ? undefined : after + index;
}

/** Why keys that choose an option reached the terminal as typed, when the
 * guard was asked for, or null when every one was guarded. `typedDigit` is
 * the digit the selected hmux could not guard. */
function unguardedCause({ draftGuard, guardRequested, typedDigit }, receipt) {
  if (draftGuard && receipt.draftGuarded !== true) {
    return guardRequested ? "its Hmux runtime predates draft-guarded keys. Restart that session"
      : "the selected hmux predates draft-guarded keys. Update Hmux";
  }
  const typed = (who) => `${who} predates draft-guarded digits, so the digit at keyIndex`;
  if (typedDigit !== undefined) return `${typed("the selected hmux")} ${typedDigit} was written as typed. Update Hmux`;
  return Number.isInteger(receipt.unguardedKeyIndex)
    ? `${typed("its Hmux runtime")} ${receipt.unguardedKeyIndex} was written as typed. Restart that session`
    : null;
}

/** One record per key. Keys written as typed take consecutive records. Only
 * a guarded request reports guarded writes, whose keys share their write's
 * record, which may follow refused attempts: the records only need to be in
 * order, and the batch is `atomic` exactly when it is one write. Only a
 * guarded batch names a digit its Host could not guard. */
function validReceipt(payload, binding, count, guardRequested) {
  const receipt = payload?.receipt;
  if (payload?.schemaVersion !== 1 || payload.ok !== true ||
    payload.sessionId !== binding.sessionId || payload.workspaceId !== binding.workspaceId ||
    receipt?.terminalEpoch !== binding.stopFence.terminalEpoch ||
    !Array.isArray(receipt.keys) || receipt.keys.length !== count) return false;
  const guarded = guardRequested && receipt.draftGuarded === true;
  if (guardRequested ? typeof receipt.draftGuarded !== "boolean" : receipt.draftGuarded !== undefined) return false;
  const unguarded = receipt.unguardedKeyIndex;
  if (unguarded !== undefined && !(guarded && Number.isInteger(unguarded) && unguarded >= 0 && unguarded < count)) {
    return false;
  }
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

/** What to do about keys the guard refused: retry them, naming what was
 * already written, or override with the user's consent. */
function draftPendingHint(error, keys) {
  const index = error.keyIndex;
  const resume = error.deliveryState === "partial" && Number.isInteger(index)
    ? ` Written: ${keys.slice(0, index).join(" ")}. Once it clears, send only ${keys.slice(index).join(" ")}`
    : " Retry later";
  return `${resume} (raise --draft-wait to wait longer). --ignore-draft writes the keys anyway, and an` +
    " Enter or a digit then answers what is open, the user's own question included; use it only when" +
    " the user asked you to answer it.";
}

/** A key that encodes a lone ESC before an Enter or a digit in one guarded
 * write. */
function escapeBeforeChoice(name, keys, index, workspaceId) {
  const scope = workspaceId === undefined ? "" : ` --workspace ${workspaceId}`;
  const command = (part) => `dure send-keys ${name} ${part.join(" ")}${scope}`;
  return failure("invalid_arguments", `${keys[index]} cannot go before Enter or a digit in one guarded write: a program` +
    " reads it together with the next key (Escape then Enter as Alt+Enter). Send it on its own first:" +
    ` '${command(keys.slice(0, index + 1))}', then '${command(keys.slice(index + 1))}'.`);
}

/** The local terminal Session `name` means where the app's list has no running
 * Agent of that name: `{ agentId, session }` for the Agent this computer's
 * backend finds by it, wherever an account move or a restart put it, or
 * `{ failure }`. Anything else may be a Session ID, whole or its beginning:
 * `{ session }`, with `notAgent` where the backend couldn't say. A whole
 * generated Session ID asks no backend. */
async function unlistedSession(name, keys, { registry, requestBackend = performBackendProfileRequest, resolveBackend }) {
  const asSession = async (notAgent) => {
    const { error, ...session } = await wholeSessionPair({ sessionId: name, alone: true, registry, list: sessionCensus });
    return error ? { failure: failure("target_not_unique", error.message) } : { session, notAgent };
  };
  const generated = idBeginning(name);
  if (generated && !shortForm(name) && !["agent-", "spawn-"].includes(generated.kind)) return { session: { sessionId: name } };
  const backend = await resolveBackend(name);
  if (!backend?.profile || backend.error) return asSession();
  const { agent, observation, session, error } = await locateAgent({ selector: name, backend, requestBackend,
    retry: (agentId) => ["send-keys", agentId, ...keys] }).catch((failed) => ({ error: failed }));
  if (error?.candidates) return { failure: failure("target_not_unique", ambiguousSelectionText(error)) };
  if (error?.code === "run_not_found" || CAPABILITY_MISSING.has(error?.code)) return asSession();
  if (error) return asSession(`Could not ask the backend where ${name} runs (${error.code ?? "request_failed"}).`);
  if (session) return { agentId: agent.agentId, session };
  return { failure: failure("unsupported_target",
    `${agent.name ?? agent.agentId} runs in no terminal on this backend (${runtimeStateLabel(observation)}).`) };
}

async function sendKeys(args, { loadRegistry, hmuxCommand, channel, resolveBackend = listedAgentBackend, requestBackend }) {
  let guard;
  let parsed;
  try {
    guard = extractKeysDraftGuard(args);
    parsed = parseArgs({ args: guard.remaining, allowPositionals: true,
      options: { json: { type: "boolean" }, workspace: { type: "string" } } });
  } catch (error) { return failure("invalid_arguments", error.message); }
  const [typed, ...keys] = parsed.positionals;
  if (!typed || keys.length < 1 || keys.length > 64 || parsed.values.workspace?.trim() === "") {
    return failure("invalid_arguments", "Specify one recipient and 1..64 keys. See dure send-keys --help.");
  }
  // A Session and workspace as `dure ls` shows them, by their beginnings.
  const registry = parsed.values.workspace === undefined ? loadRegistry() : undefined;
  const pair = parsed.values.workspace === undefined ? { sessionId: typed }
    : await wholeSessionPair({ sessionId: typed, workspaceId: parsed.values.workspace, list: sessionCensus });
  if (pair.error) return failure("target_not_unique", pair.error.message);
  const { sessionId: name, workspaceId } = pair;
  const { agent, error } = workspaceId !== undefined ? {} : await chooseLiveAgent({ selector: name, registry, strict: true,
    callerSessionId: process.env.HMUX_SESSION_ID, backendOf: resolveBackend, requestBackend,
    retry: (agentId) => ["send-keys", agentId, ...keys] });
  if (error) return failure("target_not_unique", error.candidates ? ambiguousSelectionText(error) : error.message);
  const executable = hmuxCommand();
  let binding;
  let agentId = agent?.id;
  if (agent) binding = controllableHmuxBinding(agent);
  else {
    if (process.env.DURE_BACKEND_PROFILE?.trim()) {
      return failure("unsupported_target", "Exact Session keys require the local Hmux runtime; a backend profile is not supported.");
    }
    const found = workspaceId === undefined ? await unlistedSession(name, keys, { registry, requestBackend, resolveBackend })
      : { session: { sessionId: name, workspaceId } };
    if (found.failure) return found.failure;
    agentId = found.agentId;
    try {
      binding = await resolveLocalManagedInputBinding({
        ...found.session, hmuxCommand: executable, channel, notAgent: found.notAgent });
    } catch (error) { return failure(error.code ?? "target_unavailable", error.message); }
  }
  const fence = managedInputFenceJson(binding);
  if (binding?.source !== "local" || !fence) {
    return failure("unsupported_target", "Named keys require a local managed terminal with a complete generation fence.");
  }
  const target = { ...(agentId ? { agentId } : {}), sessionId: binding.sessionId, workspaceId: binding.workspaceId };
  const probe = await runBoundedCommand([executable, "capabilities", "--json"], { timeoutMs: 2500 });
  const manifest = probe.kind === "success" ? decode(probe.stdout) : null;
  if (!supportsHmuxCapability(manifest, "semantic_key_input_v1")) {
    return { ...failure("capability_unavailable", "Hmux semantic_key_input_v1 is unavailable; update the channel runtime."), target };
  }
  // Only a batch with a key the selected hmux guards waits for the person;
  // other keys go as typed. An hmux that predates guarded digits guards submits.
  const digitsGuarded = supportsHmuxCapability(manifest, DRAFT_GUARDED_OPTION_KEY_CAPABILITY);
  const typedDigit = digitsGuarded ? undefined : digitAfterLastSubmit(keys);
  const draftGuard = keys.some(digitsGuarded ? choosesOption : submitsInput) ? guard.draftGuard : null;
  const guardRequested = Boolean(draftGuard) && supportsHmuxCapability(manifest, DRAFT_GUARDED_KEY_CAPABILITY);
  const result = await runBoundedCommand([executable, "--json", "command-input",
    "--target", binding.sessionId, "--workspace", binding.workspaceId, "--expected-fence-json", fence,
    ...(guardRequested ? ["--draft-guard-wait-ms", String(draftGuard.waitMs)] : []),
    ...keys.flatMap((key) => ["--key", key])],
  { timeoutMs: KEY_BATCH_TIMEOUT_MS + (guardRequested ? draftGuard.waitMs : 0) });
  const payload = decode(result.stdout);
  if (result.kind === "success" && validReceipt(payload, binding, keys.length, guardRequested)) {
    // A guarded receipt names the digit its batch left typed, whichever side could not guard it.
    const receipt = typedDigit !== undefined && payload.receipt.draftGuarded === true
      ? { ...payload.receipt, unguardedKeyIndex: typedDigit } : payload.receipt;
    const cause = guard.draftGuard ? unguardedCause({ draftGuard, guardRequested, typedDigit }, receipt) : null;
    if (cause) warnUnguardedDelivery("dure send-keys", name, cause);
    return { ok: true, target, receipt };
  }
  if (payload?.schemaVersion === 1 && payload.ok === false && typeof payload.error?.code === "string") {
    if (payload.error.code === "hmux_key_input_escape_before_submit" && Number.isInteger(payload.error.keyIndex) &&
      !payload.receipt?.keys?.length) {
      return { ...escapeBeforeChoice(name, keys, payload.error.keyIndex, workspaceId), target };
    }
    const error = payload.error.code === "hmux_input_draft_pending"
      ? { ...payload.error, message: `${payload.error.message}${draftPendingHint(payload.error, keys)}` }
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
      : report.receipt.draftGuarded === true ? " (draft-guarded)" : "";
    process.stdout.write(`Sent ${report.receipt.keys.length} key(s) · written_to_pty${guarded}\n`);
  }
  if (!report.ok) {
    process.stderr.write(`${report.error.code}: ${report.error.message} (${report.error.deliveryState})\n`);
    process.exitCode = 1;
  }
}
