import { expect, it, vi } from "vitest";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamMessage } from "@/lib/team/teamModel";
import { nextTeammateQuestion, proposedAnswer } from "@/lib/work/teammateQuestions";

function message(seq: number, author: string, clientId: string): TeamMessage {
	return { id: String(seq), seq, author, body: `text ${seq}`, clientId, conversation: "pair",
		createdAtMs: seq, mentions: [], replies: 0, shownAs: author === "agent" ? "agent" : "signed" };
}

const me = (seq: number) => message(seq, "owner", `post-${seq}`);
const turn = (seq: number, through: number) => message(seq, "agent", `reply-${"a".repeat(64)}-${through}`);
const review = (...messages: TeamMessage[]) => proposedAnswer(messages, "owner", "agent", "post-2");

it("skips a late report from a busy agent until the turn that took the question", () => {
	const busy = [me(1), me(2), turn(3, 1)];
	expect(review(...busy).answer).toBeUndefined();
	expect(review(...busy, turn(4, 2))).toEqual({ asked: true, combined: false, answer: "text 4" });
});

it("warns when another owner message reached the same turn, before or after the question", () => {
	expect(review(me(1), me(2), turn(3, 2)).combined).toBe(true);
	expect(review(me(2), me(3), turn(4, 3)).combined).toBe(true);
});

it("offers a separate agent post for manual selection only and excludes requests and secrets", () => {
	const note = message(3, "agent", "note");
	const secret = message(4, "agent", `offer-${"a".repeat(32)}`);
	const request = { ...turn(5, 2), ask: { state: "open" as const } };
	expect(review(me(2), note, secret, request)).toEqual({ asked: true, posts: [note] });
});

it("walks forward from the last handled sequence even with over a page of roots and replies", async () => {
	const query = vi.fn<TeamClient["query"]>();
	const channel = { agentId: "test", agentName: "Example", conversation: "pair", organization: "org", through: 3 };
	const guest = message(54, "guest", "next");
	query.mockResolvedValueOnce({ answer: "messages", messages: Array.from({ length: 50 }, (_, i) => me(i + 4)), more: true })
		.mockResolvedValueOnce({ answer: "messages", messages: [guest], more: true });
	expect(await nextTeammateQuestion({ query }, channel, "guest", 150)).toEqual({ question: guest, root: guest });
	expect(query.mock.calls.map(([, request]) => "range" in request && request.range)).toEqual([{ after: 3 }, { after: 53 }]);
});
