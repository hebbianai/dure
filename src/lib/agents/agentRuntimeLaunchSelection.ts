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

/** What a permission pick says when the agent's turn was running: a
 * permission mode never waits for the agent's rest (#3902), so nothing
 * applies later and the person picks again once the turn ends. */
export function permissionsBusyRefusal(): AgentRuntimeLaunchFailure {
	const words = t("agents.runtime.permissionsBusyRefused");
	return { detail: words, message: words };
}

/** Preserve the backend's known refusal instead of presenting it as an unknown commit.
 * `permission`: the change was a permission pick. One refused for a running
 * turn says when to pick again; busy for another reason (work the turn
 * left, a question on screen, unsent input), no turn ends, and the
 * refusal keeps its own words. */
export function agentRuntimeLaunchFailure(
	error: unknown,
	permission = false,
): AgentRuntimeLaunchFailure {
	if (
		permission &&
		error instanceof DureAgentRuntimeSourceActiveError &&
		error.waitable &&
		error.requestError.details?.reasonCode === "agent_working"
	) {
		return permissionsBusyRefusal();
	}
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

export interface AgentRuntimeLaunchSwitchOptions {
	/** The change is one the running runtime takes from its next turn, so
	 * nothing shows it restarting. The backend decides. */
	readonly inPlace?: boolean;
	/** The change is a permission pick. */
	readonly permission?: true;
	/** Where the change waits for the agent's rest, its backend tells the agent
	 * to go on from its limit once it applied (#4621). */
	readonly goesOn?: true;
}

/** Read-only pane projection plus the one controller-owned selection action. */
export interface AgentRuntimeLaunchSelectionView {
	/** Committed runtime/conversation recipient; not a revision or execution capability. */
	readonly ownerKey: string | undefined;
	readonly paneId?: string;
	readonly selectionRevision?: number;
	readonly conversationId?: string;
	readonly loaded: boolean;
	readonly hydrationError: boolean;
	/** Its backend isn't up yet and nothing is known: there is nothing to
	 * choose against (#4418). */
	readonly unread?: true;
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
		/** The stop its backend then tells the agent to go on from. */
		goesOnFrom?: string;
		error?: string;
	};
	/** Another change waits for the agent's rest without model or effort edits
	 * (such as a waiting account switch): a model or effort pick joins that
	 * restart rather than applying in place (#2718). */
	readonly restartWaiting?: true;
	/** Takes the model and effort out of the change that waits. */
	cancelPending?(): Promise<boolean>;
	applyPendingNow?(): Promise<void>;
	switchSelection(
		update: AgentRuntimeLaunchSelectionUpdateV1,
		expected?: AgentRuntimeLaunchExpectation,
		options?: AgentRuntimeLaunchSwitchOptions,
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
