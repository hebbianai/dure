/**
 * The permission requests whose Allow the computer refused from this phone
 * (`answer_on_computer`, #3560). A request stands on two cards, the chat's own
 * (`agentChatView.ts`) and Needs you (`workWaits.ts`), so both read the refusal
 * here: neither offers Allow for it again, whichever one it was pressed on.
 */

import type { AgentChatNotice } from "./agentChat";

export interface AllowRefusals {
	/** What the computer's refusal of Allow for `requestId` says, if it refused. */
	of(requestId: string): AgentChatNotice | undefined;
	keep(requestId: string, notice: AgentChatNotice): void;
}

/** Kept while the app runs: a request the computer refused stays refused. */
const refused = new Map<string, AgentChatNotice>();

export function allowRefusals(agent: {
	readonly hubId: string;
	readonly agentId: string;
	readonly terminalEpoch: string;
}): AllowRefusals {
	const key = (requestId: string) =>
		JSON.stringify([agent.hubId, agent.agentId, agent.terminalEpoch, requestId]);
	return {
		of: (requestId) => refused.get(key(requestId)),
		keep: (requestId, notice) => void refused.set(key(requestId), notice),
	};
}
