import { beforeEach, describe, expect, it } from "vitest";
import { projectAgentChatTranscript } from "@/lib/agents/chat/agentChatProjection";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";

type Body = AgentTimelineRowV1["item"]["body"];

let sequence = 0;
beforeEach(() => {
	sequence = 0;
});

function row(body: Body, clientMessageId: string | null): AgentTimelineRowV1 {
	sequence += 1;
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `item-${sequence}`,
			turnId: "turn-1",
			clientMessageId,
			providerMessageId: null,
			body,
			createdAtMs: sequence,
		},
	};
}

const started = () =>
	row({ type: "lifecycle", state: "turn_started", detail: null }, "first");
const completed = () =>
	row({ type: "lifecycle", state: "turn_completed", detail: null }, "first");
const said = (markdown: string, id: string) =>
	row({ type: "message", role: "user", markdown }, id);
const answered = (markdown: string) =>
	row({ type: "message", role: "assistant", markdown }, null);
const failedWith = (code: string, id: string | null) =>
	row({ type: "error", code, message: "Message delivery could not be confirmed." }, id);
const unconfirmed = (id: string | null) =>
	failedWith("agent_conversation_turn_unconfirmed", id);

/** Each block's rows in order: a message as its words, any other row as its
 * kind, and a message marked unconfirmed says so. */
function shown(rows: AgentTimelineRowV1[]): string[][] {
	return projectAgentChatTranscript(rows).map((block) =>
		(block.kind === "turn" ? block.rows : [block.row]).map(
			({ timeline, deliveryUnconfirmed }) => {
				const { body } = timeline.item;
				const words = body.type === "message" ? body.markdown : body.type;
				return deliveryUnconfirmed ? `${words} (unconfirmed)` : words;
			},
		),
	);
}

describe("Dure's word that a message's delivery could not be confirmed", () => {
	it("shows under its message, whatever of the turn came between", () => {
		expect(
			shown([
				started(),
				said("fix the build", "first"),
				said("and run clippy", "second"),
				answered("On it."),
				unconfirmed("second"),
				completed(),
			]),
		).toEqual([["fix the build", "and run clippy (unconfirmed)", "On it."]]);
	});

	it("shows there too when it became known after the turn ended", () => {
		expect(
			shown([
				started(),
				said("fix the build", "first"),
				said("and run clippy", "second"),
				answered("Done."),
				completed(),
				unconfirmed("second"),
			]),
		).toEqual([["fix the build", "and run clippy (unconfirmed)", "Done."]]);
	});

	it("marks each message it names and no other", () => {
		expect(
			shown([
				started(),
				said("fix the build", "first"),
				said("and run clippy", "second"),
				said("then the docs", "third"),
				unconfirmed("second"),
				unconfirmed("third"),
			]),
		).toEqual([
			[
				"fix the build",
				"and run clippy (unconfirmed)",
				"then the docs (unconfirmed)",
			],
		]);
	});

	it("stays a row of its own where the page does not hold its message", () => {
		expect(shown([answered("Done."), unconfirmed("second")])).toEqual([
			["Done."],
			["error"],
		]);
	});

	it("leaves a row that names no message, and every other error, where they are", () => {
		expect(
			shown([
				started(),
				said("fix the build", "first"),
				said("and run clippy", "second"),
				unconfirmed(null),
				failedWith("provider_error", "second"),
			]),
		).toEqual([["fix the build", "and run clippy", "error", "error"]]);
	});
});
