import { useCallback, useEffect, useState } from "react";
import { ManagedAgentRecoveryBar } from "@/components/sessions/ManagedAgentRecoveryBar";
import { StructuredTerminalRecoveryStatus } from "@/components/terminal/structured/StructuredTerminalRecoveryStatus";
import { sameHmuxManagedLaunchBinding } from "@/lib/terminal/managedBindingEquality";
import {
	type HmuxManagedPaneBindingV1,
	isLocalHmuxManagedBinding,
	type TerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";
import { subscribeManagedRecovery } from "@/lib/workspace/pane/paneMenuSignals";
import type { AgentActivity } from "@/types";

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
	onTransitioningChange?(transitioning: boolean): void;
	onRecoveryAvailabilityChange?(available: boolean, deadInput: boolean): void;
}) {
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
		<div hidden={resuming}>
			{!structuredAttachRecoveryVisible && (
				<ManagedAgentRecoveryBar
					agentId={agentId}
					panelId={panelId}
					binding={managedBinding}
					inspectConfirmedExit={false}
					inspectUnknownExit={!authoritativeExit}
					forceConversationSelection={recoveryRequested}
					onDismissSelection={() => setRecoveryRequestedFor(undefined)}
					disabled={resuming}
					onOpenShell={onOpenShell}
					onTransitioningChange={onTransitioningChange}
					onAvailabilityChange={handleRecoveryAvailability}
					fallback={
						activity === "exited" && attachRecovery ? (
							<StructuredTerminalRecoveryStatus
								paneId={panelId}
								error="session_exited"
								attachRecovery={attachRecovery}
								signInRequired={signInRequired}
								// The chat pane paints the group's surface, not the terminal's.
								surface="pane"
							/>
						) : null
					}
				/>
			)}
		</div>
	);
}
