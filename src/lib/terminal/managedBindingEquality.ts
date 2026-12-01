import { sameHmuxManagedGeneration } from "@/lib/hmux/identity/hmuxManagedGeneration";
import {
	type HmuxManagedPaneBindingV1,
	isLocalHmuxManagedBinding,
	isTerminalPaneBindingV1,
	type RemoteHmuxManagedPaneBindingV1,
	type TerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import type { AgentRuntimeBindingV1 } from "@/types";

/* Managed-binding equality fences. Each one pins a single managed session
 * (Host, session, workspace and create key) and then names the launch facts it
 * also compares. The exact fences compare every launch fact; each other
 * variant states which facts it ignores and why. None compares the
 * Host-observed conversation identity: it advances independently of the
 * generation these fence. Callers choose a named fence instead of spelling
 * out fields. */

type ManagedBindingCandidate =
	| AgentRuntimeBindingV1
	| TerminalPaneBindingV1
	| undefined;

type ManagedSessionFields = Pick<
	HmuxManagedPaneBindingV1 | RemoteHmuxManagedPaneBindingV1,
	"hostId" | "sessionId" | "workspaceId" | "createIdempotencyKey"
>;

function sameManagedSession(
	left: ManagedSessionFields,
	right: ManagedSessionFields,
): boolean {
	return (
		left.hostId === right.hostId &&
		left.sessionId === right.sessionId &&
		left.workspaceId === right.workspaceId &&
		left.createIdempotencyKey === right.createIdempotencyKey
	);
}

function sameLocalManagedLaunchFields(
	left: HmuxManagedPaneBindingV1,
	right: HmuxManagedPaneBindingV1,
): boolean {
	return (
		sameManagedSession(left, right) &&
		left.backendProfileId === right.backendProfileId &&
		left.credentialId === right.credentialId &&
		left.credentialGeneration === right.credentialGeneration
	);
}

/** Exact local managed launch: session, control-plane route, credential and
 * stop fence. `left` is validated, so it may come straight from storage. */
export function sameHmuxManagedLaunchBinding(
	left: unknown,
	right: HmuxManagedPaneBindingV1,
): boolean {
	return (
		isTerminalPaneBindingV1(left) &&
		isLocalHmuxManagedBinding(left) &&
		sameLocalManagedLaunchFields(left, right) &&
		sameHmuxManagedGeneration(left.stopFence, right.stopFence)
	);
}

/** The exact local launch in any Host generation: ignores the stop fence. A
 * local Host refreshes the process generation under the same session and
 * launch, and removal targets that launch before it stops; the exact fence is
 * checked again once the stop has settled. */
export function sameLocalManagedLaunchAcrossGenerations(
	left: ManagedBindingCandidate,
	right: HmuxManagedPaneBindingV1,
): boolean {
	return (
		isLocalHmuxManagedBinding(left) && sameLocalManagedLaunchFields(left, right)
	);
}

/** The same local Host generation: session and stop fence only. Ignores the
 * credential fields and the control-plane route, because a rehost commit takes
 * its credential from the backend receipt; a window's projection can differ
 * there while naming the generation rehost synchronization waits for. */
export function sameLocalManagedGeneration(
	left: ManagedBindingCandidate,
	right: HmuxManagedPaneBindingV1,
): boolean {
	return (
		isLocalHmuxManagedBinding(left) &&
		sameManagedSession(left, right) &&
		sameHmuxManagedGeneration(left.stopFence, right.stopFence)
	);
}

function isRemoteManagedBinding(
	binding: ManagedBindingCandidate,
): binding is RemoteHmuxManagedPaneBindingV1 {
	return binding?.runtime === "hmux_managed_v1" && binding.source === "ssh";
}

function sameRemoteManagedLaunchFields(
	left: RemoteHmuxManagedPaneBindingV1,
	right: RemoteHmuxManagedPaneBindingV1,
): boolean {
	return (
		sameManagedSession(left, right) &&
		left.credentialId === right.credentialId &&
		left.credentialProfileDirectory === right.credentialProfileDirectory &&
		sameHmuxManagedGeneration(left.stopFence, right.stopFence)
	);
}

/** Exact remote managed launch: session, command bridge, control-plane route,
 * credential locus and stop fence. */
export function sameRemoteManagedBinding(
	left: ManagedBindingCandidate,
	right: RemoteHmuxManagedPaneBindingV1,
): boolean {
	return (
		isRemoteManagedBinding(left) &&
		sameRemoteManagedLaunchFields(left, right) &&
		left.commandBridgeNonce === right.commandBridgeNonce &&
		left.backendProfileId === right.backendProfileId
	);
}

/** The exact remote launch on any command bridge: ignores the bridge nonce and
 * the control-plane route. A build rehost rebuilds its replacement binding on
 * the pane's current bridge and route, so the pane is matched against the
 * source or replacement launch before that rebuild. */
export function sameRemoteManagedLaunchAcrossBridges(
	left: ManagedBindingCandidate,
	right: RemoteHmuxManagedPaneBindingV1,
): boolean {
	return (
		isRemoteManagedBinding(left) && sameRemoteManagedLaunchFields(left, right)
	);
}
