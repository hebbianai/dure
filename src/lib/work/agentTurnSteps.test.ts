import { describe, expect, it } from "vitest";
import type { AgentTimelineItemBodyV1, AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { latestTurnSteps, turnStepsPlace } from "./agentTurnSteps";

let ordinal = 0;
function row(turnId: string, body: AgentTimelineItemBodyV1): AgentTimelineRowV1 {
	ordinal += 1;
	return {
		cursor: { epoch: "timeline-1", sequence: ordinal },
		item: {
			itemId: `item-${ordinal}`,
			turnId,
			clientMessageId: `client-${turnId}`,
			providerMessageId: null,
			body,
			createdAtMs: ordinal,
		},
	};
}
const started = (turn: string) => row(turn, { type: "lifecycle", state: "turn_started", detail: null });
const completed = (turn: string) => row(turn, { type: "lifecycle", state: "turn_completed", detail: null });
const asked = (turn: string, text: string) => row(turn, { type: "message", role: "user", markdown: text });
const said = (turn: string, text: string) => row(turn, { type: "message", role: "assistant", markdown: text });
const ran = (turn: string, toolCallId: string, state: "running" | "completed") =>
	row(turn, {
		type: "tool",
		toolCallId,
		name: "Bash",
		state,
		input: { command: `pnpm test ${toolCallId}` },
		output: null,
	});

const toolNames = (steps: ReturnType<typeof latestTurnSteps>) =>
	steps?.rows.map((each) => (each.timeline.item.body as { toolCallId?: string }).toolCallId);

describe("latestTurnSteps", () => {
	it("is the tool calls of the latest turn, without the earlier turns' or its words", () => {
		const page = {
			rows: [
				started("t1"),
				asked("t1", "First"),
				ran("t1", "a", "completed"),
				completed("t1"),
				started("t2"),
				asked("t2", "Second"),
				ran("t2", "b", "completed"),
				said("t2", "Halfway."),
				ran("t2", "c", "completed"),
				completed("t2"),
			],
			activeTurn: null,
		};
		const steps = latestTurnSteps(page);
		expect(toolNames(steps)).toEqual(["b", "c"]);
		expect(steps?.runningKey).toBeNull();
	});

	it("names the call running in the active turn", () => {
		const page = {
			rows: [started("t1"), asked("t1", "Go"), ran("t1", "a", "completed"), ran("t1", "b", "running")],
			activeTurn: { turnId: "t1", clientMessageId: "client-t1" },
		};
		const steps = latestTurnSteps(page);
		expect(toolNames(steps)).toEqual(["a", "b"]);
		expect(steps?.runningKey).toBe(steps?.rows[1]?.key);
	});

	it("is nothing for a latest turn that ran no tool, or a conversation with none", () => {
		expect(
			latestTurnSteps({
				rows: [started("t1"), ran("t1", "a", "completed"), completed("t1"), started("t2"), said("t2", "Hi")],
				activeTurn: { turnId: "t2", clientMessageId: "client-t2" },
			}),
		).toBeUndefined();
		expect(latestTurnSteps({ rows: [], activeTurn: null })).toBeUndefined();
	});
});

describe("turnStepsPlace", () => {
	const message = (seq: number, author: string, threadRoot?: number) => ({
		seq,
		author,
		...(threadRoot === undefined ? {} : { threadRoot }),
	});

	it("is last while the agent responds", () => {
		expect(turnStepsPlace([message(1, "me")], "me", true)).toEqual({ at: "end" });
		expect(turnStepsPlace([], "me", true)).toEqual({ at: "end" });
	});

	it("is above the agent's first message after the person's newest, once it answered", () => {
		expect(
			turnStepsPlace([message(1, "agent"), message(2, "me"), message(3, "agent"), message(4, "agent")], "me", false),
		).toEqual({ at: "before", seq: 3 });
		// A reply in a thread is not the answer.
		expect(turnStepsPlace([message(2, "me"), message(3, "agent", 2), message(4, "agent")], "me", false)).toEqual({
			at: "before",
			seq: 4,
		});
	});

	it("is nowhere while the person's message waits unanswered, or the person never wrote", () => {
		expect(turnStepsPlace([message(1, "agent"), message(2, "me")], "me", false)).toBeUndefined();
		expect(turnStepsPlace([message(1, "agent")], "me", false)).toBeUndefined();
		expect(turnStepsPlace(undefined, "me", false)).toBeUndefined();
	});
});
