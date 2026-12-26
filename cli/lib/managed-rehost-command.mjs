import { existsSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { runBoundedCommand } from "./bounded-command.mjs";
import { resolveLocalBackendExecutable } from "./local-backend.mjs";
import { MANAGED_REHOST_SOURCE_GUIDANCE, managedRehostIdentity, matchesManagedRehostSource } from "./managed-rehost-identity.mjs";
import { supportsReplacementStart } from "./managed-rehost-source-host.mjs";
import { collectManagedRehostStatus } from "./managed-rehost-status.mjs";

const NATIVE_TIMEOUT_MS = 45_000;
const PREFLIGHT_TIMEOUT_MS = 10_000;
/** How long one command keeps reading the journal of an operation that is still executing. */
export const MANAGED_REHOST_SETTLE_MS = 60_000;
const SETTLE_POLL_MS = 2_000;

const commands = {
  start: "managed-rehost-start",
  retry: "managed-rehost-reconcile",
};
const help = (action) =>
  `dure hmux rehost ${action} ${action === "retry" ? "[<original-session-id> --workspace ID]" : "<original-session-id> --workspace ID"} --operation-id ID --confirm-restart [--json]`;

/** A refusal proving this exact operation is executing now under its journal lock. */
function heldByAnotherExecutor(response) {
  if (response.kind !== "nonzero") return false;
  try {
    const refusal = JSON.parse(response.stdout);
    return refusal?.state === "refused" && refusal.error?.code === "hmux_recovery_busy";
  } catch {
    return false;
  }
}

/** The broker's definite refusal, when it returned one, so callers can name a reason. */
function nativeRefusal(response) {
  if (response.kind !== "nonzero") return undefined;
  try {
    const refusal = JSON.parse(response.stdout);
    return refusal?.state === "refused" && typeof refusal.error?.code === "string" ? refusal.error : undefined;
  } catch {
    return undefined;
  }
}

/** This CLI's control plane, which owns Dure's launch shape. */
function installedControlPlane() {
  try {
    return resolveLocalBackendExecutable(fileURLToPath(new URL("../dure.mjs", import.meta.url)));
  } catch {
    return undefined;
  }
}

/**
 * Hmux replays the session's recorded recipe after it retires the source, and
 * cannot see which arguments are Dure's: the provider behind its launch
 * wrapper, or the directory that puts `dure` on the provider's PATH. Ask the
 * control plane first whether that recorded provider program still exists,
 * and which replacement launch to journal when the recorded one is outdated,
 * or names another model or effort than the conversation last ran on.
 * Only a definite refusal stops the start: a control plane that is absent,
 * older than the check, or unable to read the recipe leaves it to Hmux, and
 * a Hmux that cannot start with a replacement replays the recipe as recorded.
 */
async function managedRehostPreflight(source, { conversationId, controlPlane, command, run }) {
  if (!controlPlane || !existsSync(controlPlane)) return {};
  const response = await run(
    [controlPlane, "managed-rehost-preflight", "--session", source.sessionId, "--workspace", source.workspaceId,
      ...(conversationId ? ["--conversation", conversationId] : [])],
    { timeoutMs: PREFLIGHT_TIMEOUT_MS, maxCaptureBytes: 64 * 1024 },
  );
  let report;
  try {
    report = response.kind === "success" ? JSON.parse(response.stdout) : undefined;
  } catch {
    return {};
  }
  if (report?.state === "refused" && typeof report.error?.code === "string") return { refusal: report.error };
  const replacement = report?.state === "ready" ? report.replacement : undefined;
  return replacement && typeof replacement === "object" && await supportsReplacementStart({ command, run })
    ? { replacement }
    : {};
}

/**
 * Read the operation's journal until it records completion or the budget ends.
 * Observation never executes recovery, so waiting cannot run the operation twice.
 */
async function settleManagedRehost(identity, { command, run, now, sleep, budgetMs }) {
  const deadline = now() + budgetMs;
  let observation;
  for (;;) {
    const status = await collectManagedRehostStatus({
      sessionId: identity.source?.sessionId,
      workspaceId: identity.source?.workspaceId,
      operationId: identity.operationId,
      command,
      run,
    });
    if (status.ok) observation = status.result;
    if (observation?.state === "resolved" || now() >= deadline) return observation;
    await sleep(Math.min(SETTLE_POLL_MS, Math.max(1, deadline - now())));
  }
}

/** Native admission owns the source generation and every journaled replacement input. */
export async function collectManagedRehostCommand({
  action,
  sessionId,
  workspaceId,
  operationId,
  confirmRestart,
  expectedConversationId,
  requireHostAbsent = false,
  command,
  runtime = process.env.DURE_HMUX_RUNTIME_BIN?.trim(),
  controlPlane = installedControlPlane(),
  run = runBoundedCommand,
  settle: { now = Date.now, sleep = delay, budgetMs = MANAGED_REHOST_SETTLE_MS } = {},
}) {
  const failure = (code, message) => ({
    ok: false,
    operationId,
    error: { code, message },
  });
  const identity = managedRehostIdentity({ sessionId, workspaceId, operationId });
  if (
    !Object.hasOwn(commands, action) ||
    !identity || (action === "start" && !identity.source)
  ) {
    return failure(`rehost_${action}_request_invalid`, help(action));
  }
  const { refusal, replacement } = action === "start"
    ? await managedRehostPreflight(identity.source, { conversationId: expectedConversationId, controlPlane, command, run })
    : {};
  if (refusal) return failure(refusal.code, refusal.message);
  const execute = (subcommand) => run(
    [
      command,
      subcommand,
      ...identity.args,
      ...(confirmRestart ? ["--confirm-restart"] : []),
      ...(subcommand === commands.start && expectedConversationId ? ["--expected-conversation", expectedConversationId] : []),
      ...(subcommand === commands.start && requireHostAbsent ? ["--require-host-absent"] : []),
      ...(subcommand === commands.start && replacement ? ["--replacement-json", JSON.stringify(replacement)] : []),
      ...(runtime ? ["--runtime", runtime] : []),
      "--json",
    ],
    { timeoutMs: NATIVE_TIMEOUT_MS, maxCaptureBytes: 1024 * 1024 },
  );
  const sourceArgs = identity.source ? `${sessionId} --workspace ${workspaceId} ` : "";
  const statusCommand = `dure hmux rehost status ${sourceArgs}--operation-id ${operationId}`;
  const inspect = `Inspect the same operation with: ${statusCommand}${identity.source ? "" : `\n${MANAGED_REHOST_SOURCE_GUIDANCE}`}`;
  let response = await execute(commands[action]);
  const held = heldByAnotherExecutor(response);
  if (held || response.kind === "timeout") {
    // The runtime broker keeps executing after this client stops waiting, and a held
    // lock means another executor owns the operation now. Wait for its journaled
    // outcome instead of reporting an error. Only a completed journal is replayed, by
    // reconcile, which never admits an operation.
    const observation = await settleManagedRehost(identity, { command, run, now, sleep, budgetMs });
    if (observation?.state === "resolved") {
      response = await execute(commands.retry);
    } else if (held || observation?.state === "retry_required") {
      return {
        ok: true,
        operationId,
        state: "running",
        observation: observation ?? null,
        message: `Hmux is still applying this operation; nothing new was submitted. Check it with: ${statusCommand}${identity.source ? "" : `\n${MANAGED_REHOST_SOURCE_GUIDANCE}`}`,
      };
    }
  }
  if (response.kind !== "success") {
    const result = failure(
      `rehost_${action}_${response.kind}`,
      `Operation outcome is unknown; no additional operation was submitted. ${inspect}\n${(response.stderr || response.message || "").trim()}`,
    );
    const refusal = nativeRefusal(response);
    return refusal ? { ...result, error: { ...result.error, native: refusal } } : result;
  }
  let receipt;
  try {
    receipt = JSON.parse(response.stdout);
  } catch {
    /* Report an unknown outcome below. */
  }
  // Native receipt decoding owns lifecycle and generation validity. This boundary only
  // correlates the native command's envelope with the exact request we sent.
  if (
    !receipt ||
    receipt.operationId !== operationId ||
    !matchesManagedRehostSource(identity, receipt.sourceStopReceipt) ||
    typeof receipt.replacementReceipt?.sessionId !== "string" ||
    typeof receipt.replayed !== "boolean" ||
    !(
      (receipt.schema === "hmux-managed-rehost-v1" &&
        receipt.schemaVersion === 1) ||
      (receipt.schema === "managed-session-replacement-receipt-v2" &&
        receipt.schemaVersion === 2)
    )
  ) {
    return failure(
      `rehost_${action}_response_invalid`,
      `Operation outcome is unknown; Hmux did not return this exact receipt. ${inspect}`,
    );
  }
  return { ok: true, operationId, receipt };
}

export async function runManagedRehostCommand(opts, command) {
  const action = opts.rest[1];
  const unsupported =
    ![2, 3].includes(opts.rest.length) ||
    opts.backend !== undefined ||
    opts.fresh ||
    opts.permissionMode !== undefined ||
    opts.existingSessionId !== undefined ||
    opts.conversationId !== undefined ||
    Boolean(opts.name) ||
    opts.fromSession !== undefined ||
    opts.credentialReference !== undefined ||
    opts.credentialGeneration !== undefined ||
    opts.targetPanelId !== undefined ||
    opts.provider !== undefined ||
    opts.cwd !== undefined;
  const report = unsupported
    ? {
        ok: false,
        error: {
          code: `rehost_${action}_request_invalid`,
          message: `${help(action)}\nThe local native broker owns the target. Routing, pane, and replacement options are not supported.`,
        },
      }
    : await collectManagedRehostCommand({
        action,
        sessionId: opts.rest[2],
        workspaceId: opts.workspace,
        operationId: opts.operationId,
        confirmRestart: opts.confirmRestart,
        command,
      });
  const output = opts.json
    ? JSON.stringify(report.ok && !report.state ? report.receipt : report)
    : report.state === "running"
      ? `${report.operationId}: still running\n${report.message}`
      : report.ok
        ? `${report.operationId}: completed (${report.receipt.sourceStopReceipt.sessionId} -> ${report.receipt.replacementReceipt.sessionId}, replayed=${report.receipt.replayed})\nRecorded rehost completion; no pane was changed.`
        : `${report.error.code}: ${report.error.message}`;
  (report.ok ? process.stdout : process.stderr).write(`${output}\n`);
  if (!report.ok) process.exitCode = 1;
}
