import { describe, expect, it } from "vitest";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import {
	projectAgentChatTranscript,
	segmentAgentChatRows,
} from "@/lib/agents/chat/agentChatProjection";
import {
	NATIVE_AGENT_PENDING_IDLE_GRACE_MS,
	type NativeAgentChatPendingPrompt,
	nativeAgentChatComposerReason,
	nativeAgentChatComposerState,
	nativeAgentChatDraftIdentity,
	nativeAgentChatIdle,
	nativeAgentChatLivePending,
	nativeAgentChatOwnerKey,
	nativeAgentChatPage,
	nativeAgentChatPendingEchoed,
	nativeAgentChatPendingIdleDeadline,
	nativeAgentChatPendingSettled,
	nativeAgentChatRefreshCursor,
	nativeAgentChatSeenUnconfirmed,
	nativeAgentInputFailure,
	nativeAgentInputMayHaveBeenWritten,
	nativeAgentPromptBackendProfileId,
	nativeTranscriptReadFailure,
	nativeTranscriptToolCalls,
	nativeTranscriptUserEntries,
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
	userEntriesAtSend: 2,
	turnCompletedCountAtSend: "2",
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
			pending: pending(),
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
				pending: released,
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
				pending: released,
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
			pending: queued,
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
			pending: { ...queued, released: true },
		});
		expect(queuedRow(released)).toEqual([]);
		const idle = blocks(released);
		expect(idle[idle.length - 1]).toMatchObject({
			state: "completed",
			messages: ["user:Third question"],
		});
	});

	it("shows a prompt sent before any transcript loaded once when the transcript ends with it", () => {
		const repeated = transcript([
			{ role: "user", text: "continue" },
			{ role: "agent", text: "Done." },
		]);
		const unread = pending({ text: "continue\n", userEntriesAtSend: null });
		expect(nativeAgentChatPendingEchoed(unread, repeated)).toBe(true);
		expect(nativeAgentChatPendingEchoed(unread, conversation)).toBe(false);
		// A known send-time count never hides the row: the count settles it.
		expect(
			nativeAgentChatPendingEchoed(
				pending({ text: "continue", userEntriesAtSend: 1 }),
				repeated,
			),
		).toBe(false);
		const page = nativeAgentChatPage({
			source,
			transcript: repeated,
			terminalEpoch: "epoch-one",
			working: false,
			pending: unread,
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

	it("stays pending until the transcript holds the prompt or a later turn completed", () => {
		expect(nativeTranscriptUserEntries(conversation)).toBe(2);
		expect(nativeAgentChatPendingSettled(pending(), undefined)).toBe(false);
		expect(
			nativeAgentChatPendingSettled(pending(), {
				transcript: conversation,
				turnCompletedCount: "2",
			}),
		).toBe(false);
		expect(
			nativeAgentChatPendingSettled(pending(), {
				transcript: transcript([
					...conversation.entries,
					{ role: "user", text: "Third question" },
				]),
				turnCompletedCount: "2",
			}),
		).toBe(true);
		expect(
			nativeAgentChatPendingSettled(pending(), {
				transcript: conversation,
				turnCompletedCount: "10",
			}),
		).toBe(true);
		expect(
			nativeAgentChatPendingSettled(
				pending({
					userEntriesAtSend: null,
					turnCompletedCountAtSend: undefined,
				}),
				{ transcript: conversation, turnCompletedCount: "0" },
			),
		).toBe(false);
	});

	it("holds a sent prompt live only until the newest read settles it", () => {
		const sent = pending();
		expect(nativeAgentChatLivePending(undefined, undefined)).toBeUndefined();
		expect(nativeAgentChatLivePending(sent, undefined)).toBe(sent);
		expect(
			nativeAgentChatLivePending(sent, {
				transcript: conversation,
				turnCompletedCount: "2",
			}),
		).toBe(sent);
		expect(
			nativeAgentChatLivePending(sent, {
				transcript: conversation,
				turnCompletedCount: "3",
			}),
		).toBeUndefined();
	});

	it("never settles a prompt sent before any transcript loaded on matching text alone", () => {
		// "continue" after an earlier "continue": the older entry must not
		// settle the new prompt while the Host is still taking it up.
		const unread = pending({
			text: "continue",
			userEntriesAtSend: null,
			turnCompletedCountAtSend: "2",
		});
		const repeated = transcript([
			...conversation.entries,
			{ role: "user", text: "continue" },
			{ role: "agent", text: "Done." },
		]);
		expect(
			nativeAgentChatPendingSettled(unread, {
				transcript: repeated,
				turnCompletedCount: "2",
			}),
		).toBe(false);
		expect(
			nativeAgentChatPendingSettled(unread, {
				transcript: repeated,
				turnCompletedCount: "3",
			}),
		).toBe(true);
	});

	it("releases a prompt nothing records once the runtime stayed idle through the grace period", () => {
		expect(NATIVE_AGENT_PENDING_IDLE_GRACE_MS).toBeGreaterThanOrEqual(10_000);
		const sent = pending({ sentAtMs: 10_000 });
		// Not idle: no deadline, the prompt stays pending.
		expect(nativeAgentChatPendingIdleDeadline(sent, undefined)).toBeUndefined();
		// Idle since before the send (a TUI-only input never starts work).
		expect(nativeAgentChatPendingIdleDeadline(sent, 4_000)).toBe(
			10_000 + NATIVE_AGENT_PENDING_IDLE_GRACE_MS,
		);
		// Idle again after the work the prompt started.
		expect(nativeAgentChatPendingIdleDeadline(sent, 25_000)).toBe(
			25_000 + NATIVE_AGENT_PENDING_IDLE_GRACE_MS,
		);
		// Released once; no second deadline.
		expect(
			nativeAgentChatPendingIdleDeadline({ ...sent, released: true }, 4_000),
		).toBeUndefined();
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

	it("clears its kept draft once seen, and only then", () => {
		const held = pending({ unconfirmed: true });
		expect(nativeAgentChatSeenUnconfirmed(held, snapshot(2))).toBeUndefined();
		// What the send took from the draft, files too.
		expect(nativeAgentChatSeenUnconfirmed(held, snapshot(3))).toBe(held.draft);
		expect(nativeAgentChatSeenUnconfirmed(held, snapshot(2, "3"))).toBe(
			held.draft,
		);
		// Released unseen, or confirmed all along: the draft is not touched.
		expect(
			nativeAgentChatSeenUnconfirmed({ ...held, released: true }, snapshot(3)),
		).toBeUndefined();
		expect(
			nativeAgentChatSeenUnconfirmed(pending(), snapshot(3)),
		).toBeUndefined();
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

describe("native conversation composer", () => {
	const idle = { lifecycle: "running", attention: "none" } as const;
	it("is ready only at an idle prompt with no attention", () => {
		expect(nativeAgentChatIdle({ runtime: idle, state: "waiting" })).toBe(true);
		for (const [runtime, state] of [
			[undefined, "waiting"],
			[{ ...idle, lifecycle: "exited" }, "waiting"],
			[{ ...idle, attention: "approval_required" }, "waiting"],
			[idle, "working"],
			[idle, "blocked"],
		] as const) {
			expect(nativeAgentChatIdle({ runtime, state })).toBe(false);
		}
		expect(
			nativeAgentChatComposerState({
				runtime: idle,
				state: "waiting",
				sending: false,
				pending: undefined,
			}),
		).toEqual({ kind: "ready" });
	});

	it("stays open after a turn that ended on a provider error, as the Host admits it", () => {
		// An API or network error, an overload or a limit ended the turn: the
		// provider is back at its own prompt, so a message continues it.
		const failed = {
			runtime: { ...idle, attention: "error" },
			state: "error",
			sending: false,
			pending: undefined,
		} as const;
		expect(nativeAgentChatComposerState(failed)).toEqual({ kind: "ready" });
		expect(nativeAgentChatComposerReason({ kind: "ready" })).toBeNull();
		expect(nativeAgentChatIdle(failed)).toBe(true);
		// A sent prompt still waits to be seen, and a send in flight still
		// holds the next one.
		expect(nativeAgentChatComposerState({ ...failed, pending: {} })).toEqual({
			kind: "disabled",
			reason: "pending",
		});
		expect(nativeAgentChatComposerState({ ...failed, sending: true })).toEqual({
			kind: "disabled",
			reason: "sending",
		});
		// A dialog the program opened since would take the text as its answer.
		expect(
			nativeAgentChatComposerState({
				...failed,
				runtime: { ...failed.runtime, programStatus: { state: "blocked" } },
			}),
		).toEqual({ kind: "disabled", reason: "attention" });
		// Waits that take typed text as their answer or hold the keys still
		// close it, with the reasons they show.
		for (const [attention, state, approvalShown, reason] of [
			["approval_required", "blocked", true, "approval"],
			["approval_required", "blocked", false, "attention"],
			["input_required", "input", false, "attention"],
			["input_required", "signedOut", false, "attention"],
		] as const) {
			expect(
				nativeAgentChatComposerState({
					...failed,
					runtime: { ...idle, attention },
					state,
					approvalShown,
				}),
			).toEqual({ kind: "disabled", reason });
		}
	});

	it("takes a message while the agent works when its provider's prompt queues typed input", () => {
		const working = {
			runtime: { ...idle, programStatus: { state: "working" } },
			state: "working",
			sending: false,
			inputWhileWorking: "accepted",
		} as const;
		expect(nativeAgentChatComposerState({ ...working, pending: undefined })).toEqual({
			kind: "ready",
		});
		// Only the program's own word that it is working opens Send: a
		// program that reports nothing may be showing a dialog.
		for (const programStatus of [
			undefined,
			{ state: "idle" },
			{ state: "done" },
		] as const) {
			expect(
				nativeAgentChatComposerState({
					...working,
					runtime: { ...idle, ...(programStatus ? { programStatus } : {}) },
					pending: undefined,
				}),
			).toEqual({ kind: "disabled", reason: "unreported" });
		}
		// A queued message the agent has not taken up holds the next one; it
		// says so itself in the conversation, so the composer adds no hint.
		const queued = nativeAgentChatComposerState({
			...working,
			pending: { whileWorking: true },
		});
		expect(queued).toEqual({ kind: "disabled", reason: "queued" });
		expect(nativeAgentChatComposerReason(queued)).toBeNull();
		// A prompt sent at the idle prompt that the agent now works on.
		expect(nativeAgentChatComposerState({ ...working, pending: {} })).toEqual({
			kind: "disabled",
			reason: "pending",
		});
		expect(
			nativeAgentChatComposerState({
				...working,
				pending: { whileWorking: true, released: true },
			}),
		).toEqual({ kind: "ready" });
		// Typed text and Enter would answer an approval: the card answers it.
		expect(
			nativeAgentChatComposerState({
				...working,
				runtime: { ...idle, attention: "approval_required" },
				state: "blocked",
				pending: undefined,
				approvalShown: true,
			}),
		).toEqual({ kind: "disabled", reason: "approval" });
		// A dialog the program reports open would take the text as its answer.
		expect(
			nativeAgentChatComposerState({
				...working,
				runtime: { ...idle, programStatus: { state: "blocked" } },
				pending: undefined,
			}),
		).toEqual({ kind: "disabled", reason: "attention" });
		// The working turn is never an idle prompt for idle-only rules.
		expect(nativeAgentChatIdle({ runtime: idle, state: "working" })).toBe(false);
	});

	it("says which of the agent's own facts keeps Send closed during a turn", () => {
		const turn = {
			runtime: { ...idle, programStatus: { state: "working" } },
			state: "working",
			sending: false,
			pending: undefined,
		} as const;
		const reasons = Object.fromEntries(
			(["accepted", "host_predates", "idle_only"] as const).map((input) => [
				input,
				nativeAgentChatComposerState({ ...turn, inputWhileWorking: input }),
			]),
		);
		expect(reasons).toEqual({
			accepted: { kind: "ready" },
			// The provider would take it; a Host on the current build would too.
			host_predates: { kind: "disabled", reason: "hostOutdated" },
			idle_only: { kind: "disabled", reason: "working" },
		});
		// Only the Host that predates the capability has a remedy to offer.
		expect(nativeAgentChatComposerReason(reasons.host_predates)).toEqual({
			text: t("agents.nativeChat.reason.hostOutdated"),
			remedy: "rehost",
		});
		expect(nativeAgentChatComposerReason(reasons.idle_only)).toEqual({
			text: t("agents.nativeChat.reason.working"),
		});
		// Attention and a sent prompt still come first; at an idle prompt the
		// Host's age changes nothing.
		for (const inputWhileWorking of ["host_predates", "idle_only"] as const) {
			expect(
				nativeAgentChatComposerState({
					...turn,
					inputWhileWorking,
					runtime: { ...idle, programStatus: { state: "blocked" } },
				}),
			).toEqual({ kind: "disabled", reason: "attention" });
			expect(
				nativeAgentChatComposerState({
					...turn,
					inputWhileWorking,
					runtime: idle,
					state: "waiting",
				}),
			).toEqual({ kind: "ready" });
		}
		expect(nativeAgentChatComposerState({ ...turn, sending: true })).toEqual({
			kind: "disabled",
			reason: "sending",
		});
	});

	it.each([
		[{ runtime: undefined, state: "waiting" }, "unavailable"],
		[
			{ runtime: { ...idle, lifecycle: "exited" }, state: "waiting" },
			"unavailable",
		],
		[{ state: "waiting", sending: true }, "sending"],
		[
			{
				runtime: { ...idle, attention: "approval_required" },
				state: "blocked",
			},
			"attention",
		],
		[
			{
				runtime: { ...idle, attention: "approval_required" },
				state: "blocked",
				approvalShown: true,
			},
			"approval",
		],
		[
			{
				runtime: { ...idle, programStatus: { state: "blocked" } },
				state: "waiting",
			},
			"attention",
		],
		[{ state: "input" }, "attention"],
		[
			{
				runtime: {
					...idle,
					attention: "error",
					programStatus: { state: "blocked" },
				},
				state: "error",
			},
			"attention",
		],
		[{ state: "working" }, "working"],
		[{ state: "working", pending: {} }, "working"],
		[{ state: "waiting", pending: {} }, "pending"],
		[{ state: "unknown" }, "unavailable"],
		[{ state: "connecting" }, "unavailable"],
	] as const)("explains a closed composer (%o → %s)", (input, reason) => {
		const state = nativeAgentChatComposerState({
			runtime: "runtime" in input ? input.runtime : idle,
			state: input.state,
			sending: "sending" in input ? input.sending : false,
			pending: "pending" in input ? input.pending : undefined,
			approvalShown: "approvalShown" in input ? input.approvalShown : false,
		});
		expect(state).toEqual({ kind: "disabled", reason });
		expect(nativeAgentChatComposerReason(state)).toEqual({
			text: t(`agents.nativeChat.reason.${reason}`),
		});
	});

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
