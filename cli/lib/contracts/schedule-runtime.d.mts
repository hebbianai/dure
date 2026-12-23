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
/** A Run that holds its runtime but runs no turn: stuck, waiting on a person, or done without a report. */
export function isScheduleRuntimeIdle(runtime: ScheduleRuntime | undefined): boolean;
