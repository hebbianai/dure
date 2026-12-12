import { type ReactNode, useCallback } from "react";
import type { ManagedRecoveryRequest } from "@/components/agents/useManagedRecoveryRequest";
import { ManagedAgentRecoveryBar } from "@/components/sessions/ManagedAgentRecoveryBar";
import type { SessionMessagePlacement } from "@/components/terminal/structured/SessionRecoveryMessage";
import { StructuredTerminalRecoveryStatus } from "@/components/terminal/structured/StructuredTerminalRecoveryStatus";
import { usePaneRecoveryRunning } from "@/components/terminal/usePaneRecoveryRunning";
import {
	isLocalHmuxManagedBinding,
	type TerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";
import type { AgentActivity } from "@/types";

/** What an agent's pane says while its session is gone, unreachable or on its
 * way back, and the ways on. It says one thing at a time: docked below the
 * pane's terminal, or in place of the usual line of its status card. */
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
	recoveryRequest,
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
	/** The pane's request to choose its conversation. */
	recoveryRequest?: ManagedRecoveryRequest;
	placement?: SessionMessagePlacement;
	/** What the pane shows here while there is nothing to say. */
	fallback?: ReactNode;
	onTransitioningChange?(transitioning: boolean): void;
	onRecoveryAvailabilityChange?(available: boolean, deadInput: boolean): void;
}) {
	const card = placement === "card";
	// A recovery the app runs for the session is enough to speak of it: no
	// attachment may be there to report the exit.
	const broughtBack = usePaneRecoveryRunning(panelId);
	const sessionGone = activity === "exited" || broughtBack;
	const managedBinding = isLocalHmuxManagedBinding(binding)
		? binding
		: undefined;
	const clearRequest = recoveryRequest?.clear;
	const handleRecoveryAvailability = useCallback(
		(available: boolean, deadInput: boolean) => {
			if (!available) clearRequest?.();
			onRecoveryAvailabilityChange?.(available, deadInput);
		},
		[clearRequest, onRecoveryAvailabilityChange],
	);

	// The terminal's own recovery speaks for the session.
	if (structuredAttachRecoveryVisible) return null;
	return (
		<ManagedAgentRecoveryBar
			agentId={agentId}
			panelId={panelId}
			binding={managedBinding}
			placement={placement}
			inspectConfirmedExit={false}
			// A card has no room for the choice of conversations: an exited agent
			// gets its one line and Resume.
			inspectUnknownExit={!authoritativeExit && !card}
			forceConversationSelection={recoveryRequest?.requested ?? false}
			onDismissSelection={clearRequest}
			disabled={resuming}
			// The terminal shows how a replacement goes; a card has only this.
			suspended={resuming && !card}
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
	);
}
