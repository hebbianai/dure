import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import { isAbsolute, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { managedFence, managedStateReport, reportManagedHook, stopFailureReason } from "./managed-hook-report.mjs";

const runtime = "__DURE_HMUX_RUNTIME_EXECUTABLE__";
const digest = (value) => createHash("sha256").update(JSON.stringify(value)).digest("hex");

// On Unix the extension execs the hook, so its parent is Qwen itself. Qwen replaces
// its session registration on restart, even when it keeps the same PID.
function editor(input, environment) {
  // On Windows the parent can be a shell or another helper. Keep activity and
  // completion reports, but never announce an in-place conversation change on
  // that PID.
  if (process.platform === "win32") return;
  const home = environment.QWEN_HOME || join(environment.HOME || os.homedir(), ".qwen");
  try {
    const file = join(home, "sessions", process.ppid + ".json");
    const record = JSON.parse(fs.readFileSync(file, "utf8"));
    return record.pid === process.ppid && record.kind === "tui" && record.sessionId === input.session_id;
  } catch (error) {
    // Older versions may have no registration. Keep reporting without
    // claiming a change of conversation.
    return error.code === "ENOENT" ? undefined : false;
  }
}

// The backend may be gone between these two hook invocations. Keep only
// an end that wasn't refused beside the private reporter, scoped to the whole fence.
// The broker still checks the process and supplies the exact predecessor.
const endFile = (fence) => fileURLToPath(import.meta.url) + "." + digest(fence) + ".ended";

function restartingEditor(input, fence) {
  // Qwen need not repeat a lost SessionStart. The registered editor can
  // announce the same move with its next report until one is accepted.
  if (process.ppid <= 1 || (input.hook_event_name === "SessionStart" && input.source !== "startup")) return;
  try {
    const end = JSON.parse(fs.readFileSync(endFile(fence), "utf8"));
    if (Date.parse(input.timestamp) > end.at && input.session_id !== end.id) {
      return process.ppid;
    }
  } catch {
    // No clean end in this terminal.
  }
}

export function normalizeQwenReport(input, environment) {
  const fence = managedFence(environment);
  // Qwen sets QWEN_CODE on programs it starts in its shell. A nested
  // interactive CLI also has a TUI registration, but does not own the pane.
  if (!fence || environment.QWEN_CODE === "1") return;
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
  const registered = editor(input, environment);
  if (registered === false) return;
  return managedStateReport(fence, {
    request_id: digest([input.session_id, input.hook_event_name, input.timestamp, input.prompt_id, input.tool_use_id]),
    activity, attention, turn_completed: completed,
    ...(completed ? { turn_completion_id: digest([input.session_id, input.prompt_id]) } : {}),
    ...(turnFailure ? { turn_failure: turnFailure } : {}),
    conversation_identity: { provider_id: "qwen-code", conversation_id: input.session_id },
  }, registered ? restartingEditor(input, fence) : undefined);
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  const sent = await reportManagedHook(runtime, normalizeQwenReport, "Qwen");
  if (sent) {
    const { event, request, unanswered } = sent;
    const file = endFile(request.expectedFence);
    try {
      // The first delivered report may itself end the replacement session.
      // Only the registered editor gets here, so a replayed end of an older
      // session cannot replace a newer one.
      if (event.hook_event_name === "SessionEnd" && event.reason === "prompt_input_exit"
        && editor(event, process.env)) {
        fs.writeFileSync(file, JSON.stringify({ id: event.session_id, at: Date.parse(event.timestamp) }),
          { mode: 0o600 });
      } else if (request.announcedByProcess !== undefined && !unanswered
        // This session's own end may have been noted meanwhile.
        && JSON.parse(fs.readFileSync(file, "utf8")).id !== event.session_id) {
        fs.unlinkSync(file);
      }
    } catch {
      // Another report was first. Never interrupt Qwen.
    }
  }
}
