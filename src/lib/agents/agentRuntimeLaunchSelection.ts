import { t } from "@/lib/i18n";
import {
	DureAgentRuntimeChangeRefusal,
	type DureAgentRuntimeLaunchSelectionTargetV1,
	type DureAgentRuntimeLaunchSelectionV1,
	DureAgentRuntimeSourceActiveError,
	type DureAgentRuntimeTransitionResultV1,
	type DureProviderPermissionModeV1,
} from "@/lib/ipc/dureAgentRuntime";
import type { PaneActionExecution } from "@/lib/workspace/pane/paneAction";

export interface AgentRuntimeLaunchFailure {
	readonly detail: string;
	readonly message: string;
}

/** Preserve the backend's known refusal instead of presenting it as an unknown commit. */
export function agentRuntimeLaunchFailure(
	error: unknown,
): AgentRuntimeLaunchFailure {
	return {
		detail: error instanceof Error ? error.message : String(error),
		message:
			error instanceof DureAgentRuntimeSourceActiveError
				? error.message
				: error instanceof DureAgentRuntimeChangeRefusal
					? t("agents.runtime.pickRefused")
					: t("agents.runtime.pickFailed"),
	};
}

/** Computes one target from the exact source selection read at action time.
 * Native panes can therefore expose controls without inspecting on mount or
 * guessing the values of fields the user did not change. */
export type AgentRuntimeLaunchSelectionUpdateV1 = (
	source: DureAgentRuntimeLaunchSelectionV1,
) => DureAgentRuntimeLaunchSelectionTargetV1;

/** Read-only pane projection plus the one controller-owned selection action. */
export interface AgentRuntimeLaunchSelectionView {
	/** Committed runtime/conversation recipient; not a revision or execution capability. */
	readonly ownerKey: string | undefined;
	readonly paneId?: string;
	readonly selectionRevision?: number;
	readonly conversationId?: string;
	readonly loaded: boolean;
	readonly hydrationError: boolean;
	readonly model: string | null;
	readonly effort: string | null;
	readonly permissionMode: DureProviderPermissionModeV1;
	readonly switching: boolean;
	/** The change in flight is one the running runtime takes from its next
	 * turn: nothing restarts (#2718). */
	readonly switchingInPlace?: boolean;
	readonly error: string | null;
	readonly errorMessage?: string;
	readonly pending?: {
		requestId: string;
		selection: DureAgentRuntimeLaunchSelectionV1;
		error?: string;
	};
	/** Takes the model and effort out of the change that waits. */
	cancelPending?(): Promise<boolean>;
	applyPendingNow?(): Promise<void>;
	/** `inPlace`: the change is one the running runtime takes from its next
	 * turn, so nothing shows it restarting. The backend decides. */
	switchSelection(
		update: AgentRuntimeLaunchSelectionUpdateV1,
		expected?: AgentRuntimeLaunchExpectation,
		options?: { readonly inPlace?: boolean },
	): Promise<PaneActionExecution>;
	retryHydration(): void;
	dismissError(): void;
}

export interface AgentRuntimeLaunchExpectation {
	readonly expectedSourceRevision?: number;
	readonly expectedConversationId?: string;
}

/** Public action result, projected from the authoritative commit without
 * exposing execution profiles or backend route capabilities. */
export function agentRuntimeLaunchApplied(
	result: DureAgentRuntimeTransitionResultV1,
	sourceRevision?: number,
): PaneActionExecution {
	return {
		outcome:
			result.selectionRevision === sourceRevision ? "unchanged" : "applied",
		value: {
			agentId: result.agentId,
			conversationId: result.providerConversationRef ?? null,
			sessionId:
				result.interactionProfile === "native_cli"
					? result.sessionId
					: result.interactionSessionId,
			selectionRevision: result.selectionRevision,
			interactionProfile: result.interactionProfile,
			settings: result.launchSelection,
		},
	};
}

export function agentRuntimeLaunchRejected(
	error: unknown,
): PaneActionExecution {
	// A kept source, or a refusal after which nothing changed (#2662).
	const refused =
		error instanceof DureAgentRuntimeSourceActiveError
			? { code: error.requestError.code, retryable: true }
			: error instanceof DureAgentRuntimeChangeRefusal
				? {
						code: error.code,
						retryable:
							error.failure.kind === "operation" &&
							error.failure.disposition !== "terminal",
					}
				: undefined;
	return {
		outcome: refused ? "refused" : "failed",
		error: {
			code: refused?.code ?? "agent_runtime_switch_unconfirmed",
			message: error instanceof Error ? error.message : String(error),
			retryable: refused?.retryable ?? false,
			nextAction: refused
				? "Inspect the current pane before requesting another change."
				: "Inspect the current runtime before retrying; the outcome is not confirmed.",
		},
	};
}

export function resolveAgentRuntimeLaunchSelectionUpdate(
	update: AgentRuntimeLaunchSelectionUpdateV1,
	source: DureAgentRuntimeLaunchSelectionV1,
): DureAgentRuntimeLaunchSelectionTargetV1 {
	return update(source);
}
