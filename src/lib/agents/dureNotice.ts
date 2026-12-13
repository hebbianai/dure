import type { AgentTimelineItemBodyV1 } from "@/lib/agents/chat/agentConversationTypes";

/** A notice Dure wrote to an agent as its input, such as a child Run's
 * result: what a person reads for it instead of the person's own message. */
export interface DureNotice {
	/** One line, such as "work-6 finished a turn". */
	readonly title: string;
	/** What the agent was told, below the title. */
	readonly markdown: string;
}

/** `[dure · TITLE]` on a line of its own, then a blank line. */
const HEADER = /^\[dure · (\S(?:.*\S)?)\](?:\r?\n|$)/u;

/** Reads the header the control plane puts ahead of a notice it gives an
 * agent's conversation (`notice_input` in
 * `crates/dure-app/control-plane/src/agent_inbox.rs`; both follow
 * `testdata/dure-notice-v1.json`). Text without it, such as the person's
 * own message, returns null. The header tells a reader how to show the
 * text; it is no proof of who wrote it. */
export function splitDureNotice(text: string): DureNotice | null {
	const match = HEADER.exec(text);
	if (!match?.[1]) return null;
	return {
		title: match[1],
		markdown: text.slice(match[0].length).replace(/^\r?\n/u, ""),
	};
}

/** The row a message of an agent's conversation shows as when it is Dure's
 * notice: input the agent was given that carries the header. Anything else
 * returns null and shows as the message it is. */
export function dureNoticeRow(
	role: "user" | "assistant",
	text: string,
): Extract<AgentTimelineItemBodyV1, { type: "dure_notice" }> | null {
	const notice = role === "user" ? splitDureNotice(text) : null;
	return notice && { type: "dure_notice", ...notice };
}
