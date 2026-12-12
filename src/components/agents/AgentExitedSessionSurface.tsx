import { type ReactNode, useCallback, useEffect, useState } from "react";
import { ManagedAgentRecoveryBar } from "@/components/sessions/ManagedAgentRecoveryBar";
import type { SessionRecoveryPlacement } from "@/components/terminal/structured/SessionRecoveryMessage";
import { StructuredTerminalRecoveryStatus } from "@/components/terminal/structured/StructuredTerminalRecoveryStatus";
import { usePaneRecoveryRunning } from "@/components/terminal/usePaneRecoveryRunning";
import { sameHmuxManagedLaunchBinding } from "@/lib/terminal/managedBindingEquality";
import {
	type HmuxManagedPaneBindingV1,
	isLocalHmuxManagedBinding,
	type TerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";
import { subscribeManagedRecovery } from "@/lib/workspace/pane/paneMenuSignals";
import type { AgentActivity } from "@/types";

/** What an agent's pane says while its session is gone, unreachable or on its
 * way back, and the ways on. It says one thing at a time: over the pane's
 * terminal, or in place of the usual line of the pane's status card. */
export function AgentExitedSessionSurface({
	agentId,
	panelId,
	binding,
	activity,
	authoritativeExit,
	attachRecovery,
	onOpenShell,
	resuming,
	structuredAttachRecoveryVisible,
	signInRequired = false,
	placement = "pane",
	fallback = null,
	onTransitioningChange,
	onRecoveryAvailabilityChange,
}: {
	agentId: string;
	panelId: string;
	binding?: TerminalPaneBindingV1;
	activity: AgentActivity;
	authoritativeExit: boolean;
	attachRecovery?: TerminalAttachRecovery;
	onOpenShell?: () => Promise<void>;
	resuming: boolean;
	structuredAttachRecoveryVisible: boolean;
	/** The exited session's typed failure says its provider stopped at the
	 *  sign-in screen. */
	signInRequired?: boolean;
	placement?: Exclude<SessionRecoveryPlacement, "terminal">;
	/** What the pane shows here while there is nothing to say. */
	fallback?: ReactNode;
	onTransitioningChange?(transitioning: boolean): void;
	onRecoveryAvailabilityChange?(available: boolean, deadInput: boolean): void;
}) {
	const card = placement === "card";
	// A card has no attachment that would report the exit, so a recovery the
	// app runs for the session is enough to speak of it.
	const broughtBack = usePaneRecoveryRunning(panelId);
	const sessionGone = activity === "exited" || (card && broughtBack);
	const managedBinding = isLocalHmuxManagedBinding(binding)
		? binding
		: undefined;
	const [recoveryRequestedFor, setRecoveryRequestedFor] =
		useState<HmuxManagedPaneBindingV1>();
	const recoveryRequested = Boolean(
		managedBinding &&
			recoveryRequestedFor &&
			sameHmuxManagedLaunchBinding(managedBinding, recoveryRequestedFor),
	);
	const handleRecoveryAvailability = useCallback(
		(available: boolean, deadInput: boolean) => {
			if (!available) setRecoveryRequestedFor(undefined);
			onRecoveryAvailabilityChange?.(available, deadInput);
		},
		[onRecoveryAvailabilityChange],
	);
	useEffect(
		() =>
			subscribeManagedRecovery(panelId, () =>
				setRecoveryRequestedFor(
					managedBinding
						? {
								...managedBinding,
								...(managedBinding.stopFence
									? { stopFence: { ...managedBinding.stopFence } }
									: {}),
							}
						: undefined,
				),
			),
		[managedBinding, panelId],
	);

	return (
		// The terminal under a cover shows how a replacement goes; a card has
		// only this to say it.
		<div hidden={resuming && !card}>
			{!structuredAttachRecoveryVisible && (
				<ManagedAgentRecoveryBar
					agentId={agentId}
					panelId={panelId}
					binding={managedBinding}
					placement={placement}
					inspectConfirmedExit={false}
					// A card has no room for the choice of conversations: an exited
					// agent gets its one line and Resume.
					inspectUnknownExit={!authoritativeExit && !card}
					forceConversationSelection={recoveryRequested}
					onDismissSelection={() => setRecoveryRequestedFor(undefined)}
					disabled={resuming}
					onOpenShell={onOpenShell}
					onTransitioningChange={onTransitioningChange}
					onAvailabilityChange={handleRecoveryAvailability}
					fallback={
						sessionGone && attachRecovery ? (
							<StructuredTerminalRecoveryStatus
								paneId={panelId}
								error="session_exited"
								attachRecovery={attachRecovery}
								signInRequired={signInRequired}
								placement={placement}
								fallback={fallback}
							/>
						) : (
							fallback
						)
					}
				/>
			)}
		</div>
	);
}
