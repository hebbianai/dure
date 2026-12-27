import { beforeEach, describe, expect, it } from "vitest";
import {
	projectAgentChatTranscript,
	transcriptTailFacts,
} from "@/lib/agents/chat/agentChatProjection";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { joinUnconfirmedDeliveries } from "@/lib/agents/chat/unconfirmedDelivery";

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
 * kind, and a row that carries the mark says so. */
function shown(
	rows: AgentTimelineRowV1[],
	place?: { kind: "cloud" },
): string[][] {
	return joinUnconfirmedDeliveries(projectAgentChatTranscript(rows), place).map(
		(block) =>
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

	it("shows under a message that began no turn: one handed over as a turn of its own and never answered", () => {
		sequence = 10;
		const alone = (body: Body, id: string): AgentTimelineRowV1 => ({
			...row(body, id),
			item: { ...row(body, id).item, turnId: null },
		});
		expect(
			shown([
				alone({ type: "message", role: "user", markdown: "run clippy" }, "waited"),
				alone(
					{
						type: "error",
						code: "agent_conversation_turn_unconfirmed",
						message: "Codex Cloud did not confirm the turn.",
					},
					"waited",
				),
			]),
		).toEqual([["run clippy (unconfirmed)"]]);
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

	it("says so alone where the page does not hold its message, or holds it as a notice", () => {
		expect(shown([answered("Done."), unconfirmed("second")])).toEqual([
			["Done."],
			["error (unconfirmed)"],
		]);
		const notice = row(
			{
				type: "notice",
				notice: {
					kind: "remote_message",
					sender: { label: "build agent" },
					revision: "1",
				},
				markdown: "A message from build agent waits in your inbox.",
			},
			"told",
		);
		const told = shown([notice, unconfirmed("told")]).flat();
		expect(told).toContain("error (unconfirmed)");
		expect(told.filter((words) => words.endsWith("(unconfirmed)"))).toHaveLength(1);
	});

	it("leaves a row that names no message, and every other error, as they are", () => {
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

	it("leaves a cloud's conversation as its backend wrote it", () => {
		expect(
			shown(
				[
					started(),
					said("fix the build", "first"),
					said("and run clippy", "second"),
					unconfirmed("second"),
				],
				{ kind: "cloud" },
			),
		).toEqual([["fix the build", "and run clippy", "error"]]);
	});

	it("changes neither which message is the newest nor any row's key", () => {
		const rows = [
			started(),
			said("fix the build", "first"),
			said("and run clippy", "second"),
			answered("On it."),
			unconfirmed("second"),
		];
		const before = projectAgentChatTranscript(rows);
		const after = joinUnconfirmedDeliveries(before);
		expect(transcriptTailFacts(after).lastUserKey).toBe(
			transcriptTailFacts(before).lastUserKey,
		);
		const keys = (blocks: typeof before) =>
			blocks.flatMap((block) =>
				(block.kind === "turn" ? block.rows : [block.row]).map(({ key }) => key),
			);
		expect(keys(after)).toEqual(keys(before).slice(0, -1));
		// A page the word is not in comes back as it was given.
		const plain = projectAgentChatTranscript(rows.slice(0, 4));
		expect(joinUnconfirmedDeliveries(plain)).toBe(plain);
	});
});
