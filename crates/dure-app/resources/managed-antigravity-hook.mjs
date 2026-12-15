import { reportManagedHook } from "./managed-hook-report.mjs";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import { pathToFileURL } from "node:url";

const runtime = "__DURE_HMUX_RUNTIME_EXECUTABLE__";
const fenceKeys = ["workspace_id", "session_id", "runner_principal", "runner_instance",
  "channel_epoch", "host_instance_id", "terminal_epoch"];
const conversationIdPattern = /^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/iu;
/** The `terminationReason`s agy (1.5.30) is known to end a turn with. */
const knownTerminations = new Set(["NO_TOOL_CALL", "ERROR", "USER_CANCELED", "MAX_INVOCATIONS"]);

/** A `terminationReason` as a diagnostic may name it: agy's identifier, never
 * other text. */
function terminationName(reason) {
  if (reason === undefined) return "none";
  return typeof reason === "string" && /^[A-Z][A-Z\d_]{0,63}$/u.test(reason) ? reason : `not a name (${typeof reason})`;
}

/** What an agy hook event says about the agent's turn. agy (1.5.30) sends
 * every event `conversationId` and, for a subagent, the `rootConversationId`
 * of the conversation that started it. `Stop` ends the execution loop with a
 * `terminationReason`; `fullyIdle` is false while background work it started
 * still runs. A turn that ended in `ERROR` is an error the Host keeps, which
 * Dure reads beside the account's usage to tell a used-up quota (#1925). A
 * reason Dure does not know is noted by its name alone, so a later version
 * can read a quota stop from agy itself. */
export function normalizeAntigravityReport(input, environment, note = (line) => process.stderr.write(`${line}\n`)) {
  const fence = Object.fromEntries(fenceKeys.map((key) => [key, environment[`HMUX_${key.toUpperCase()}`]]));
  if (fenceKeys.some((key) => typeof fence[key] !== "string" || !fence[key])) return;
  if (!input || typeof input.conversationId !== "string" || !conversationIdPattern.test(input.conversationId)) return;
  // A subagent runs in the same terminal; only the root conversation is the agent's.
  if (input.rootConversationId !== undefined && input.rootConversationId !== input.conversationId) return;
  let activity = "working";
  let attention = "none";
  let completed = false;
  switch (input.hookEventName) {
    case "PreInvocation":
    case "PostToolUse":
      break;
    case "Stop":
      if (input.fullyIdle !== true) return;
      activity = "waiting";
      completed = input.terminationReason === "NO_TOOL_CALL";
      if (input.terminationReason === "ERROR") attention = "error";
      if (!knownTerminations.has(input.terminationReason)) {
        note(`Dure Antigravity lifecycle: a turn ended with a terminationReason Dure does not know: ${terminationName(input.terminationReason)}`);
      }
      break;
    default:
      return;
  }
  return {
    schema: "hmux-managed-agent-state-report-v1", schemaVersion: 1, expectedFence: fence,
    report: {
      request_id: randomUUID(), identity_only: false, activity, attention,
      turn_completed: completed,
      ...(activity === "working" ? { working_ttl_ms: "86400000" } : {}),
      conversation_identity: { provider_id: "antigravity", conversation_id: input.conversationId },
    },
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  await reportManagedHook(runtime, normalizeAntigravityReport, "Antigravity");
}
