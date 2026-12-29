import { describe, expect, it } from "vitest";
import { suggestedReplySeq } from "@/lib/team/suggestedReplies";
import { conversationKey, type TeamConversation, type TeamMessage, type TeamUnsent } from "@/lib/team/teamModel";

const key = conversationKey("home", "dm");
const agent = { kind: "agent", id: "a", name: "Ana", handle: "ana", owner: "me" } as const;
const offer: TeamMessage = {
	id: "m", conversation: "dm", seq: 2, author: agent.id, body: "Where?", choices: ["Here", "There"],
	createdAtMs: 1, clientId: "c", mentions: [], replies: 0,
};

function shown({
	messages = [offer], conversation, unsent = [], inThread = false,
}: {
	messages?: TeamMessage[];
	conversation?: Partial<TeamConversation>;
	unsent?: TeamUnsent[];
	inThread?: boolean;
} = {}) {
	return suggestedReplySeq({
		viewer: "me",
		directory: new Map([[agent.id, agent]]),
		messages: new Map([[key, messages]]),
		unsent: new Map([[key, unsent]]),
	}, key, { kind: "dm", id: "dm", visibility: "private", parties: ["me", agent.id], lastSeq: 2, ...conversation }, inThread);
}

describe("suggested replies", () => {
	it("offers only the last message of the conversation, even after an older edit", () => {
		const edited = { ...offer, seq: 1, editedAtMs: 3 };
		expect(shown({ messages: [edited, offer] })).toBe(2);
		expect(shown({ messages: [edited, { ...offer, choices: undefined }] })).toBeUndefined();
		expect(shown({ messages: [edited] })).toBeUndefined();
		expect(shown({ messages: [offer, { ...offer, seq: 3, author: "me" }] })).toBeUndefined();
	});

	it("requires the other party to be the agent who wrote it", () => {
		for (const author of ["me", "other"]) expect(shown({ messages: [{ ...offer, author }] })).toBeUndefined();
		expect(shown({ conversation: { parties: ["other", agent.id] } })).toBeUndefined();
		expect(shown({ conversation: { parties: [agent.id, "me"] } })).toBe(2);
		expect(shown({ conversation: { kind: "channel" } })).toBeUndefined();
		expect(shown({ inThread: true })).toBeUndefined();
		expect(shown({ messages: [{ ...offer, threadRoot: 1 }] })).toBeUndefined();
	});

	it("never offers a removed message, a deletion or an ask", () => {
		expect(shown({ messages: [{ ...offer, shownAs: "removed" }] })).toBeUndefined();
		expect(shown({ messages: [{ ...offer, deletedAtMs: 3 }] })).toBeUndefined();
		expect(shown({ messages: [{ ...offer, ask: { state: "open" } }] })).toBeUndefined();
	});

	it("counts a kept post as newer, but allows an edit of another message", () => {
		expect(shown({ unsent: [{ change: "post", message: "p" }] })).toBeUndefined();
		expect(shown({ unsent: [{ change: "edit", message: "e" }] })).toBe(2);
	});
});
