import { createHash } from "node:crypto";
import fs from "node:fs";
import { isAbsolute } from "node:path";
import { pathToFileURL } from "node:url";
import { managedFence, managedStateReport, reportManagedHook, stopFailureReason } from "./managed-hook-report.mjs";

const runtime = "__DURE_HMUX_RUNTIME_EXECUTABLE__";
const digest = (value) => createHash("sha256").update(JSON.stringify(value)).digest("hex");

export function normalizeQwenReport(input, environment) {
  const fence = managedFence(environment);
  if (!fence) return;
  // Qwen explicitly marks subagent hooks; they inherit the parent Host environment.
  if (!input || input.agent_id !== undefined || typeof input.session_id !== "string"
    || !/^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/iu.test(input.session_id)
    || typeof input.transcript_path !== "string" || !isAbsolute(input.transcript_path)
    || typeof input.timestamp !== "string" || !Number.isFinite(Date.parse(input.timestamp))) return;
  let activity = "waiting";
  let attention = "none";
  let completed = false;
  let turnFailure;
  switch (input.hook_event_name) {
    case "UserPromptSubmit":
    case "PreToolUse":
    case "PostToolUse":
    case "PostToolUseFailure":
      activity = "working";
      break;
    case "Notification":
      if (input.notification_type !== "permission_prompt") return;
      attention = "approval_required";
      break;
    case "Stop":
      completed = typeof input.prompt_id === "string" && input.prompt_id.length > 0
        && typeof input.last_assistant_message === "string" && input.last_assistant_message.trim() !== "";
      break;
    // Qwen documents StopFailure as the end of a turn an API error or its
    // loop detection stopped, with `error` in Claude Code's vocabulary.
    case "StopFailure":
      attention = "error";
      turnFailure = stopFailureReason(input.error);
      break;
    case "SessionStart":
    case "SessionEnd":
    case "PermissionDenied":
      break;
    default:
      return;
  }
  return managedStateReport(fence, {
    request_id: digest([input.session_id, input.hook_event_name, input.timestamp, input.prompt_id, input.tool_use_id]),
    activity, attention, turn_completed: completed,
    ...(completed ? { turn_completion_id: digest([input.session_id, input.prompt_id]) } : {}),
    ...(turnFailure ? { turn_failure: turnFailure } : {}),
    conversation_identity: { provider_id: "qwen-code", conversation_id: input.session_id },
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  await reportManagedHook(runtime, normalizeQwenReport, "Qwen");
}
