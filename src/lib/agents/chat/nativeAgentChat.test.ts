import { describe, expect, it } from "vitest";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import {
	projectAgentChatTranscript,
	segmentAgentChatRows,
	splitWaitingInputs,
} from "@/lib/agents/chat/agentChatProjection";
import {
	NATIVE_AGENT_PENDING_IDLE_GRACE_MS,
	type NativeAgentChatPendingPrompt,
	type NativeAgentChatSnapshot,
	nativeAgentChatDraftIdentity,
	nativeAgentChatLivePending,
	nativeAgentChatOwnerKey,
	nativeAgentChatPage,
	nativeAgentChatPendingAfterRead,
	nativeAgentChatPendingAfterSend,
	nativeAgentChatPendingEchoed,
	nativeAgentChatPendingIdleDeadline,
	nativeAgentChatPendingReleased,
	nativeAgentChatRefreshCursor,
	nativeAgentChatSeenUnconfirmed,
	nativeAgentInputFailure,
	nativeAgentInputMayHaveBeenWritten,
	nativeAgentPromptBackendProfileId,
	nativeTranscriptReadFailure,
	nativeTranscriptToolCalls,
	presentNativeAgentInputError,
} from "@/lib/agents/chat/nativeAgentChat";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import {
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import type { Agent } from "@/types";
import type { ProviderConversationTranscriptV1 } from "../../../../cli/lib/agent-transcript.mjs";

const source = {
	kind: "local",
	agentId: "agent-one",
	provider: "claude",
	conversationId: "conversation-one",
} as const;

function transcript(
	entries: ProviderConversationTranscriptV1["entries"],
	overrides: Partial<ProviderConversationTranscriptV1> = {},
): ProviderConversationTranscriptV1 {
	return {
		schemaVersion: 1,
		provider: "claude",
		conversationId: "conversation-one",
		historyComplete: true,
		finalResponse: null,
		entries,
		...overrides,
	};
}

const conversation = transcript([
	{ role: "user", text: "First question" },
	{ role: "agent", text: "Looking." },
	{ role: "agent", text: "First answer" },
	{ role: "user", text: "Second question" },
	{ role: "agent", text: "Second answer" },
]);

/** Dure's prompt telling the agent to read its inbox, as the reader gives it. */
const inboxWake: ProviderConversationTranscriptV1["entries"][number] = {
	role: "user",
	text: "Dure inbox message: 02cd4ff143f1\nRead and acknowledge it with the installed dure-orchestration tools.",
	origin: { kind: "inbox_wake", reference: "02cd4ff143f1", messages: 1 },
};

function blocks(page: ReturnType<typeof nativeAgentChatPage>) {
	return projectAgentChatTranscript(page.rows).map((block) =>
		block.kind === "turn"
			? {
					state: block.state,
					messages: block.rows.flatMap(({ timeline }) =>
						timeline.item.body.type === "message"
							? [`${timeline.item.body.role}:${timeline.item.body.markdown}`]
							: [],
					),
					assistantMarkdown: block.assistantMarkdown,
					workedMs: block.workedMs,
				}
			: { row: block.row.timeline.item.body.type },
	);
}

const pending = (
	overrides: Partial<NativeAgentChatPendingPrompt> = {},
): NativeAgentChatPendingPrompt => ({
	text: "Third question",
	draft: { text: "Third question", attachments: [] },
	sentAtMs: 1_000,
	saidBefore: ["First question", "Second question"],
	turnCompletedCountBefore: "2",
	...overrides,
});

describe("native conversation timeline", () => {
	it("groups provider messages into completed turns for the shared chat rows", () => {
		const page = nativeAgentChatPage({
			source,
			transcript: conversation,
			terminalEpoch: "epoch-one",
			working: false,
		});
		expect(blocks(page)).toEqual([
			{
				state: "completed",
				messages: [
					"user:First question",
					"assistant:Looking.",
					"assistant:First answer",
				],
				assistantMarkdown: "Looking.\n\nFirst answer",
				workedMs: 0,
			},
			{
				state: "completed",
				messages: ["user:Second question", "assistant:Second answer"],
				assistantMarkdown: "Second answer",
				workedMs: 0,
			},
		]);
		expect(page.binding).toMatchObject({
			agentId: "agent-one",
			providerId: "claude",
			providerConversationRef: "conversation-one",
			historyComplete: true,
		});
		expect(page.finalCursor.sequence).toBe(page.rows.length);
		expect(page.hasMore).toBe(false);
	});

	it("keeps the newest turn open while the agent works", () => {
		const page = nativeAgentChatPage({
			source,
			transcript: conversation,
			terminalEpoch: "epoch-one",
			working: true,
		});
		expect(
			blocks(page).map((block) => "state" in block && block.state),
		).toEqual(["completed", "active"]);
	});

	it("appends a Host-confirmed prompt as its own pending turn", () => {
		const page = nativeAgentChatPage({
			source,
			transcript: conversation,
			terminalEpoch: "epoch-one",
			working: false,
			pending: [pending()],
		});
		const projected = blocks(page);
		expect(projected[projected.length - 1]).toEqual({
			state: "active",
			messages: ["user:Third question"],
			assistantMarkdown: "",
			workedMs: null,
		});
		expect(projected[projected.length - 2]).toMatchObject({
			state: "completed",
			workedMs: 0,
		});
	});

	it("keeps a released prompt as a sent message, open again while the agent works", () => {
		const released = pending({ released: true });
		const idle = blocks(
			nativeAgentChatPage({
				source,
				transcript: conversation,
				terminalEpoch: "epoch-one",
				working: false,
				pending: [released],
			}),
		);
		expect(idle[idle.length - 1]).toMatchObject({
			state: "completed",
			messages: ["user:Third question"],
		});
		const working = blocks(
			nativeAgentChatPage({
				source,
				transcript: conversation,
				terminalEpoch: "epoch-one",
				working: true,
				pending: [released],
			}),
		);
		expect(working[working.length - 1]).toMatchObject({
			state: "active",
			messages: ["user:Third question"],
		});
	});

	it("shows a prompt queued while the agent works at the end of its running turn", () => {
		const queued = pending({ whileWorking: true });
		const queuedRow = (page: ReturnType<typeof nativeAgentChatPage>) =>
			page.rows.filter((row) => row.item.body.type === "queued_input");
		const working = nativeAgentChatPage({
			source,
			transcript: conversation,
			terminalEpoch: "epoch-one",
			working: true,
			pending: [queued],
		});
		// The agent's own turn stays open, and the queued text ends it.
		expect(blocks(working).map((block) => "state" in block && block.state)).toEqual(
			["completed", "active"],
		);
		expect(queuedRow(working).map((row) => row.item.body)).toEqual([
			{ type: "queued_input", state: "queued", markdown: "Third question" },
		]);
		expect(working.rows[working.rows.length - 1]?.item.body.type).toBe(
			"queued_input",
		);
		expect(JSON.stringify(blocks(working))).not.toContain("user:Third question");

		// Released, it reads as a sent message like any other.
		const released = nativeAgentChatPage({
			source,
			transcript: conversation,
			terminalEpoch: "epoch-one",
			working: false,
			pending: [{ ...queued, released: true }],
		});
		expect(queuedRow(released)).toEqual([]);
		const idle = blocks(released);
		expect(idle[idle.length - 1]).toMatchObject({
			state: "completed",
			messages: ["user:Third question"],
		});
	});

	it("shows each prompt queued during one turn as its own row, in the order sent", () => {
		const page = nativeAgentChatPage({
			source,
			transcript: conversation,
			terminalEpoch: "epoch-one",
			working: true,
			pending: [
				// Sent at the idle prompt, it started the turn the others join.
				pending({ text: "first", sentAtMs: 1 }),
				pending({ text: "second", sentAtMs: 2, whileWorking: true }),
				pending({ text: "third", sentAtMs: 3, whileWorking: true }),
			],
		});
		const { rows, waiting } = splitWaitingInputs(page.rows);
		expect(waiting.map(({ markdown }) => markdown)).toEqual(["second", "third"]);
		expect(new Set(waiting.map(({ key }) => key)).size).toBe(2);
		const projected = blocks({ ...page, rows: [...rows] });
		expect(projected[projected.length - 1]).toMatchObject({
			state: "active",
			messages: ["user:first"],
		});
	});

	it("shows a prompt sent before any transcript loaded once when the transcript ends with it", () => {
		const repeated = transcript([
			{ role: "user", text: "continue" },
			{ role: "agent", text: "Done." },
		]);
		const unread = pending({ text: "continue\n", saidBefore: null });
		const echoed = (
			prompts: readonly NativeAgentChatPendingPrompt[],
			held: ProviderConversationTranscriptV1,
		) => [...nativeAgentChatPendingEchoed(prompts, held)];
		expect(echoed([unread], repeated)).toEqual([unread]);
		expect(echoed([unread], conversation)).toEqual([]);
		// Two sent before the first read: the one it holds, or both.
		const next = pending({ text: "next", saidBefore: null });
		expect(echoed([unread, next], repeated)).toEqual([unread]);
		expect(
			echoed(
				[unread, next],
				transcript([...repeated.entries, { role: "user", text: "next" }]),
			),
		).toEqual([unread, next]);
		// A known send-time count never hides the row: the count settles it.
		expect(
			echoed([pending({ text: "continue", saidBefore: ["continue"] })], repeated),
		).toEqual([]);
		const page = nativeAgentChatPage({
			source,
			transcript: repeated,
			terminalEpoch: "epoch-one",
			working: false,
			pending: [unread],
		});
		expect(
			page.rows.filter(
				(row) =>
					row.item.body.type === "message" &&
					row.item.body.markdown.trim() === "continue",
			),
		).toHaveLength(1);
	});

	it("marks history it cannot load and leaves leading agent text outside a turn", () => {
		const page = nativeAgentChatPage({
			source,
			transcript: {
				...transcript(
					[
						{ role: "agent", text: "Earlier answer" },
						{ role: "agent", text: "   " },
						{ role: "user", text: "Next" },
					],
					{ historyComplete: false },
				),
				olderCursor: 1_200,
			},
			terminalEpoch: "epoch-one",
			working: false,
		});
		expect(page.hasMore).toBe(false);
		expect(blocks(page)).toEqual([
			{ row: "history_boundary" },
			{ row: "message" },
			{
				state: "completed",
				messages: ["user:Next"],
				assistantMarkdown: "",
				workedMs: 0,
			},
		]);
	});

	it("offers older history instead of the notice when the view can load it", () => {
		const page = nativeAgentChatPage({
			source,
			transcript: {
				...conversation,
				historyComplete: false,
				olderCursor: 1_200,
			},
			canLoadOlder: true,
			terminalEpoch: "epoch-one",
			working: false,
		});
		expect(page.hasMore).toBe(true);
		expect(blocks(page)[0]).not.toEqual({ row: "history_boundary" });
	});

	it("claims nothing is missing once a read reaches the transcript's start", () => {
		// A record left out in the middle is not history that loading could
		// bring back; the notice is only for an unreachable start.
		const page = nativeAgentChatPage({
			source,
			transcript: { ...conversation, historyComplete: false },
			canLoadOlder: true,
			terminalEpoch: "epoch-one",
			working: false,
		});
		expect(page.hasMore).toBe(false);
		expect(blocks(page).some((block) => "row" in block)).toBe(false);
	});

	it("joins older pages above the newest read where each stopped", () => {
		const oldest = {
			...transcript([
				{ role: "user", text: "First question" },
				{ role: "agent", text: "Looking." },
			]),
			tools: [call(2, "toolu_1", "Read", "running")],
		};
		const newest = {
			...transcript(
				[
					{ role: "agent", text: "First answer" },
					{ role: "user", text: "Second question" },
					{ role: "agent", text: "Second answer" },
				],
				{ historyComplete: false },
			),
			olderCursor: 500,
			// The call's result was recorded after the page break.
			tools: [
				call(0, "toolu_1", "Read", "completed"),
				call(2, "toolu_2", "Bash", "completed"),
			],
		};
		const page = nativeAgentChatPage({
			source,
			transcript: newest,
			older: [oldest],
			canLoadOlder: true,
			terminalEpoch: "epoch-one",
			working: false,
		});
		expect(page.hasMore).toBe(false);
		expect(page.binding.historyComplete).toBe(true);
		// The first turn spans the page break; every message and call shows once.
		expect(turnSegments(page)).toEqual([
			[
				"user:First question",
				"assistant:Looking.",
				["Read:completed"],
				"assistant:First answer",
			],
			["user:Second question", ["Bash:completed"], "assistant:Second answer"],
		]);
	});

	it("joins more pages than one read may hold", () => {
		const page = (index: number) =>
			transcript(
				Array.from({ length: 4_000 }, (_, entry) => ({
					role: entry % 2 === 0 ? ("user" as const) : ("agent" as const),
					text: `page ${index} entry ${entry}`,
				})),
			);
		const joined = nativeAgentChatPage({
			source,
			transcript: page(3),
			older: [page(0), page(1), page(2)],
			canLoadOlder: true,
			terminalEpoch: "epoch-one",
			working: false,
		});
		expect(
			joined.rows.filter((row) => row.item.body.type === "message"),
		).toHaveLength(16_000);
	});

	it("names the images a person's message holds in the conversation it was read from", () => {
		const image = (index: number, extra: object = {}) => ({
			kind: "image" as const,
			record: 12,
			index,
			mediaType: "image/png",
			byteSize: 8,
			...extra,
		});
		const page = nativeAgentChatPage({
			source,
			transcript: transcript([
				{
					role: "user",
					text: "[Image #3] what is this?",
					attachments: [
						image(0, { pasteId: 3, width: 960, height: 540 }),
						// A malformed reference and an unknown kind are left out.
						image(-1),
						{ kind: "file", record: 12, index: 0 } as never,
					],
				},
				{ role: "agent", text: "A chart." },
			]),
			terminalEpoch: "epoch-one",
			working: false,
			readHere: true,
		});
		const bodies = page.rows.flatMap(({ item }) =>
			item.body.type === "message" ? [item.body] : [],
		);
		expect(bodies).toEqual([
			{
				type: "message",
				role: "user",
				// The text stays the provider's; the row decides what a token
				// stands for.
				markdown: "[Image #3] what is this?",
				images: [
					{
						source: {
							kind: "provider_transcript",
							provider: "claude",
							conversationId: "conversation-one",
							record: 12,
							index: 0,
						},
						size: { width: 960, height: 540 },
						pasteId: 3,
					},
				],
			},
			{ type: "message", role: "assistant", markdown: "A chart." },
		]);
	});

	it("shows Dure's inbox wake as its own row that opens a turn, not as the person's message", () => {
		const page = nativeAgentChatPage({
			source,
			transcript: transcript([
				{ role: "user", text: "Start" },
				{ role: "agent", text: "Done." },
				inboxWake,
				{ role: "agent", text: "Read it." },
			]),
			terminalEpoch: "epoch-1",
			working: false,
		});
		expect(blocks(page).map((block) => block.messages)).toEqual([
			["user:Start", "assistant:Done."],
			["assistant:Read it."],
		]);
		expect(
			page.rows.flatMap(({ item }) =>
				item.body.type === "inbox_wake" ? [item.body] : [],
			),
		).toEqual([
			{
				type: "inbox_wake",
				agentId: "agent-one",
				reference: "02cd4ff143f1",
				messages: 1,
			},
		]);
	});

	it("shows a compaction's summary in its place in the turn, as no one's message", () => {
		const recordedAt = "2026-12-13T05:41:07.000Z";
		const summary = (
			text: string,
			at?: string,
		): ProviderConversationTranscriptV1["entries"][number] => ({
			role: "agent",
			text,
			origin: {
				kind: "conversation_summary",
				...(at ? { recordedAt: at } : {}),
			},
		});
		const compacted = transcript([
			{ role: "user", text: "Start" },
			{ role: "agent", text: "Working." },
			summary("Summary:\n1. Start", recordedAt),
			{ role: "agent", text: "Done." },
			summary(""),
		]);
		const page = nativeAgentChatPage({
			source,
			transcript: compacted,
			terminalEpoch: "epoch-1",
			working: false,
		});
		// One turn runs on around it, and copying the reply leaves it out.
		expect(blocks(page)).toEqual([
			{
				state: "completed",
				messages: ["user:Start", "assistant:Working.", "assistant:Done."],
				assistantMarkdown: "Working.\n\nDone.",
				workedMs: 0,
			},
		]);
		const summaries = page.rows.flatMap(({ item }) =>
			item.body.type === "conversation_summary"
				? [[item.body.markdown, item.createdAtMs]]
				: [],
		);
		expect(summaries).toEqual([
			["Summary:\n1. Start", Date.parse(recordedAt)],
			// A provider that keeps its summary and the time to itself.
			["", 0],
		]);
	});

	it("keeps the running turn live when the read starts inside it", () => {
		const inside = {
			...transcript([{ role: "agent", text: "Still reading." }]),
			olderCursor: 4_096,
		};
		const page = (working: boolean) =>
			nativeAgentChatPage({
				source,
				transcript: inside,
				terminalEpoch: "epoch-1",
				working,
				canLoadOlder: true,
			});
		expect(page(true).activeTurn).not.toBeNull();
		expect(blocks(page(true))).toMatchObject([
			{ state: "active", messages: ["assistant:Still reading."] },
		]);
		expect(page(false).activeTurn).toBeNull();
	});

	it("refuses a transcript for another conversation or provider", () => {
		for (const mismatched of [
			transcript([], { conversationId: "conversation-two" }),
			transcript([], { provider: "codex" }),
		]) {
			expect(() =>
				nativeAgentChatPage({
					source,
					transcript: mismatched,
					terminalEpoch: "epoch-one",
					working: false,
				}),
			).toThrow();
		}
	});
});

const call = (
	afterEntries: number,
	callId: string,
	name: string,
	state: string,
	input: unknown = null,
) => ({ afterEntries, callId, name, state, input });

/** A message, or one collapsed burst of calls as `name:state` each. */
type Turn = (string | string[])[];

/** Each turn as its segments: a message, or one collapsed burst of calls. */
function turnSegments(page: ReturnType<typeof nativeAgentChatPage>) {
	return projectAgentChatTranscript(page.rows).map((block) =>
		block.kind === "turn"
			? segmentAgentChatRows(block.rows).flatMap((segment): Turn => {
					if (segment.kind === "tools") {
						return [
							segment.rows.map(({ timeline }) =>
								timeline.item.body.type === "tool"
									? `${timeline.item.body.name}:${timeline.item.body.state}`
									: "?",
							),
						];
					}
					const body = segment.row.timeline.item.body;
					return body.type === "message"
						? [`${body.role}:${body.markdown}`]
						: [];
				})
			: block.row.timeline.item.body.type,
	);
}

describe("native conversation tool activity", () => {
	it("places tool calls between the messages they were made between, one burst per run", () => {
		const page = nativeAgentChatPage({
			source,
			transcript: {
				...conversation,
				tools: [
					call(2, "toolu_1", "Read", "completed", { file_path: "/repo/a.ts" }),
					call(2, "toolu_2", "Bash", "failed", { command: "pnpm test" }),
					call(4, "toolu_3", "Edit", "completed"),
				],
			},
			terminalEpoch: "epoch-one",
			working: false,
		});
		expect(turnSegments(page)).toEqual([
			[
				"user:First question",
				"assistant:Looking.",
				["Read:completed", "Bash:failed"],
				"assistant:First answer",
			],
			["user:Second question", ["Edit:completed"], "assistant:Second answer"],
		]);
		const read = page.rows.find(
			(row) => row.item.itemId === "native-tool:toolu_1",
		);
		expect(read?.item.body).toEqual({
			type: "tool",
			toolCallId: "toolu_1",
			name: "Read",
			state: "completed",
			input: { file_path: "/repo/a.ts" },
			output: null,
		});
		// The answer text the turn reads as is the messages' alone.
		expect(blocks(page)[0]).toMatchObject({
			assistantMarkdown: "Looking.\n\nFirst answer",
		});
	});

	it("reads a call without a result as running in the newest turn only", () => {
		const page = nativeAgentChatPage({
			source,
			transcript: {
				...conversation,
				tools: [
					call(2, "toolu_cut", "Bash", "running"),
					call(5, "toolu_waiting", "Bash", "running"),
				],
			},
			terminalEpoch: "epoch-one",
			working: false,
		});
		expect(turnSegments(page)).toEqual([
			[
				"user:First question",
				"assistant:Looking.",
				["Bash:canceled"],
				"assistant:First answer",
			],
			["user:Second question", "assistant:Second answer", ["Bash:running"]],
		]);
	});

	it("leaves out a malformed, repeated or out-of-range call on its own", () => {
		const long = "x".repeat(257);
		expect(
			nativeTranscriptToolCalls(
				[
					call(2, "late", "Bash", "completed"),
					call(0, "early", "Read", "completed", { path: "a" }),
					call(-1, "negative", "Bash", "completed"),
					call(6, "past-the-end", "Bash", "completed"),
					call(1.5, "fraction", "Bash", "completed"),
					call(1, "", "Bash", "completed"),
					call(1, "long-name", long, "completed"),
					call(1, "unknown-state", "Bash", "paused"),
					call(3, "late", "Read", "failed"),
					null,
					"call",
					{
						afterEntries: 1,
						callId: "no-input",
						name: "Glob",
						state: "running",
					},
				],
				5,
			),
		).toEqual([
			call(0, "early", "Read", "completed", { path: "a" }),
			call(1, "no-input", "Glob", "running"),
			call(2, "late", "Bash", "completed"),
		]);
		expect(nativeTranscriptToolCalls(undefined, 5)).toEqual([]);
		expect(nativeTranscriptToolCalls({ length: 1 }, 5)).toEqual([]);
	});

	it("reads a transcript without tool calls exactly as before", () => {
		const withoutTools = nativeAgentChatPage({
			source,
			transcript: conversation,
			terminalEpoch: "epoch-one",
			working: false,
		});
		const emptyTools = nativeAgentChatPage({
			source,
			transcript: { ...conversation, tools: [] },
			terminalEpoch: "epoch-one",
			working: false,
		});
		expect(emptyTools).toEqual(withoutTools);
	});
});

describe("native conversation refresh and pending prompt", () => {
	it("re-reads on Host completion and on work start/stop only", () => {
		const base = {
			conversationId: "conversation-one",
			terminalEpoch: "epoch-one",
			turnCompletedCount: "1",
			working: false,
		};
		const cursor = nativeAgentChatRefreshCursor(base);
		expect(nativeAgentChatRefreshCursor({ ...base })).toBe(cursor);
		for (const changed of [
			{ turnCompletedCount: "2" },
			{ working: true },
			{ terminalEpoch: "epoch-two" },
			{ conversationId: "conversation-two" },
		]) {
			expect(nativeAgentChatRefreshCursor({ ...base, ...changed })).not.toBe(
				cursor,
			);
		}
	});

	it("keeps one cursor for an ended conversation with no recorded generation", () => {
		const ended = {
			conversationId: "conversation-one",
			terminalEpoch: undefined,
			turnCompletedCount: undefined,
			working: false,
		};
		expect(nativeAgentChatRefreshCursor(ended)).toBe(
			nativeAgentChatRefreshCursor({ ...ended }),
		);
		// The conversation is then its own generation.
		const page = nativeAgentChatPage({
			source,
			transcript: conversation,
			terminalEpoch: undefined,
			working: false,
		});
		expect(page.binding.runtime.runtimeGeneration).toBe("conversation-one");
	});

	it("tells a conversation its provider no longer keeps from a failed read", () => {
		expect(
			nativeTranscriptReadFailure("provider conversation was not found"),
		).toBe("missing");
		expect(
			nativeTranscriptReadFailure(
				new Error("provider conversation was not found"),
			),
		).toBe("missing");
		for (const error of [
			"read provider transcript: Permission denied (os error 13)",
			new Error("provider transcript changed since the newer page was read"),
			undefined,
		]) {
			expect(nativeTranscriptReadFailure(error)).toBe("unreadable");
		}
	});

	const read = (
		taken: readonly (
			| string
			| ProviderConversationTranscriptV1["entries"][number]
		)[] = [],
		turnCompletedCount = "2",
	): NativeAgentChatSnapshot => ({
		transcript: transcript([
			...conversation.entries,
			...taken.map((entry) =>
				typeof entry === "string"
					? { role: "user" as const, text: entry }
					: entry,
			),
		]),
		turnCompletedCount,
	});
	/** A surface's sent prompts as its reads and sends follow each other. */
	const surface = () => {
		let snapshot: NativeAgentChatSnapshot | undefined;
		let waiting: readonly NativeAgentChatPendingPrompt[] = [];
		const live = () => nativeAgentChatLivePending(waiting, snapshot);
		return {
			reads(next: NativeAgentChatSnapshot) {
				snapshot = next;
				waiting = nativeAgentChatPendingAfterRead(waiting, next);
				return this;
			},
			sends(
				text: string,
				overrides: Partial<NativeAgentChatPendingPrompt> = {
					whileWorking: true,
				},
			) {
				waiting = nativeAgentChatPendingAfterSend(
					live(),
					snapshot,
					pending({ text, ...overrides }),
				);
				return this;
			},
			/** The program says nothing is queued any more. */
			rests(turnCompletedCount = snapshot?.turnCompletedCount) {
				waiting = nativeAgentChatPendingReleased(waiting, turnCompletedCount, {
					queueEmptySinceMs: 2_000,
				});
				return this;
			},
			live: () => live().map(({ text }) => text),
		};
	};

	it("waits for a sent prompt until the transcript holds it or a later turn completed", () => {
		const sent = () => surface().reads(read()).sends("Third question", {});
		expect(nativeAgentChatLivePending([], undefined)).toEqual([]);
		expect(surface().sends("Third question", {}).live()).toEqual([
			"Third question",
		]);
		expect(sent().reads(read()).live()).toEqual(["Third question"]);
		expect(sent().reads(read(["Third  question\n"])).live()).toEqual([]);
		// The reader writes a shell command with a space after its mark.
		expect(
			surface()
				.reads(read())
				.sends("!git status")
				.reads(read(["! git status"]))
				.live(),
		).toEqual([]);
		expect(sent().reads(read([], "10")).live()).toEqual([]);
		// A provider that expands a command records what it stands for. The
		// turn this one started holds it all the same.
		expect(sent().reads(read(["What the skill says"])).live()).toEqual([]);
		// Not when the entry is a command someone ran in the terminal before,
		// which started no turn, or the one queued behind it, or when the send
		// may never have arrived: its kept draft would go with it.
		for (const command of ["/model", "! git status"]) {
			expect(sent().reads(read([command])).live()).toEqual(["Third question"]);
		}
		expect(
			surface()
				.reads(read())
				.sends("/short x", {})
				.reads(read(["/plugin:short x"]))
				.live(),
		).toEqual([]);
		expect(
			sent().sends("second").reads(read(["second"])).live(),
		).toEqual(["Third question"]);
		expect(
			sent().sends("second").reads(read(["The skill", "second"])).live(),
		).toEqual([]);
		expect(
			surface()
				.reads(read())
				.sends("Third question", { unconfirmed: true })
				.reads(read(["typed in the terminal"]))
				.live(),
		).toEqual(["Third question"]);
	});

	it("finds a name pasted from the file system in its composed form", () => {
		const name = "\u1109\u1173\u110f\u1173\u1105\u1175\u11ab.png";
		expect(name.normalize("NFC")).not.toBe(name);
		expect(
			surface()
				.reads(read())
				.sends(name)
				.reads(read([name.normalize("NFC")]))
				.live(),
		).toEqual([]);
	});

	it("never takes what someone else said for a queued message", () => {
		expect(
			surface()
				.reads(read())
				.sends("second")
				.reads(read(["typed in the terminal"]))
				.live(),
		).toEqual(["second"]);
	});

	it("takes prompts queued during one turn off in the order they are taken up", () => {
		const queued = surface()
			.reads(read())
			.sends("second")
			.sends("third")
			.sends("fourth");
		expect(queued.live()).toEqual(["second", "third", "fourth"]);
		// Claude Code takes up what stands queued at one step together; a
		// message that arrives after it waits for the next.
		expect(queued.reads(read(["second", "third"])).live()).toEqual(["fourth"]);
		expect(queued.reads(read(["second", "third", "fourth"])).live()).toEqual(
			[],
		);
	});

	it("takes no inbox wake for a queued message, wherever it lands", () => {
		const queued = () =>
			surface().reads(read()).sends("second").sends("third");
		expect(queued().reads(read([inboxWake])).live()).toEqual([
			"second",
			"third",
		]);
		expect(queued().reads(read([inboxWake, "second"])).live()).toEqual([
			"third",
		]);
		expect(
			queued()
				.reads(read(["second", inboxWake]))
				.sends("fourth")
				.reads(read(["second", inboxWake, "third"]))
				.live(),
		).toEqual(["fourth"]);
		// One sent before any read is found in front of a wake too.
		expect(
			nativeAgentChatPendingEchoed(
				[pending({ text: "second", saidBefore: null })],
				read(["second", inboxWake]).transcript,
			).size,
		).toBe(1);
	});

	it("finds a sent /compact in the summary that holds it", () => {
		const summary = (
			command?: string,
		): ProviderConversationTranscriptV1["entries"][number] => ({
			role: "agent",
			text: "Summary",
			origin: {
				kind: "conversation_summary",
				trigger: command ? "manual" : "auto",
				...(command ? { command } : {}),
			},
		});
		const sent = () =>
			surface().reads(read()).sends("/compact").sends("And the tests");
		expect(sent().reads(read([summary("/compact")])).live()).toEqual([
			"And the tests",
		]);
		// One the provider wrote by itself answers no command.
		expect(sent().reads(read([summary()])).live()).toEqual([
			"/compact",
			"And the tests",
		]);
	});

	it("shows a wake where it landed and the queued messages after it", () => {
		const page = nativeAgentChatPage({
			source,
			transcript: read(["second", inboxWake]).transcript,
			terminalEpoch: "epoch-1",
			working: true,
			pending: [
				pending({ text: "third", whileWorking: true, sentAtMs: 1 }),
				pending({ text: "fourth", whileWorking: true, sentAtMs: 2 }),
			],
		});
		expect(
			page.rows
				.flatMap(({ item: { body } }) =>
					body.type === "message" || body.type === "queued_input"
						? [body.markdown]
						: body.type === "inbox_wake"
							? [body.reference]
							: [],
				)
				.slice(-4),
		).toEqual(["second", "02cd4ff143f1", "third", "fourth"]);
	});

	it("takes one entry for one prompt when the same text is sent again", () => {
		const twice = surface()
			.reads(read())
			.sends("continue")
			.sends("continue")
			.reads(read(["continue"]));
		expect(twice.live()).toEqual(["continue"]);
		// Nor is the entry that showed the first one a later send's.
		expect(twice.sends("continue").live()).toEqual(["continue", "continue"]);
		expect(twice.reads(read(["continue", "continue"])).live()).toEqual([
			"continue",
		]);
	});

	it("keeps a shown prompt shown when a later read starts further on", () => {
		const taken = surface()
			.reads(read())
			.sends("second")
			.reads(read(["second"]));
		expect(taken.live()).toEqual([]);
		// The reader bounds a long conversation and drops its oldest entries.
		const bounded = {
			...read(["second"]),
			transcript: transcript([{ role: "user", text: "second" }]),
		};
		expect(taken.reads(bounded).live()).toEqual([]);
	});

	it("keeps a command queued while plain messages sent after it are taken up", () => {
		// Claude Code steers the plain ones into the turn and runs the command
		// after it.
		const queued = surface()
			.reads(read())
			.sends("/review the build")
			.sends("Also check the logs");
		expect(queued.reads(read(["Also check the logs"])).live()).toEqual([
			"/review the build",
		]);
		// Nor does the turn's end, while its Stop hooks run before the command.
		expect(
			queued.reads(read(["Also check the logs"], "3")).live(),
		).toEqual(["/review the build"]);
		expect(
			queued
				.reads(read(["Also check the logs", "/review the build"], "3"))
				.live(),
		).toEqual([]);
	});

	it("waits for a queued message through any number of turns, until the program rests", () => {
		const queued = () => surface().reads(read()).sends("Then the metrics");
		// The Host counts the end of its turn while the Stop hooks run. Then a
		// command runs first, from this view or the terminal, as a turn of its
		// own with Stop hooks of its own.
		const held = queued()
			.reads(read([], "3"))
			.reads(read(["/explain the build"], "3"))
			.reads(read(["/explain the build"], "4"))
			.reads(read(["/explain the build"], "5"));
		expect(held.live()).toEqual(["Then the metrics"]);
		expect(
			held.reads(read(["/explain the build", "Then the metrics"], "5")).live(),
		).toEqual([]);

		// At rest nothing is queued. What left no entry reads as sent, until a
		// read shows it after all, the next turn is over or the next is sent.
		const rested = () => queued().reads(read([], "3")).rests();
		expect(rested().live()).toEqual(["Then the metrics"]);
		expect(
			rested().reads(read(["Then the metrics"], "4")).live(),
		).toEqual([]);
		expect(rested().reads(read([], "4")).live()).toEqual([]);
		// The Host may have counted that turn before the view read it.
		expect(
			queued().rests("3").reads(read([], "3")).live(),
		).toEqual(["Then the metrics"]);
	});

	it("keeps what the rest released when the next is sent before a read shows it", () => {
		// The queued turn ended on an API error, which moves no count and so
		// reads nothing; the person tries again.
		const again = surface()
			.reads(read())
			.sends("Then the metrics")
			.rests()
			.sends("Try again", {});
		expect(again.live()).toEqual(["Then the metrics", "Try again"]);
		// The next turn's first read holds the one before, not yet this one.
		expect(again.reads(read(["Then the metrics"])).live()).toEqual([
			"Try again",
		]);
	});

	it("gives an unconfirmed message the turn it was sent into and the next", () => {
		// It may never have arrived, and it closes the composer meanwhile.
		const sent = () =>
			surface()
				.reads(read())
				.sends("second", { whileWorking: true, unconfirmed: true });
		expect(sent().reads(read([], "3")).live()).toEqual(["second"]);
		expect(sent().reads(read([], "4")).live()).toEqual([]);
	});

	it("releases at the program's rest only what stands in its queue", () => {
		const queued = pending({ whileWorking: true });
		const unconfirmed = pending({ whileWorking: true, unconfirmed: true });
		const started = pending();
		const released = (
			by: Parameters<typeof nativeAgentChatPendingReleased>[2],
		) =>
			nativeAgentChatPendingReleased(
				[queued, unconfirmed, started],
				"7",
				by,
			).map((prompt) => [
				prompt.released === true,
				prompt.turnCompletedCountBefore,
			]);
		// The turn it was queued into may not have reached this view yet.
		expect(released({ queueEmptySinceMs: 999 })).toEqual([
			[false, "2"],
			[false, "2"],
			[false, "2"],
		]);
		expect(released({ queueEmptySinceMs: 1_000 })).toEqual([
			[true, "7"],
			[false, "2"],
			[false, "2"],
		]);
		// Background work keeps the program from saying it rests: the grace is
		// for every prompt.
		expect(released("grace")).toEqual([
			[true, "7"],
			[true, "7"],
			[true, "7"],
		]);
		const unchanged = [{ ...queued, released: true }];
		expect(
			nativeAgentChatPendingReleased(unchanged, undefined, {
				queueEmptySinceMs: 2_000,
			}),
		).toBe(unchanged);
	});

	it("finds a message in a later read of a long conversation that starts further on", () => {
		const says = (...texts: readonly string[]) => ({
			transcript: transcript(
				texts.map((text) => ({ role: "user" as const, text })),
			),
			turnCompletedCount: "2",
		});
		const sent = () => surface().reads(says("1", "2", "3")).sends("second");
		expect(sent().reads(says("2", "3", "second")).live()).toEqual([]);
		expect(sent().reads(says("3", "second")).live()).toEqual([]);
		expect(
			sent().reads(says("2", "3")).reads(says("3", "second")).live(),
		).toEqual([]);
		// An earlier message with the same text is not this one.
		expect(
			surface()
				.reads(says("1", "second", "3"))
				.sends("second")
				.reads(says("second", "3"))
				.live(),
		).toEqual(["second"]);
		// Nor is any, in a read that holds nothing of the one before; the next
		// read is lined up with that one.
		const apart = sent().reads(says("x", "second", "y"));
		expect(apart.live()).toEqual(["second"]);
		expect(apart.reads(says("x", "second", "y", "second")).live()).toEqual([]);
	});

	it("looks for a prompt sent before any transcript loaded once one has", () => {
		const early = () => surface().sends("first", {});
		// The read holds it already, or it does not yet.
		expect(early().reads(read(["first"])).sends("second").live()).toEqual([
			"second",
		]);
		const unread = early().reads(read()).sends("second");
		expect(unread.live()).toEqual(["first", "second"]);
		expect(unread.reads(read(["first"])).live()).toEqual(["second"]);
	});

	it("drops what the grace period released when the next prompt is sent", () => {
		const next = pending({ text: "next" });
		expect(
			nativeAgentChatPendingAfterSend(
				[pending({ text: "/status", released: true })],
				read(),
				next,
			),
		).toEqual([next]);
	});

	it("never settles a prompt sent before any transcript loaded on matching text alone", () => {
		// "continue" after an earlier "continue": the older entry must not
		// settle the new prompt while the Host is still taking it up.
		const unread = pending({
			text: "continue",
			saidBefore: null,
			turnCompletedCountBefore: "2",
		});
		const repeated = transcript([
			...conversation.entries,
			{ role: "user", text: "continue" },
			{ role: "agent", text: "Done." },
		]);
		expect(
			nativeAgentChatLivePending([unread], {
				transcript: repeated,
				turnCompletedCount: "2",
			}),
		).toEqual([unread]);
		expect(
			nativeAgentChatLivePending([unread], {
				transcript: repeated,
				turnCompletedCount: "3",
			}),
		).toEqual([]);
	});

	it("releases a prompt nothing records once the runtime stayed idle through the grace period", () => {
		expect(NATIVE_AGENT_PENDING_IDLE_GRACE_MS).toBeGreaterThanOrEqual(10_000);
		const sent = pending({ sentAtMs: 10_000 });
		// Not idle: no deadline, the prompt stays pending.
		expect(
			nativeAgentChatPendingIdleDeadline([sent], undefined),
		).toBeUndefined();
		// Idle since before the send (a TUI-only input never starts work).
		expect(nativeAgentChatPendingIdleDeadline([sent], 4_000)).toBe(
			10_000 + NATIVE_AGENT_PENDING_IDLE_GRACE_MS,
		);
		// Idle again after the work the prompt started.
		expect(nativeAgentChatPendingIdleDeadline([sent], 25_000)).toBe(
			25_000 + NATIVE_AGENT_PENDING_IDLE_GRACE_MS,
		);
		// Released once; no second deadline.
		expect(
			nativeAgentChatPendingIdleDeadline([{ ...sent, released: true }], 4_000),
		).toBeUndefined();
		// Several wait as one: the last sent has its whole grace period.
		expect(
			nativeAgentChatPendingIdleDeadline(
				[sent, pending({ sentAtMs: 12_000 })],
				4_000,
			),
		).toBe(12_000 + NATIVE_AGENT_PENDING_IDLE_GRACE_MS);
	});
});

describe("an unconfirmed send", () => {
	const snapshot = (entries: number, turnCompletedCount = "2") => ({
		transcript: transcript(
			Array.from({ length: entries }, (_, index) => ({
				role: "user" as const,
				text: `entry ${index}`,
			})),
		),
		turnCompletedCount,
	});

	it("clears its kept draft once the transcript shows its text, and only then", () => {
		const seen = (
			prompt: NativeAgentChatPendingPrompt,
			at: NativeAgentChatSnapshot,
		) =>
			nativeAgentChatSeenUnconfirmed(
				nativeAgentChatPendingAfterRead([prompt], at),
			)?.text;
		const held = pending({
			text: "entry 2",
			saidBefore: ["entry 0", "entry 1"],
			unconfirmed: true,
		});
		expect(seen(held, snapshot(2))).toBeUndefined();
		expect(seen(held, snapshot(3))).toBe("entry 2");
		// Another entry or the end of a turn is not this one being seen: what
		// never reached the terminal keeps its draft.
		expect(
			seen({ ...held, text: "never arrived" }, snapshot(3, "9")),
		).toBeUndefined();
		// The grace period only reopens the composer.
		expect(seen({ ...held, released: true }, snapshot(3))).toBe("entry 2");
		// Confirmed all along: the draft is not touched.
		expect(seen({ ...held, unconfirmed: false }, snapshot(3))).toBeUndefined();
	});

	it.each([
		"agent_runtime_native_input_unconfirmed",
		"backend_request_deadline_exceeded",
		"backend_request_worker_failed",
		"backend_transport_eof",
		"backend_transport_timeout",
	])("treats %s as possibly written and says so", (code) => {
		expect(nativeAgentInputMayHaveBeenWritten({ code })).toBe(true);
		expect(presentNativeAgentInputError({ code }).message).toBe(
			t("agents.nativeChat.error.unconfirmed"),
		);
	});

	it("treats a refusal as not written", () => {
		expect(
			nativeAgentInputMayHaveBeenWritten({ code: "hmux_agent_prompt_refused" }),
		).toBe(false);
	});
});

describe("native conversation input", () => {
	it("humanizes known refusals, shows a carried message, and keeps bare unknown tokens verbatim", () => {
		expect(
			presentNativeAgentInputError({ code: "hmux_agent_prompt_refused" }),
		).toEqual({
			message: t("agents.nativeChat.error.refused"),
			detail: "hmux_agent_prompt_refused",
		});
		expect(
			presentNativeAgentInputError({
				code: "hmux_input_draft_pending",
				message: "Host text",
			}),
		).toEqual({
			message: t("agents.nativeChat.error.terminalDraft"),
			detail: "hmux_input_draft_pending",
		});
		expect(
			presentNativeAgentInputError({
				code: "agent_runtime_native_request_invalid",
			}),
		).toEqual({
			message: t("agents.nativeChat.error.requestInvalid"),
			detail: "agent_runtime_native_request_invalid",
		});
		for (const code of [
			"agent_runtime_native_input_failed",
			"hmux_capability_missing",
			"backend_transport_unavailable",
		]) {
			expect(
				presentNativeAgentInputError({ code, message: "Carried sentence." }),
			).toEqual({ message: "Carried sentence.", detail: code });
		}
		expect(
			presentNativeAgentInputError({ code: "hmux_capability_missing" }),
		).toEqual({ message: "hmux_capability_missing" });
		expect(
			presentNativeAgentInputError({
				code: "hmux_capability_missing",
				message: "hmux_capability_missing",
			}),
		).toEqual({ message: "hmux_capability_missing" });
	});

	it("keeps a failure's token and its carried message", () => {
		expect(
			nativeAgentInputFailure(
				new DureBackendRequestError("hmux_capability_missing", "Translated.", {
					kind: "transport",
				}),
			),
		).toEqual({ code: "hmux_capability_missing", message: "Translated." });
		expect(
			nativeAgentInputFailure({ code: "hmux_agent_prompt_refused" }),
		).toEqual({ code: "hmux_agent_prompt_refused" });
		expect(nativeAgentInputFailure(new Error(""))).toEqual({
			code: "agent_runtime_native_input_failed",
		});
		expect(nativeAgentInputFailure("boom")).toEqual({
			code: "agent_runtime_native_input_failed",
		});
	});

	it("keys the draft to the pane's Agent and control plane, not one conversation", () => {
		const agent = {
			id: "agent-one",
			runtimeBinding: {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "local",
				hostId: "local",
				sessionId: "session-one",
				workspaceId: "workspace-one",
				backendProfileId: "qa-profile",
			},
		} as Agent;
		expect(nativeAgentChatDraftIdentity(agent)).toEqual({
			agentId: "agent-one",
			backendProfileId: "qa-profile",
			interactionSessionId: "native:agent-one",
		});
	});

	it("keys the runtime-owned chat state to the Agent's recorded conversation, as the pane did", () => {
		const recorded = (conversationId: string, terminalEpoch: string) =>
			managedBindingFixture({
				sessionId: "session-one",
				conversationIdentity: {
					...stopFenceFixture({ terminalEpoch }),
					schemaVersion: 1,
					sessionId: "session-one",
					workspaceId: "workspace-1",
					revision: "1",
					observedThroughOutputSeq: "1",
					source: "provider_event",
					providerId: "codex",
					conversationId,
				},
			});
		const agent = managedAgentFixture({
			id: "agent-one",
			provider: "codex",
			sessionId: "session-one",
			runtimeBinding: recorded("conversation-one", "epoch-one"),
		});
		const key = nativeAgentChatOwnerKey(agent);
		// The formula the pane keyed its state with before the Work view
		// shared it.
		expect(key).toBe(
			JSON.stringify([
				agentRuntimePresentationOwnerKey(agent),
				"conversation-one",
				"epoch-one",
			]),
		);
		// A copy of the same record keys the same state, so the pane and a
		// Work column agree.
		expect(nativeAgentChatOwnerKey({ ...agent })).toBe(key);
		for (const changed of [
			{ runtimeBinding: recorded("conversation-two", "epoch-one") },
			{ runtimeBinding: recorded("conversation-one", "epoch-two") },
			{
				executionProfile: {
					kind: "credential_reference" as const,
					reference_id: "account-b",
					credential_generation: "2",
				},
			},
		]) {
			expect(nativeAgentChatOwnerKey({ ...agent, ...changed })).not.toBe(key);
		}
		// No recorded conversation: the presentation owner alone.
		const unrecorded = {
			...agent,
			runtimeBinding: managedBindingFixture({ sessionId: "session-one" }),
		};
		expect(nativeAgentChatOwnerKey(unrecorded)).toBe(
			JSON.stringify([agentRuntimePresentationOwnerKey(unrecorded), null, null]),
		);
	});

	it("routes to the recorded local control plane", () => {
		const binding = {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "local",
			hostId: "local",
			sessionId: "session-one",
			workspaceId: "workspace-one",
		} as const;
		expect(
			nativeAgentPromptBackendProfileId({ runtimeBinding: binding } as Agent),
		).toBe("local");
		expect(
			nativeAgentPromptBackendProfileId({
				runtimeBinding: { ...binding, backendProfileId: "qa-profile" },
			} as Agent),
		).toBe("qa-profile");
	});
});
