// Which box Work shows for one of its rows (#2651, #3111), decided in one
// place: Work's screen draws it, and the quick message box (#3098) offers the
// same agents the same way.
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { nativeConversationViewAvailability } from "@/lib/agents/nativeConversationView";
import type { Agent } from "@/types";

/** The person's conversation with the agent (`conversation`); until the
 * agent wrote to them, its own work with its own box where its provider
 * shows one here (`agentWork`), else a box whose first send opens their
 * conversation (`writeFirst`). */
export type WorkRowBox = "conversation" | "agentWork" | "writeFirst";

export function workRowBox(
	row: { written: boolean; app?: Agent },
	runtime: HmuxAgentRuntimeState | undefined,
): WorkRowBox {
	if (row.written || !row.app) return "conversation";
	return nativeConversationViewAvailability(row.app, runtime).offered ? "agentWork" : "writeFirst";
}
