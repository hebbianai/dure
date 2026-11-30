import { hasOnlyKeys, nonEmptyString } from "@/lib/payloadGuards";
import {
	type HmuxManagedPaneBindingV1,
	type HmuxStandalonePaneBindingV1,
	isHmuxControllerPaneBinding,
	isRemoteHmuxStandalonePaneBinding,
	isTerminalPaneBindingV1,
	type RemoteHmuxStandalonePaneBindingV1,
} from "@/lib/terminal/terminalBinding";

const REMOTE_HMUX_PANE_TRANSITION_SCHEMA_VERSION = 1 as const;

export type RemoteHmuxSourcePaneBindingV1 =
	| HmuxStandalonePaneBindingV1
	| HmuxManagedPaneBindingV1;

export interface PreparingRemoteHmuxPaneTransitionV1 {
	schemaVersion: typeof REMOTE_HMUX_PANE_TRANSITION_SCHEMA_VERSION;
	phase: "preparing";
	sourceBinding: RemoteHmuxSourcePaneBindingV1;
	targetHostId: string;
	createIdempotencyKey: string;
}

export interface AttachedRemoteHmuxPaneTransitionV1 {
	schemaVersion: typeof REMOTE_HMUX_PANE_TRANSITION_SCHEMA_VERSION;
	phase: "attached";
	sourceBinding: RemoteHmuxSourcePaneBindingV1;
	targetBinding: RemoteHmuxStandalonePaneBindingV1;
	createIdempotencyKey: string;
}

export type RemoteHmuxPaneTransitionV1 =
	| PreparingRemoteHmuxPaneTransitionV1
	| AttachedRemoteHmuxPaneTransitionV1;

export interface RemoteHmuxAttachReceiptV1 {
	createIdempotencyKey: string;
	targetBinding: RemoteHmuxStandalonePaneBindingV1;
}

/** Local Hmux shells and managed agents are the only sources a remote attach replaces. */
function isLocalSourceBinding(
	value: unknown,
): value is RemoteHmuxSourcePaneBindingV1 {
	return isTerminalPaneBindingV1(value) && isHmuxControllerPaneBinding(value);
}

function isRemoteTargetBinding(
	value: unknown,
): value is RemoteHmuxStandalonePaneBindingV1 {
	return (
		isTerminalPaneBindingV1(value) && isRemoteHmuxStandalonePaneBinding(value)
	);
}

export function beginRemoteHmuxPaneTransition(
	sourceBinding: RemoteHmuxSourcePaneBindingV1,
	targetHostId: string,
	createIdempotencyKey: string,
): PreparingRemoteHmuxPaneTransitionV1 {
	if (
		!isLocalSourceBinding(sourceBinding) ||
		!nonEmptyString(targetHostId) ||
		targetHostId === "local" ||
		!nonEmptyString(createIdempotencyKey)
	) {
		throw new Error("remote Hmux transition requires a stable local source");
	}
	return {
		schemaVersion: REMOTE_HMUX_PANE_TRANSITION_SCHEMA_VERSION,
		phase: "preparing",
		sourceBinding,
		targetHostId,
		createIdempotencyKey,
	};
}

/**
 * Commit the presentation handoff only after the broker returns an exact
 * create-or-reuse receipt for the in-flight operation.
 */
export function acceptRemoteHmuxAttachReceipt(
	transition: PreparingRemoteHmuxPaneTransitionV1,
	receipt: RemoteHmuxAttachReceiptV1,
): AttachedRemoteHmuxPaneTransitionV1 | undefined {
	if (
		receipt.createIdempotencyKey !== transition.createIdempotencyKey ||
		!isRemoteTargetBinding(receipt.targetBinding) ||
		receipt.targetBinding.hostId !== transition.targetHostId
	) {
		return undefined;
	}
	return {
		schemaVersion: REMOTE_HMUX_PANE_TRANSITION_SCHEMA_VERSION,
		phase: "attached",
		sourceBinding: transition.sourceBinding,
		targetBinding: receipt.targetBinding,
		createIdempotencyKey: transition.createIdempotencyKey,
	};
}

export function isRemoteHmuxPaneTransitionV1(
	value: unknown,
): value is RemoteHmuxPaneTransitionV1 {
	if (!value || typeof value !== "object") return false;
	const transition = value as Record<string, unknown>;
	if (
		transition.schemaVersion !==
			REMOTE_HMUX_PANE_TRANSITION_SCHEMA_VERSION ||
		!isLocalSourceBinding(transition.sourceBinding) ||
		!nonEmptyString(transition.createIdempotencyKey)
	) {
		return false;
	}
	if (transition.phase === "preparing") {
		return (
			nonEmptyString(transition.targetHostId) &&
			transition.targetHostId !== "local" &&
			hasOnlyKeys(transition, [
				"schemaVersion",
				"phase",
				"sourceBinding",
				"targetHostId",
				"createIdempotencyKey",
			])
		);
	}
	if (transition.phase !== "attached") return false;
	return (
		isRemoteTargetBinding(transition.targetBinding) &&
		hasOnlyKeys(transition, [
			"schemaVersion",
			"phase",
			"sourceBinding",
			"targetBinding",
			"createIdempotencyKey",
		])
	);
}
