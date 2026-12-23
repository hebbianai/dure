import { createContext, type ReactNode, type RefObject, useRef } from "react";
import { OpenAgentWorkProvider } from "@/components/team/TeamAgentNow";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";

/** A failed start has a conversation but no agent to own a Work side tab. */
export const WorkSignInSide = createContext<RefObject<HTMLDivElement | null> | null>(null);

/** The new Work screen's main area: the conversation, and the agent's work
 * beside it when asked. Clicking an attention mark routes to where the person
 * can answer it — the interactive card at the top of the side panel or the
 * live terminal view in place (#2967, #2651). */
export function WorkConversationArea({
	openWork,
	children,
}: {
	openWork?: (display: AgentDisplayState) => void;
	children: ReactNode;
}) {
	const side = useRef<HTMLDivElement>(null);
	return (
		<OpenAgentWorkProvider value={openWork}>
			<WorkSignInSide.Provider value={side}>
				<div className="flex min-h-0 min-w-0 flex-1">
					{children}
					<div className="contents" ref={side} />
				</div>
			</WorkSignInSide.Provider>
		</OpenAgentWorkProvider>
	);
}
