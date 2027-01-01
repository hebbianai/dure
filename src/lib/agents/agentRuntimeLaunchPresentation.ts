import type { ResumeChoice } from "@/lib/agents/inputReason";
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
	readonly resumeFromPreference?: ResumeChoice;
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

// The observation lives with the presentation in this window. Retiring it
// releases the timestamp, even if the agent is removed with no final read.
const firstSeen = new WeakMap<AgentRuntimeLaunchPresentation, number>();

function seenAt(shown: AgentRuntimeLaunchPresentation): number {
	const seen = firstSeen.get(shown) ?? Date.now();
	firstSeen.set(shown, seen);
	return seen;
}

/** Use this window's first sight of the operation if the journal has no
 * admission time or the remote machine's clock runs ahead. */
export function restartReadyAt(
	shown: AgentRuntimeLaunchPresentation,
	startedAtMs: number | undefined,
): number {
	return Math.min(seenAt(shown), startedAtMs ?? Infinity) + 30_000;
}

/** A backend selection revision is the sole ordering authority. The complete
 * newest snapshot replaces the older pane projection directly. */
export function projectAgentRuntimeLaunchPresentation(
	current: AgentRuntimeLaunchPresentation | undefined,
	incoming: AgentRuntimeLaunchPresentation,
): AgentRuntimeLaunchPresentation {
	const sameRoute =
		current &&
		sameDureBackendRouteAuthority(
			current.routeAuthority,
			incoming.routeAuthority,
		);
	if (sameRoute && current.selectionRevision > incoming.selectionRevision)
		return current;
	const before = current?.pendingNativeRehost;
	const next = incoming.pendingNativeRehost;
	if (next?.state === "applying") {
		const continuing =
			current &&
			incoming.ownerKey === current.ownerKey &&
			before?.state === "applying" &&
			before.operationId === next.operationId;
		firstSeen.set(incoming, continuing ? seenAt(current) : Date.now());
	}
	if (!sameRoute) return incoming;
	return current.resumeFromPreference === incoming.resumeFromPreference &&
		before?.state === next?.state &&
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
