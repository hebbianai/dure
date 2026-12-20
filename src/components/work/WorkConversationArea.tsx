import type { ReactNode } from "react";
import { OpenAgentWorkProvider } from "@/components/team/TeamAgentNow";

/** The new Work screen's main area: the conversation, and the agent's work
 * beside it when asked. A wait the agent's line names is answered there, so
 * the line opens it as the header's "Show its work" does (#2967). */
export function WorkConversationArea({ openWork, children }: { openWork?: () => void; children: ReactNode }) {
	return (
		<OpenAgentWorkProvider value={openWork}>
			<div className="flex min-h-0 min-w-0 flex-1">{children}</div>
		</OpenAgentWorkProvider>
	);
}
