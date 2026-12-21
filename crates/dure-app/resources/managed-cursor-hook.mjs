import { randomUUID } from "node:crypto";
import fs from "node:fs";
import { pathToFileURL } from "node:url";
import { reportManagedHook } from "./managed-hook-report.mjs";
import { enrollManagedLaunch } from "./managed-orchestration-launch.mjs";

const runtime = "__DURE_HMUX_RUNTIME_EXECUTABLE__";
const fenceKeys = ["workspace_id", "session_id", "runner_principal", "runner_instance",
  "channel_epoch", "host_instance_id", "terminal_epoch"];
const uuid = /^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/iu;
const mainConversation = (input) => input && typeof input.conversation_id === "string"
  && uuid.test(input.conversation_id) && input.is_background_agent !== true
  && input.agent_id == null && input.subagent_id == null;

// Cursor's conversation ID persists across turns; generation_id identifies one
// prompt. Only a completed stop counts as a completed turn. A tool finishing,
// a subprocess exiting or a cancelled generation does not.
export function normalizeCursorReport(input, environment) {
  const fence = Object.fromEntries(fenceKeys.map((key) => [key, environment[`HMUX_${key.toUpperCase()}`]]));
  if (fenceKeys.some((key) => typeof fence[key] !== "string" || !fence[key])) return;
  if (!mainConversation(input)) return;
  let activity = "waiting";
  let attention = "none";
  let completed = false;
  switch (input.hook_event_name) {
    case "sessionStart":
      // A delayed session-start hook must not end a turn already in flight.
      return {
        schema: "hmux-managed-agent-state-report-v1", schemaVersion: 1, expectedFence: fence,
        report: { request_id: randomUUID(), identity_only: true,
          conversation_identity: { provider_id: "cursor", conversation_id: input.conversation_id } },
      };
    case "beforeSubmitPrompt":
      activity = "working";
      break;
    case "stop":
      if (!["completed", "aborted", "error"].includes(input.status)) return;
      if (typeof input.generation_id !== "string" || !uuid.test(input.generation_id)) return;
      completed = input.status === "completed";
      if (input.status === "error") attention = "error";
      break;
    default:
      return;
  }
  return {
    schema: "hmux-managed-agent-state-report-v1", schemaVersion: 1, expectedFence: fence,
    report: {
      request_id: randomUUID(), identity_only: false, activity, attention, turn_completed: completed,
      ...(activity === "working" ? { working_ttl_ms: "86400000" } : {}),
      ...(completed ? { turn_completion_id: `${input.conversation_id}:${input.generation_id}` } : {}),
      conversation_identity: { provider_id: "cursor", conversation_id: input.conversation_id },
    },
  };
}

export async function enrollCursorSession(input, environment, run) {
  if (input?.hook_event_name !== "sessionStart" || !mainConversation(input)) return;
  await enrollManagedLaunch("DURE_CURSOR_ORCHESTRATION", environment, run, []);
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  if (process.argv[2] === "--launched") {
    // A restart's inbox opens before its first prompt, even after Ctrl-C.
    process.on("SIGINT", () => {});
    try {
      await enrollManagedLaunch("DURE_CURSOR_ORCHESTRATION", process.env);
    } catch {
      process.stderr.write("Dure Cursor launch: this session's inbox did not open.\n");
      process.exitCode = 1;
    }
  } else {
    await reportManagedHook(runtime, normalizeCursorReport, "Cursor", enrollCursorSession);
  }
}
