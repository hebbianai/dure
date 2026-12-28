export const SCHEDULE_CLEANUP_CAPABILITY: "schedule.cleanup_v1";
export const SCHEDULE_RUNTIME_CAPABILITY: "schedule.runtime_observation_v1";
type Session = Record<"sessionId" | "workspaceId" | "providerId" | "runnerPrincipal" | "runnerInstance" | "channelEpoch" | "hostInstanceId" | "terminalEpoch", string>;
export type ScheduleRuntime = { observedAtMs: number } & ({
  state: "observed";
  session: Session;
  lifecycle: "starting" | "running" | "exited";
  activity: "working" | "waiting";
  attention: "none" | "input_required" | "approval_required" | "error";
} | {
  state: "unavailable";
  session?: Session;
  errorCode: string;
  /** Where the run waits for the person to answer whether to trust it. */
  folder?: string;
  /** Beside `schedule_runtime_sleeping`, for a prompt that waits: when the
   * usage limit of the agent's login resets, which is when its schedule wakes
   * it (#4000). Not validated: anything but a whole number reads as before. */
  limitResetsAtMs?: unknown;
  /** Beside `schedule_runtime_repair_required`: the start failed on the
   * agent's own login (#4001). Not validated: anything but `true` reads as
   * any other failed start. */
  signedOut?: unknown;
  /** Chat-runtime runs only, next to `schedule_runtime_not_native`. */
  conversation?: {
    activity: "working" | "waiting";
    attention: "none" | "input_required" | "approval_required" | "error";
    /** Beside `error`, the own login its queued input waits on (#2662).
     * Not validated: an unknown or malformed one reads as before. */
    reasonCode?: unknown;
  };
});
export function isScheduleRuntime(value: unknown): value is ScheduleRuntime;
export function isScheduleChatRuntime(runtime: ScheduleRuntime | undefined): boolean;
export function scheduleRuntimeStatus(runtime: ScheduleRuntime | undefined): "runtimeUnavailable" | "chatIdle" | "turnFailed" | "asleep" | "stopped" | "folderWaits" | "exitedWithoutReport" | "inputRequired" | "signedOut" | "approvalRequired" | "providerError" | "providerStarting" | "providerWorking" | "providerWaiting" | undefined;
/** Why a schedule's prompt for an agent that exists waits: its runtime's status, or a reason only such a prompt has. */
export function schedulePromptWait(runtime: ScheduleRuntime | undefined): ReturnType<typeof scheduleRuntimeStatus> | "loginAtLimit" | "couldNotStart" | "antigravitySetup";
/** A Run that holds its runtime but runs no turn: stuck, waiting on a person, or done without a report. */
export function isScheduleRuntimeIdle(runtime: ScheduleRuntime | undefined): boolean;
