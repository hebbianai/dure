import { describe, expect, it } from "vitest";
import type { AgentTimelineItemBodyV1, AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { turnSteps, turnStepsPlace } from "./agentTurnSteps";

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

const notify = (turn: string, toolCallId: string) =>
	row(turn, {
		type: "tool",
		toolCallId,
		name: "Bash",
		state: "completed",
		input: { command: 'dure notify -- "Done."' },
		output: null,
	});

const toolNames = (steps: ReturnType<typeof turnSteps>) =>
	steps?.rows.map((each) => (each.timeline.item.body as { toolCallId?: string }).toolCallId);

describe("turnSteps", () => {
	it("is the running turn's tool calls, without the earlier turns' or its words, naming the call that runs", () => {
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
				ran("t2", "c", "running"),
			],
			activeTurn: { turnId: "t2", clientMessageId: "client-t2" },
		};
		const steps = turnSteps(page, "running");
		expect(toolNames(steps)).toEqual(["b", "c"]);
		expect(steps?.runningKey).toBe(steps?.rows[1]?.key);
	});

	it("is no running turn's once the newest turn ended, even if the page still holds an earlier one", () => {
		const page = { rows: [started("t1"), ran("t1", "a", "completed"), completed("t1")], activeTurn: null };
		expect(turnSteps(page, "running")).toBeUndefined();
	});

	it("is the answer's: the newest finished turn that wrote to the person, past a turn the agent ran on its own", () => {
		const page = {
			rows: [
				started("t1"),
				ran("t1", "a", "completed"),
				notify("t1", "n"),
				completed("t1"),
				started("t2"),
				ran("t2", "b", "completed"),
				completed("t2"),
			],
			activeTurn: null,
		};
		const steps = turnSteps(page, "answer");
		expect(toolNames(steps)).toEqual(["a", "n"]);
		expect(steps?.runningKey).toBeNull();
	});

	it("reads a call's command from the row that ended it, once the started row let go of it", () => {
		const call = notify("t1", "n");
		const startedCall = row("t1", { ...call.item.body, state: "running", input: null } as AgentTimelineItemBodyV1);
		const page = { rows: [started("t1"), startedCall, call, completed("t1")], activeTurn: null };
		const steps = turnSteps(page, "answer");
		expect(steps?.rows).toHaveLength(1);
		expect(steps?.rows[0]?.timeline.item.body).toMatchObject({ input: { command: 'dure notify -- "Done."' } });
	});

	it("is no answer's while nothing wrote to the person, nor a running turn's", () => {
		expect(
			turnSteps({ rows: [started("t1"), ran("t1", "a", "completed"), completed("t1")], activeTurn: null }, "answer"),
		).toBeUndefined();
		expect(
			turnSteps(
				{ rows: [started("t1"), notify("t1", "n")], activeTurn: { turnId: "t1", clientMessageId: "client-t1" } },
				"answer",
			),
		).toBeUndefined();
	});

	it("is nothing for a turn that ran no tool, or a conversation with none", () => {
		expect(
			turnSteps(
				{ rows: [started("t1"), said("t1", "Hi")], activeTurn: { turnId: "t1", clientMessageId: "client-t1" } },
				"running",
			),
		).toBeUndefined();
		expect(turnSteps({ rows: [], activeTurn: null }, "running")).toBeUndefined();
	});
});

describe("turnStepsPlace", () => {
	const message = (seq: number, author: string, threadRoot?: number) => ({
		seq,
		author,
		...(threadRoot === undefined ? {} : { threadRoot }),
	});

	it("is last while the agent responds, after the newest message, so a new message moves it", () => {
		expect(turnStepsPlace([message(1, "me")], "me", true)).toEqual({ at: "end", after: 1 });
		expect(turnStepsPlace([message(1, "me"), message(2, "agent", 1)], "me", true)).toEqual({ at: "end", after: 1 });
		expect(turnStepsPlace([message(1, "me"), message(2, "agent")], "me", true)).toEqual({ at: "end", after: 2 });
		expect(turnStepsPlace([], "me", true)).toEqual({ at: "end", after: undefined });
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
