import { resumeLoginFailure } from "./agent-login-failures.mjs";

export const SCHEDULE_CLEANUP_CAPABILITY = "schedule.cleanup_v1";
export const SCHEDULE_RUNTIME_CAPABILITY = "schedule.runtime_observation_v1";

const ATTENTION = ["none", "input_required", "approval_required", "error"];

// A chat-runtime run has no terminal session. The backend adds its
// conversation state next to `schedule_runtime_not_native`, so a client that
// predates it still reads the occurrence as before.
function isConversation(value) {
  return !!value && typeof value === "object" && !Array.isArray(value) &&
    ["working", "waiting"].includes(value.activity) && ATTENTION.includes(value.attention);
}

export function isScheduleRuntime(value) {
  if (!value || typeof value !== "object" || Array.isArray(value) ||
      !Number.isSafeInteger(value.observedAtMs) || value.observedAtMs < 0) return false;
  if (value.conversation !== undefined &&
      (value.state !== "unavailable" || !isConversation(value.conversation))) return false;
  if (value.session !== undefined && (!value.session ||
      ["sessionId", "workspaceId", "providerId", "runnerPrincipal", "runnerInstance", "channelEpoch", "hostInstanceId", "terminalEpoch"]
        .some((key) => typeof value.session[key] !== "string" || !/^[A-Za-z0-9._:+-]{1,256}$/.test(value.session[key])) ||
      !/^[1-9][0-9]*$/.test(value.session.channelEpoch))) return false;
  if (value.folder !== undefined && typeof value.folder !== "string") return false;
  return value.state === "unavailable"
    ? typeof value.errorCode === "string" && /^[A-Za-z0-9._:-]{1,160}$/.test(value.errorCode)
    : value.state === "observed" && value.session !== undefined &&
      ["starting", "running", "exited"].includes(value.lifecycle) &&
      ["working", "waiting"].includes(value.activity) &&
      ATTENTION.includes(value.attention);
}

// A run on the chat runtime has no terminal session to observe; a current
// backend adds its conversation state instead.
export function isScheduleChatRuntime(runtime) {
  return runtime?.state === "unavailable" && runtime.errorCode === "schedule_runtime_not_native";
}

export function scheduleRuntimeStatus(runtime) {
  if (!runtime) return undefined;
  if (runtime.state === "unavailable") {
    const conversation = runtime.conversation;
    if (conversation) {
      if (conversation.attention === "input_required") return "inputRequired";
      if (conversation.attention === "approval_required") return "approvalRequired";
      // An error beside the own login its queued prompt waits on is a
      // sign-in, as for a terminal run (#2662). A code this client doesn't
      // know, or none, reads as before.
      if (conversation.attention === "error") {
        return resumeLoginFailure(conversation.reasonCode) ? "signedOut" : "turnFailed";
      }
      return conversation.activity === "working" ? "providerWorking" : "chatIdle";
    }
    // A scheduled agent sleeps after confirmed idle; a stop is final.
    if (runtime.errorCode === "schedule_runtime_sleeping") return "asleep";
    if (runtime.errorCode === "schedule_runtime_stopped") return "stopped";
    // Not started: the person has yet to answer in Dure whether to trust its folder.
    if (runtime.errorCode === "agent_spawn_waiting_for_folder_trust") return "folderWaits";
    return "runtimeUnavailable";
  }
  if (runtime.lifecycle === "exited") return "exitedWithoutReport";
  // A provider stopped at its sign-in holds the scheduled prompt until a
  // person signs in or account recovery moves the conversation.
  if (runtime.attention === "input_required" && runtime.signedOut === true) return "signedOut";
  if (runtime.attention === "input_required") return "inputRequired";
  if (runtime.attention === "approval_required") return "approvalRequired";
  if (runtime.attention === "error") return "providerError";
  if (runtime.lifecycle === "starting") return "providerStarting";
  return runtime.activity === "working" ? "providerWorking" : "providerWaiting";
}

/** Why a schedule's prompt for an agent that exists waits, as that agent
 * stands now: what `scheduleRuntimeStatus` says of its runtime, after two
 * reasons only such a prompt has. A current backend names each beside a code
 * that an older client reads as before. An agent asleep in a terminal whose
 * login is at a usage limit is woken once that limit resets (#4000). One
 * whose start failed waits for its repair: on its own login, which reads as
 * a sign-in, or on anything else (#4001). */
export function schedulePromptWait(runtime) {
  if (runtime?.state === "unavailable") {
    if (runtime.errorCode === "antigravity_first_setup_open") return "antigravitySetup";
    if (runtime.errorCode === "schedule_runtime_sleeping" && Number.isSafeInteger(runtime.limitResetsAtMs)) return "loginAtLimit";
    if (runtime.errorCode === "schedule_runtime_repair_required") return runtime.signedOut === true ? "signedOut" : "couldNotStart";
  }
  return scheduleRuntimeStatus(runtime);
}

// Statuses of a Run that holds its runtime but runs no turn: done without a
// report, stuck at a provider prompt or limit, or waiting on a person. A
// working, sleeping, stopped or unobserved Run is not idle.
const IDLE_RUNTIME_STATUSES = new Set(["chatIdle", "providerWaiting", "providerStarting", "inputRequired",
  "approvalRequired", "signedOut", "providerError", "turnFailed", "exitedWithoutReport"]);

export function isScheduleRuntimeIdle(runtime) {
  return IDLE_RUNTIME_STATUSES.has(scheduleRuntimeStatus(runtime));
}
