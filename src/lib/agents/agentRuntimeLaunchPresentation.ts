import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import type { Agent } from "@/types";
import type { PendingNativeRehost } from "../../../cli/lib/contracts/agent-runtime.mjs";
import type { DureAgentRuntimeLaunchSelectionV1 } from "@/lib/ipc/dureAgentRuntime";
import {
	type DureBackendRouteAuthorityV1,
	sameDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackendRoute";

export interface AgentRuntimeLaunchPresentation {
	readonly pendingNativeRehost?: PendingNativeRehost;
	readonly ownerKey: string;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
	readonly selectionRevision: number;
	readonly launchSelection: DureAgentRuntimeLaunchSelectionV1;
}

/** An old session or another backend with the same agent ID cannot hold this pane. */
export function nativeRehostApplying(
	agent: Agent,
	presentation: AgentRuntimeLaunchPresentation | undefined,
) {
	return (
		presentation?.pendingNativeRehost?.state === "applying" &&
		presentation.ownerKey === agentRuntimePresentationOwnerKey(agent)
	);
}

/** A backend selection revision is the sole ordering authority. The complete
 * newest snapshot replaces the older pane projection directly. */
export function projectAgentRuntimeLaunchPresentation(
	current: AgentRuntimeLaunchPresentation | undefined,
	incoming: AgentRuntimeLaunchPresentation,
): AgentRuntimeLaunchPresentation {
	if (
		!current ||
		!sameDureBackendRouteAuthority(
			current.routeAuthority,
			incoming.routeAuthority,
		)
	) {
		return incoming;
	}
	if (current.selectionRevision > incoming.selectionRevision) return current;
	const before = current.pendingNativeRehost;
	const next = incoming.pendingNativeRehost;
	return before?.state === next?.state &&
		(before?.state !== "applying" ||
			(next?.state === "applying" &&
				before.operationId === next.operationId &&
				before.startedAtMs === next.startedAtMs)) &&
		sameLaunchSelection(current, incoming)
		? current
		: incoming;
}

/** A restart can appear and clear without changing the selected runtime. */
export function sameLaunchSelection(
	left: AgentRuntimeLaunchPresentation | undefined,
	right: AgentRuntimeLaunchPresentation,
) {
	return (
		left !== undefined &&
		left.selectionRevision === right.selectionRevision &&
		left.ownerKey === right.ownerKey &&
		sameDureBackendRouteAuthority(left.routeAuthority, right.routeAuthority) &&
		left.launchSelection.model === right.launchSelection.model &&
		left.launchSelection.effort === right.launchSelection.effort &&
		left.launchSelection.permissionMode ===
			right.launchSelection.permissionMode
	);
}
