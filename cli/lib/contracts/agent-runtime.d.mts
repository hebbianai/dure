export type RuntimeInteractionProfile = "native_cli" | "structured_protocol";
/** Retained observations, not permission to stop or wake an Agent. */
export interface AgentRuntimeIdleInspection {
  readonly schemaVersion: 1;
  readonly configuration: "enabled" | "disabled" | "invalid";
  readonly afterMs: number | null;
  readonly policyRevision?: number | null;
  readonly observedAtMs: number | null;
  readonly partial: boolean;
  readonly reasonCode: string | null;
  readonly reclamation?: RuntimeReclamation;
  readonly agents: readonly {
    readonly agentId: string;
    readonly state: string;
    readonly observedIdleMs: number | null;
    readonly reasonCode: string | null;
  }[];
}

export interface RuntimeReclamation {
  readonly schemaVersion: 1;
  readonly state: "available" | "unavailable";
  readonly observedAtMs: number | null;
  readonly scope: "latest_runtime_transition_admissions";
  readonly scanned: number;
  readonly limit: 64;
  readonly partial: boolean;
  readonly reasonCode: string | null;
  readonly entries: readonly {
    readonly agentId: string;
    readonly providerId: string;
    readonly operationId: string;
    readonly journalRevision: number;
    readonly stage: string;
    readonly stopState: string;
    readonly wakeState: string;
    readonly sourceSessionId: string | null;
    readonly requestedAtMs: number;
    readonly updatedAtMs: number;
    readonly reasonCode: string | null;
  }[];
}
export function parseRuntimeReclamation(value: unknown): RuntimeReclamation | undefined;

export function parseAgentRuntimeIdleInspection(
  value: unknown,
): AgentRuntimeIdleInspection | undefined;

export type RuntimeSourceStopPolicy = "preserve" | "discard";
export type ProviderPermissionMode =
  | "default"
  | "auto_edit"
  | "plan"
  | "skip_permissions";

export interface RuntimeLaunchSelectionTarget {
  readonly model: string | null;
  readonly effort: string | null;
  readonly permissionMode?: ProviderPermissionMode;
}

export interface RuntimeTransitionIntent<ExecutionProfile = unknown> {
  readonly agentId: string;
  readonly targetInteractionProfile: RuntimeInteractionProfile;
  readonly expectedSourceRevision?: number;
  readonly expectedOperationId?: string;
  readonly expectedJournalRevision?: number;
  readonly sourceStopPolicy?: RuntimeSourceStopPolicy;
  /** The person agreed that the accounts share their conversations. */
  readonly shareConversations?: true;
  readonly targetExecutionProfile?: ExecutionProfile;
  readonly targetLaunchSelection?: RuntimeLaunchSelectionTarget;
  /** Another provider the agent goes on with, as the same agent (#2857). */
  readonly targetProviderId?: string;
  /** The change waits for the agent's rest instead of being refused while it
   * is busy (#3902). `replaces` names the waiting change the request was
   * built on; `withinMs` is how long it may wait, a day when left out.
   * `goesOn` tells the agent to go on from the limit it stands at, once the
   * change applied (#4621). */
  readonly atRest?: { readonly replaces?: string; readonly withinMs?: number; readonly goesOn?: true };
}

/** One chosen value. A null `id` is the provider's own default. */
export interface RuntimeAtRestPick {
  readonly id: string | null;
}

/** The change an Agent keeps for its rest (#3902): only what was changed. */
export interface RuntimeAtRest {
  readonly changeId: string;
  readonly askedRevision: number;
  readonly choice: {
    readonly account?: RuntimeAtRestPick;
    readonly model?: RuntimeAtRestPick;
    readonly effort?: RuntimeAtRestPick;
    readonly interactionProfile?: RuntimeInteractionProfile;
    /** Another provider, on one of its logins (#2857). It stands alone. */
    readonly moveTo?: { readonly providerId: string; readonly account: RuntimeAtRestPick };
  };
  readonly askedAtMs: number;
  readonly deadlineMs: number;
  /** The stop its backend tells the agent to go on from once it applied
   * (#4621). */
  readonly goesOnFrom?: string;
  /** Why it ended without applying. One without a cause waits. */
  readonly cause?: string;
}

export function parseAgentRuntimeAtRest(value: unknown): RuntimeAtRest | undefined;

export function parseAgentRuntimeWaitingEnvelope(
  value: unknown,
): { readonly atRest: RuntimeAtRest; readonly reasonCode: string } | undefined;

export const AGENT_RUNTIME_AT_REST_CAPABILITY: "agent_runtime.transition.at_rest.v1";
export const AGENT_RUNTIME_AT_REST_GOES_ON_CAPABILITY: "agent_runtime.transition.at_rest.goes_on.v1";
export const AGENT_RUNTIME_MOVE_WHEN_IDLE_CAPABILITY: "agent_runtime.transition.provider_move.when_idle.v1";

export function agentRuntimeLaunchSelectionWith<
  Selection extends { readonly model: string | null; readonly effort: string | null },
>(
  choice: Pick<RuntimeAtRest["choice"], "model" | "effort"> | undefined,
  source: Selection,
): Selection;

export interface RuntimeTransitionLineageV1 {
  readonly operationId: string;
  readonly predecessorOperationId?: string;
}

export interface RuntimeReceiptEnvelope extends Record<string, unknown> {
  schemaVersion: 1;
  agentId: string;
  selectionRevision: number;
  transitionLineage?: RuntimeTransitionLineageV1;
}

export interface RuntimeTransitionEnvelope extends Record<string, unknown> {
  schemaVersion: 1;
  receipt: RuntimeReceiptEnvelope;
}

export interface RuntimeProjectionContextV1<ProviderId extends string = string> {
  readonly schemaVersion: 1;
  readonly workspaceMove?: {
    readonly operationId: string;
    readonly committedSelectionRevision: number;
    readonly sourceRootPath: string;
    readonly sourceStructuredBinding?: {
      readonly agentId: string;
      readonly providerId: ProviderId;
      readonly interactionSessionId: string;
      readonly providerConversationRef: string;
    };
    readonly sourceAuthority?: {
      readonly runtimeWorkspaceId: string;
      readonly runnerPrincipal: string;
      readonly runnerInstance: string;
      readonly channelEpoch: string;
      readonly hostInstanceId: string;
      readonly terminalEpoch: string;
      readonly binding: { readonly agentId: string; readonly sessionId: string; readonly providerConversationId: string };
    };
  };
  readonly identity:
    | { readonly kind: "registered" }
    | { readonly kind: "checkpoint_bootstrap"; readonly runtimeWorkspaceId: string };
  readonly agent: {
    readonly agentId: string;
    readonly workspaceId: string;
    readonly providerId: ProviderId;
  };
  readonly workspace: {
    readonly workspaceId: string;
    readonly projectId: string;
    readonly rootPath: string;
  };
  readonly project: { readonly projectId: string; readonly rootPath: string };
}

export type PendingNativeRehost =
  | { readonly state: "applying"; readonly operationId: string; readonly startedAtMs?: number }
  | { readonly state: "unavailable" };

export function parsePendingNativeRehost(value: unknown): PendingNativeRehost | undefined;

export type RuntimeInspectionEnvelope =
  | (RuntimeTransitionEnvelope & {
      state: "stable";
      projectionContext: RuntimeProjectionContextV1;
      pendingNativeRehost?: PendingNativeRehost;
    })
  | (Record<string, unknown> & {
      schemaVersion: 1;
      state: "unmanaged";
      agentId: string;
    })
  | (Record<string, unknown> & {
      schemaVersion: 1;
      state: "closed";
      agentId: string;
      projectionContext?: RuntimeProjectionContextV1;
    })
  | (Record<string, unknown> & {
      schemaVersion: 1;
      state: "transitioning";
      agentId: string;
      projectionContext: RuntimeProjectionContextV1;
    });

export function parseAgentRuntimeTransitionEnvelope(
  value: unknown,
  agentId: string,
): RuntimeTransitionEnvelope | undefined;

export function parseAgentRuntimeInspectionEnvelope(
  value: unknown,
  agentId: string,
): RuntimeInspectionEnvelope | undefined;

export function agentRuntimeWakeTarget(
  value: unknown,
): { readonly operationId: string; readonly expectedJournalRevision: number } | undefined;

export function agentRuntimeRestingSinceMs(value: unknown): number | undefined;

export function agentRuntimeRepairTarget(
  value: unknown, stage?: "repair_required" | "admitted",
): { readonly operationId: string; readonly expectedJournalRevision: number } | undefined;

export function parseAgentRuntimeIntent(
  value: unknown,
  required: { readonly agentId: string; readonly stage: "repair_required" | "admitted"; readonly operationId: string; readonly expectedJournalRevision: number },
): { readonly sourceSelectionRevision: number; readonly sourceInteractionProfile: RuntimeInteractionProfile } | undefined;

export type AgentRuntimeChangeOutcome = "under_way" | "repair_required" | "completed" | "not_changed" | "unknown";
export interface AgentRuntimeChange {
  readonly sourceRevision: number;
  ours(transition: Record<string, unknown>): boolean;
  done(stable: RuntimeTransitionEnvelope): boolean;
}
export function agentRuntimeChangeOutcome(value: unknown, change: AgentRuntimeChange): AgentRuntimeChangeOutcome;
export function agentRuntimeRestartChange(receipt: RuntimeTransitionEnvelope["receipt"]): AgentRuntimeChange;
export function agentRuntimeSelectionChange(change: {
  readonly sourceRevision: number;
  readonly interactionProfile: RuntimeInteractionProfile;
  readonly executionProfile?: unknown;
  readonly launchSelection?: { readonly model: string | null; readonly effort: string | null; readonly permissionMode?: string };
}): AgentRuntimeChange;

export function agentRuntimeRestartableClosedSource(
  value: unknown,
): { readonly selectionRevision: number; readonly interactionProfile: RuntimeInteractionProfile;
  readonly executionProfile?: { readonly kind: string; readonly reference_id?: string;
    readonly credential_generation?: string | null } } | undefined;

export function agentRuntimeLaunchSource(
  value: unknown,
): { readonly selectionRevision: number; readonly interactionProfile: RuntimeInteractionProfile;
  readonly launchSelection: { readonly model: string | null; readonly effort: string | null; readonly permissionMode: string } } | undefined;

export interface AgentRuntimeFence {
  readonly runtimeGeneration: string;
  readonly providerEpoch: string;
}

export function sameAgentRuntimeFence(
  left: AgentRuntimeFence | undefined,
  right: AgentRuntimeFence | undefined,
): boolean;

export function agentRuntimeChatBinding(
  value: unknown,
): (Record<string, unknown> & {
  readonly schemaVersion: 1;
  readonly agentId: string;
  readonly providerId: string;
  readonly interactionSessionId: string;
  readonly runtime: Record<string, unknown>;
}) | undefined;

export function agentRuntimeTerminalSession(
  value: unknown,
): { readonly sessionId: string; readonly workspaceId: string } | undefined;

export function agentRuntimeHeldWake(value: unknown, backendId?: string,
  selectsHolder?: (holder: import("./conversation-writer-reasons.mjs").ConversationAgent) => boolean,
): ReturnType<typeof import("./conversation-writer-reasons.mjs").heldWake>;
export function agentRuntimeSourceUnavailableReason(value: unknown, backendId?: string): string;
export function agentConversationResumeArgs(
  conversationId: unknown,
  projectionContext: unknown,
): string[] | undefined;

export interface RuntimeHibernateIntent {
  readonly agentId: string;
  readonly expectedSourceRevision: number;
  /** Start the same conversation again once the stop is recorded
   * (`agent_runtime.hibernate.wake_after_stop.v1`). */
  readonly wakeAfterStop?: boolean;
  /** That restart waits for the agent's scheduled tasks, as for running work
   * (`agent_runtime.hibernate.wake_after_stop.scheduled_holds.v1`). Only
   * with `wakeAfterStop`. */
  readonly scheduledWorkHolds?: boolean;
  /** That restart may end running background work left after an ended turn,
   * while still refusing an active turn, open attention, or unsent text
   * (`agent_runtime.hibernate.wake_after_stop.stop_background.v1`). Only
   * with `wakeAfterStop` and never with `scheduledWorkHolds`. */
  readonly stopBackgroundWork?: boolean;
  /** The processes the person agreed to lose by that restart, as the backend
   * named them (`parseBackgroundProcesses`). It stops those of them that it
   * noted itself right before the stop. Only with `stopBackgroundWork`, and
   * only to a backend that named them: an older one refuses the field. */
  readonly stopProcesses?: readonly BackgroundProcessFenceV1[];
  /** Start an agent whose session already ended by itself again, on this
   * conversation or, with `null`, on a new one
   * (`agent_runtime.hibernate.wake_after_stop.ended_conversation.v1`). The
   * backend refuses a session that still runs, and a conversation other than
   * the one it knows. Only with `wakeAfterStop` and neither other option. */
  readonly endedConversation?: { readonly id: string | null };
}

export interface RuntimeWakeIntent {
  readonly agentId: string;
  readonly operationId: string;
  readonly expectedJournalRevision: number;
  /** A caller's equality guard, never replacement identity authority. */
  readonly expectedProviderConversationRef?: string;
}

/** One process, told from a later one with its ID by its start time. */
export interface BackgroundProcessFenceV1 {
  readonly processId: number;
  readonly startTime: string;
}

/** `program` is the program's name, never its arguments; it may be empty. */
export interface NamedProcessV1 {
  readonly processId: number;
  readonly program: string;
}

export type BackgroundProcessV1 = BackgroundProcessFenceV1 & NamedProcessV1;

export interface AgreedProcessesV1 {
  readonly stopped: readonly NamedProcessV1[];
  readonly stillRunning: readonly NamedProcessV1[];
  readonly others?: readonly NamedProcessV1[];
  readonly notice: string;
}

export interface BackgroundProcessesV1 {
  readonly backgroundProcesses: readonly BackgroundProcessV1[];
  readonly moreBackgroundProcesses: number;
}

export function parseBackgroundProcesses(result: Readonly<Record<string, unknown>>): BackgroundProcessesV1 | undefined;
export function parseAgreedProcesses(value: unknown): AgreedProcessesV1 | undefined;
export const MAX_BACKGROUND_PROCESSES: number;
export function processNames(processes: readonly NamedProcessV1[]): string;

export function agentRuntimeHibernateBody(
  intent: RuntimeHibernateIntent,
): (RuntimeHibernateIntent & { readonly schemaVersion: 1 }) | undefined;

export function agentRuntimeWakeBody(
  intent: RuntimeWakeIntent,
): (RuntimeWakeIntent & { readonly schemaVersion: 1 }) | undefined;

export function hasRequiredRuntimeFields(
  value: Record<string, unknown>,
  keys: readonly string[],
  ...presentOptional: readonly string[]
): boolean;

export function agentRuntimeTransitionBody<ExecutionProfile>(
  intent: RuntimeTransitionIntent<ExecutionProfile>,
): Record<string, unknown>;
