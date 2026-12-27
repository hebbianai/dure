import { useQuickPrompt } from "@/lib/quickMessage/quickMessagePrompt";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The recipient whose own composer the quick message box needs now
 * (`useQuickPrompt`'s `wanted`), with its agent as the app holds it: by its
 * id and its session, since two backends may run one id (#3259). None while
 * the box needs none, or the app no longer has the agent. */
export function useQuickPromptAgent(): { row: string; agent: Agent } | undefined {
	const wanted = useQuickPrompt((state) => state.wanted);
	const agent = useStore((state) =>
		wanted
			? state.agents.find((each) => each.id === wanted.agentId && each.sessionId === wanted.sessionId)
			: undefined,
	);
	return wanted && agent ? { row: wanted.row, agent } : undefined;
}
