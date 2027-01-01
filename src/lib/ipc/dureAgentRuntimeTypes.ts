import type { ResumeChoice } from "@/lib/agents/inputReason";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import type { DureAgentRuntimeLaunchSelectionV1 } from "@/lib/agents/agentRuntimeLaunchSelectionTypes";
import type {
	AgentExecutionProfileV1,
	AgentInteractionBindingV1,
} from "@/lib/agents/chat/agentConversationContract";
import type { Provider } from "@/lib/agents/providerContracts";
import type { TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";
import type { HmuxManagedGenerationV1 } from "@/lib/hmux/identity/hmuxManagedGeneration";
import type { DureBackendIdentity } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import type { AgentProjectMovePlan } from "../../../cli/lib/contracts/agent-project-move.mjs";
import type { ConversationAgent } from "../../../cli/lib/contracts/conversation-writer-reasons.mjs";
import type {
	PendingNativeRehost,
	ProviderPermissionMode,
	RuntimeInteractionProfile,
	RuntimeLaunchSelectionTarget,
	RuntimeProjectionContextV1,
	RuntimeSourceStopPolicy,
	RuntimeTransitionLineageV1,
} from "../../../cli/lib/contracts/agent-runtime.mjs";

export type AgentRuntimeInteractionProfileV1 = RuntimeInteractionProfile;

export type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";

/** What a request that asked to wait came to: applied at once, or kept by
 * the backend until the agent rests. */
export type DureAgentRuntimeAtRestAnswerV1 =
	| { kind: "applied"; result: DureAgentRuntimeTransitionResultV1 }
	| {
			kind: "waits";
			atRest: AgentRuntimeAtRestV1;
			/** The busy reason the same request would have been refused for. */
			reasonCode: string;
			routeAuthority: DureBackendRouteAuthorityV1;
	  };

interface RuntimeTransitionProjectionV1 {
	agentId: string;
	providerId: Provider;
	executionProfile: AgentExecutionProfileV1;
	providerConversationRef: string | null;
	launchSelection: DureAgentRuntimeLaunchSelectionV1;
}

export interface StructuredRuntimeTransitionProjectionV1
	extends RuntimeTransitionProjectionV1 {
	interactionProfile: "structured_protocol";
	interactionSessionId: string;
	/** Present on authoritative inspect/transition receipts from current
	 * backends. Optional only for rolling typed consumers of older receipts. */
	binding?: AgentInteractionBindingV1;
}

export interface ScheduleNotice {
	readonly state: "failed" | "uncertain";
	readonly revision: number;
	/** The word to continue a stopped turn was missed, and no schedule (#4621). */
	readonly turn?: true;
	/** What it wasn't told is the conversation it goes on with, on another
	 * provider (#2857). */
	readonly handover?: true;
}

/** The move of a terminal agent to the provider it runs on now (#2857), while
 * its new session misses nothing. A Chat's timeline says its own. */
export interface ProviderMoveNotice {
	readonly state: "moved";
	/** There is nothing to tell again. */
	readonly revision: 0;
	readonly turn?: never;
	readonly from: Provider;
	readonly to: Provider;
	/** Why the turn it goes on with had stopped. */
	readonly stoppedBy?: TurnFailureReason;
	readonly executionProfile: AgentExecutionProfileV1;
}

export interface NativeRuntimeTransitionProjectionV1
	extends RuntimeTransitionProjectionV1 {
	interactionProfile: "native_cli";
	scheduleNotice?: ScheduleNotice | ProviderMoveNotice;
	resumeFromPreference?: ResumeChoice;
	sessionId: string;
	workspaceId: string;
	launchIdempotencyKey: string | null;
	stopFence: HmuxManagedGenerationV1;
}

export type AgentRuntimeTransitionProjectionV1 =
	| StructuredRuntimeTransitionProjectionV1
	| NativeRuntimeTransitionProjectionV1;

export type DureAgentRuntimeSourceStopPolicyV1 = RuntimeSourceStopPolicy;

export type DureProviderPermissionModeV1 = ProviderPermissionMode;

export type DureAgentRuntimeProjectionContextV1 =
	RuntimeProjectionContextV1<Provider>;

/** Transition target: null model/effort clear to the provider default; an
 * omitted permissionMode inherits the committed one. */
export type DureAgentRuntimeLaunchSelectionTargetV1 =
	RuntimeLaunchSelectionTarget;

export type DureAgentRuntimeTransitionResultV1 =
	AgentRuntimeTransitionProjectionV1 & {
		backend: DureBackendIdentity;
		backendProfileId: string;
		routeAuthority: DureBackendRouteAuthorityV1;
		selectionRevision: number;
		transitionLineage?: RuntimeTransitionLineageV1;
		projectionContext?: DureAgentRuntimeProjectionContextV1;
		/** Why the source's turn had stopped, when the change tells its new
		 * session or Chat to continue that turn (#2790). */
		continuesTurnStoppedBy?: TurnFailureReason;
	};

type AgentRuntimeTransitionStageV1 =
	| "admitted"
	| "source_stopped"
	| "target_started";

export type DureAgentRuntimeTargetFailureKindV1 =
	| "target_invalid"
	| "runtime_unavailable"
	| "credential_unavailable"
	| "credential_stale"
	| "launch_failed"
	| "identity_mismatch"
	| "authority_publish_failed";

export interface DureAgentRuntimeSourceSnapshotV1 {
	readonly selectionRevision: number;
	readonly interactionProfile: AgentRuntimeInteractionProfileV1;
	readonly launchSelection: DureAgentRuntimeLaunchSelectionV1;
	/** The account it ran on; omitted by rolling legacy backends (#2733). */
	readonly executionProfile?: AgentExecutionProfileV1;
}

interface DureAgentRuntimeRepairRequiredV1
	extends RuntimeTransitionObservationV1 {
	state: "repair_required";
	failureKind: DureAgentRuntimeTargetFailureKindV1;
	providerCode: string;
	/** The check of the account's folder that the target's login failed,
	 * as a backend since #3845 names it beside a `credential_unavailable`
	 * failure (#2662). Absent from older backends and other failures. */
	failureCheck?: string;
}

export interface DureAgentRuntimeIntentSelectionV1 {
	/** Exact admitted journal plan; absent for ordinary transitions and older backends. */
	workspaceMovePlan?: AgentProjectMovePlan;
	sourceSelectionRevision: number;
	sourceInteractionProfile: AgentRuntimeInteractionProfileV1;
	sourceExecutionProfile: AgentExecutionProfileV1;
	sourceLaunchSelection: DureAgentRuntimeLaunchSelectionV1;
	targetLaunchSelection: DureAgentRuntimeLaunchSelectionV1;
}

export interface DureAgentRuntimeRepairIntentV1
	extends DureAgentRuntimeRepairRequiredV1,
		DureAgentRuntimeIntentSelectionV1 {}

export type DureAgentRuntimeTransitionIntentV1 =
	DureAgentRuntimeRepairCandidateV1 & DureAgentRuntimeIntentSelectionV1;

interface RuntimeTransitionObservationV1 {
	agentId: string;
	operationId: string;
	journalRevision: number;
	targetInteractionProfile: AgentRuntimeInteractionProfileV1;
	targetExecutionProfile: AgentExecutionProfileV1;
	backend: DureBackendIdentity;
	backendProfileId: string;
	routeAuthority: DureBackendRouteAuthorityV1;
}

export type DureAgentRuntimeInspectResultV1 =
	| {
			state: "unmanaged";
			agentId: string;
			backend: DureBackendIdentity;
			backendProfileId: string;
			routeAuthority: DureBackendRouteAuthorityV1;
	  }
	| {
			state: "closed";
			agentId: string;
			operationId: string;
			stage: "admitted" | "stopped";
			/** Whether an explicit successor may restart this source in place.
			 * Omitted by rolling legacy backends. */
			closedBy?: "runtime_stop" | "agent_removal";
			supersededBy?: ConversationAgent;
			/** The conversation the stopped source retained, if it started one. */
			providerConversationRef?: string;
			/** Present on current backends. Their absence identifies a rolling
			 * legacy backend whose closed source cannot yet be restarted safely. */
			source?: DureAgentRuntimeSourceSnapshotV1;
			backend: DureBackendIdentity;
			backendProfileId: string;
			routeAuthority: DureBackendRouteAuthorityV1;
	  }
	| (RuntimeTransitionObservationV1 &
			(
				| {
						state: "transitioning";
						stage: AgentRuntimeTransitionStageV1;
						conversationHolderSessionId?: string;
						conversationHolder?: ConversationAgent;
				  }
				| { state: "dormant"; stage: "source_stopped"; restingSinceMs?: number; providerConversationRef?: string }
			))
	| DureAgentRuntimeRepairRequiredV1
	| ({
			state: "stable";
			pendingNativeRehost?: PendingNativeRehost;
			/** The change the backend keeps for the agent's rest, or the one
			 * that ended without applying (#3902). Absent when it keeps none:
			 * every read this app makes is of the runtime projection, which
			 * names it. */
			atRest?: AgentRuntimeAtRestV1;
	  } & DureAgentRuntimeTransitionResultV1);

type DureAgentRuntimeAdmittedTransitionV1 = Extract<
	DureAgentRuntimeInspectResultV1,
	{ state: "transitioning" }
> & { stage: "admitted" };

export type DureAgentRuntimeRepairCandidateV1 =
	| DureAgentRuntimeRepairRequiredV1
	| DureAgentRuntimeAdmittedTransitionV1;

export type DureAgentRuntimeProjectionInspectResultV1 =
	| Extract<DureAgentRuntimeInspectResultV1, { state: "unmanaged" }>
	| (Extract<DureAgentRuntimeInspectResultV1, { state: "closed" }> & {
			projectionContext?: DureAgentRuntimeProjectionContextV1;
	  })
	| (Extract<
			DureAgentRuntimeInspectResultV1,
			{ state: "transitioning" | "dormant" | "repair_required" }
	  > & {
			projectionContext: DureAgentRuntimeProjectionContextV1;
	  })
	| ({
			state: "stable";
			projectionContext: DureAgentRuntimeProjectionContextV1;
	  } & Extract<DureAgentRuntimeInspectResultV1, { state: "stable" }>);
