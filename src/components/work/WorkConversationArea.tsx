import { type ReactNode, useCallback } from "react";
import { OpenAgentTerminalProvider, OpenAgentWorkProvider } from "@/components/team/TeamAgentNow";
import { WorkSignInPanel } from "@/components/work/WorkSignInPanel";
import { OpenWorkAccount } from "@/components/work/useWorkTurnRecovery";
import { WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { useWorkSignInBesideSide, type WorkSideDrawn } from "@/components/work/useWorkSignInBesideSide";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { useWorkSideStore } from "@/lib/work/workSideStore";

/** The new Work screen's main area: the conversation, and the agent's work
 * or a sign-in beside it when asked. Clicking an attention mark routes to
 * where the person can answer it — the interactive card at the top of the side
 * panel or the live terminal view in place (#2967, #2651). */
export function WorkConversationArea({
	openWork,
	openTerminal,
	children,
	...drawn
}: WorkSideDrawn & {
	openWork?: (display: AgentDisplayState) => void;
	/** Shows the agent's own terminal, which a message that waits offers. */
	openTerminal?: () => void;
	children: ReactNode;
}) {
	const signIn = useWorkSignInBesideSide(drawn);
	const { rowKey } = drawn;
	// About holds the agent's account switch.
	const openAccount = useCallback(() => useWorkSideStore.getState().openTab(rowKey, "about"), [rowKey]);
	return (
		<OpenAgentWorkProvider value={openWork}>
			<OpenAgentTerminalProvider value={openTerminal}>
				<OpenWorkAccount.Provider value={openAccount}>
					<WorkSignInPlace.Provider value={signIn.open}>
						<div className="flex min-h-0 min-w-0 flex-1">
							{children}
							<WorkSignInPanel signIn={signIn} behind={drawn.sideOpen} />
						</div>
					</WorkSignInPlace.Provider>
				</OpenWorkAccount.Provider>
			</OpenAgentTerminalProvider>
		</OpenAgentWorkProvider>
	);
}
