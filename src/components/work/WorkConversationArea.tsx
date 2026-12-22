import type { ReactNode } from "react";
import { OpenAgentWorkProvider } from "@/components/team/TeamAgentNow";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";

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
	return (
		<OpenAgentWorkProvider value={openWork}>
			<div className="flex min-h-0 min-w-0 flex-1">{children}</div>
		</OpenAgentWorkProvider>
	);
}
