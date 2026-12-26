import { createContext, type ReactNode, type RefObject, useRef } from "react";
import { OpenAgentTerminalProvider, OpenAgentWorkProvider } from "@/components/team/TeamAgentNow";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";

/** Where a sign-in's terminal goes: beside the conversation, of an agent or of
 * a start that failed. An agent's side panel is out of sight meanwhile and
 * stays as it is, since what asked for the sign-in may stand in it. */
export const WorkSignInSide = createContext<RefObject<HTMLDivElement | null> | null>(null);

/** The new Work screen's main area: the conversation, and the agent's work
 * beside it when asked. Clicking an attention mark routes to where the person
 * can answer it — the interactive card at the top of the side panel or the
 * live terminal view in place (#2967, #2651). */
export function WorkConversationArea({
	openWork,
	openTerminal,
	children,
}: {
	openWork?: (display: AgentDisplayState) => void;
	/** Shows the agent's own terminal, which a message that waits offers. */
	openTerminal?: () => void;
	children: ReactNode;
}) {
	const side = useRef<HTMLDivElement>(null);
	return (
		<OpenAgentWorkProvider value={openWork}>
			<OpenAgentTerminalProvider value={openTerminal}>
				<WorkSignInSide.Provider value={side}>
					<div className="flex min-h-0 min-w-0 flex-1 [&:has([data-slot=work-sign-in])>[data-slot=work-side]]:hidden">
						{children}
						<div className="contents" ref={side} />
					</div>
				</WorkSignInSide.Provider>
			</OpenAgentTerminalProvider>
		</OpenAgentWorkProvider>
	);
}
