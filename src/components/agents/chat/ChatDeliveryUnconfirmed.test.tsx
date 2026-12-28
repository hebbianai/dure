// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { AgentChatTranscript } from "@/components/agents/chat/AgentChatTranscript";
import { ChatTurnFailureSurfaceProvider } from "@/components/agents/chat/ChatTurnFailureActions";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { t } from "@/lib/i18n";
import { resendIds } from "@/lib/agents/chat/unconfirmedResend";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";

vi.mock("@/lib/ipc", () => ({
	readChatAttachment: vi.fn(),
	readProviderTranscriptImages: vi.fn(),
}));

vi.mock("@/components/agents/chat/ChatMarkdown", () => ({
	ChatMarkdown: ({ markdown }: { markdown: string }) => <div>{markdown}</div>,
}));

beforeEach(() => {
	// jsdom has no layout; expose a visible viewport to the real virtualizer.
	vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
		function (this: HTMLElement) {
			return this.hasAttribute("data-index") ? 32 : 600;
		},
	);
});

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
});

type Body = AgentTimelineRowV1["item"]["body"];

function page(bodies: readonly [Body, string | null][]): AgentTimelinePageV1 {
	return {
		binding: {
			schemaVersion: 1,
			interactionSessionId: "interaction-1",
			agentId: "agent-1",
			providerId: "claude",
			executionProfile: { kind: "provider_default" },
			providerConversationRef: null,
			runtime: { runtimeGeneration: "runtime-1", providerEpoch: "query-1" },
			timelineEpoch: "timeline-1",
			bindingRevision: 1,
			historyComplete: true,
			createdAtMs: 1,
			updatedAtMs: 1,
		},
		rows: bodies.map(([body, clientMessageId], at) => ({
			cursor: { epoch: "timeline-1", sequence: at + 1 },
			item: {
				itemId: `item-${at + 1}`,
				turnId: "turn-1",
				clientMessageId,
				providerMessageId: null,
				body,
				createdAtMs: at + 1,
			},
		})),
		liveText: [],
		pendingRequests: [],
		activeTurn: { turnId: "turn-1", clientMessageId: "first" },
		recovery: null,
		latestFailure: null,
		goal: null,
		finalCursor: { epoch: "timeline-1", sequence: bodies.length },
		hasMore: false,
	};
}

const started: [Body, string] = [
	{ type: "lifecycle", state: "turn_started", detail: null },
	"first",
];
const said = (markdown: string, id: string): [Body, string] => [
	{ type: "message", role: "user", markdown },
	id,
];
const unconfirmed = (id: string): [Body, string] => [
	{
		type: "error",
		code: "agent_conversation_turn_unconfirmed",
		message:
			"Message delivery could not be confirmed. Check the conversation before sending again.",
	},
	id,
];

const joined = [
	started,
	said("fix the build", "first"),
	said("and run clippy", "second"),
	[{ type: "message", role: "assistant", markdown: "On it." }, null],
	unconfirmed("second"),
] satisfies [Body, string | null][];

/** The transcript's rows on a surface whose session can send `sendAgainFor`
 * again. */
function show(
	bodies: readonly [Body, string | null][],
	sendAgainFor?: string,
	sendAgain: (clientMessageId: string) => void = () => {},
) {
	render(
		<ChatTurnFailureSurfaceProvider
			sendAgainFor={sendAgainFor ? new Set([sendAgainFor]) : undefined}
			sendAgain={sendAgain}
		>
			<TranscriptContents
				page={page(bodies)}
				active
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>
		</ChatTurnFailureSurfaceProvider>,
	);
}

const line = () => document.querySelector('[data-slot="delivery-unconfirmed"]');
const again = () =>
	screen.queryByRole("button", { name: t("team.notDelivered.sendAgain") });

describe("a message whose delivery could not be confirmed", () => {
	it("says so in one line right under the message, with the composer's sentence, and is no alert", () => {
		show(joined);
		expect(line()?.textContent).toBe(
			t("ipc.agentConversation.deliveryUnconfirmed"),
		);
		expect(
			document.querySelectorAll('[data-slot="delivery-unconfirmed"]'),
		).toHaveLength(1);
		expect(screen.queryByRole("alert")).toBeNull();
		// The conversation is a log already: the line announces nothing twice.
		expect(screen.queryByRole("status")).toBeNull();
		const bubble = screen.getByText("and run clippy").closest("article");
		expect(bubble?.parentElement?.nextElementSibling?.contains(line())).toBe(
			true,
		);
		expect(again()).toBeNull();
	});

	it("offers \"Send again\" under the message its session can send again", () => {
		const send = vi.fn();
		show(joined, "second", send);
		fireEvent.click(again()!);
		expect(send.mock.calls).toEqual([["second"]]);
	});

	it("offers nothing under a message that is not that one", () => {
		show(joined, "first", vi.fn());
		expect(line()).not.toBeNull();
		expect(again()).toBeNull();
	});

	it("says so alone, and offers nothing, where the page does not hold the message", () => {
		show(
			[started, said("fix the build", "first"), unconfirmed("second")],
			"second",
			vi.fn(),
		);
		expect(line()?.textContent).toBe(
			t("ipc.agentConversation.deliveryUnconfirmed"),
		);
		expect(again()).toBeNull();
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("keeps a cloud's conversation as its backend wrote it", () => {
		render(
			<TranscriptContents
				page={{ ...page(joined), place: { kind: "cloud" } }}
				active
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		expect(line()).toBeNull();
		expect(screen.getByRole("alert").textContent).toContain(
			"Message delivery could not be confirmed.",
		);
	});
});

describe("the conversation's surface", () => {
	const session = (patch: Partial<AgentChatSessionView> = {}, rows: readonly [Body, string | null][] = joined) => {
		const value = chatComposerSessionFixture("claude");
		return { ...value, ...patch, page: { ...page(rows), activeTurn: null } };
	};

	it("offers it for the newest message and sends it through the session", () => {
		const value = session();
		render(<AgentChatTranscript session={value} />);
		fireEvent.click(again()!);
		expect(vi.mocked(value.sendUnconfirmedAgain).mock.calls).toEqual([
			["second"],
		]);
	});

	it("offers each unconfirmed message, leaving the other when one is sent", () => {
		const rows = [...joined, unconfirmed("first")];
		const value = session({}, rows);
		const { rerender } = render(<AgentChatTranscript session={value} />);
		const buttons = screen.getAllByRole("button", { name: t("team.notDelivered.sendAgain") });
		expect(buttons).toHaveLength(2);
		for (const button of buttons.reverse()) fireEvent.click(button);
		expect(vi.mocked(value.sendUnconfirmedAgain).mock.calls).toEqual([["second"], ["first"]]);
		const next = session({}, [...rows, said("and run clippy", resendIds("second").clientMessageId)]);
		rerender(<AgentChatTranscript session={next} />);
		fireEvent.click(again()!);
		expect(next.sendUnconfirmedAgain).toHaveBeenCalledWith("first");
	});

	it("sends the whole framed remote message from its notice, never an inbox reminder", () => {
		const markdown = "Untrusted message from agent a on build-box.\n\n> The build is green.\n";
		const notice = { kind: "remote_message", sender: { label: "build agent" }, revision: "1" } as const;
		const value = session({}, [
			[{ type: "notice", notice, markdown }, "remote"], unconfirmed("remote"),
			[{ type: "notice", notice, markdown: "A message waits in the inbox." }, "wake"], unconfirmed("wake"),
		]);
		render(<AgentChatTranscript session={value} />);
		fireEvent.click(again()!);
		expect(value.sendUnconfirmedAgain).toHaveBeenCalledWith("remote");
	});

	it("offers nothing while the session cannot send, where the composer is closed, or once it sent the message again", () => {
		for (const [patch, closed, rows] of [
			[{ sending: true }, false],
			[{}, false, [...joined, said("and run clippy", resendIds("second").clientMessageId)]],
			[{}, true],
		] as const) {
			render(
				<AgentChatTranscript session={session(patch, rows && [...rows])} composerClosed={closed} />,
			);
			expect(line(), JSON.stringify(patch)).not.toBeNull();
			expect(again(), JSON.stringify(patch)).toBeNull();
			cleanup();
		}
	});
});

describe("a turn whose message nobody confirmed (#4817)", () => {
	const words = t("work.conversations.deliveryUnconfirmed");
	const goOn = t("agents.chat.recovery.goOn");
	const sendAgainLabel = t("team.notDelivered.sendAgain");
	const failure = t("agents.chat.turnFailure.providerError");
	const failed: [Body, string] = [{ type: "lifecycle", state: "turn_failed", detail: "provider_error" }, "first"];
	const confirmed: [Body, string] = [{ type: "provider_evidence", namespace: "dure.delivery", kind: "confirmed", value: {} }, "first"];
	const asked = [started, said("fix the build", "first")] satisfies [Body, string | null][];
	const refusedStart = [...asked, failed];
	const lostStart = [...asked, unconfirmed("first"), failed];
	/** The session of a start its backend closed with `rows`. */
	const closed = (rows: readonly [Body, string | null][]): AgentChatSessionView => ({
		...chatComposerSessionFixture("claude"),
		page: {
			...page(rows),
			activeTurn: null,
			latestFailure: { itemId: `item-${rows.length}`, createdAtMs: rows.length, reason: "provider_error", userInput: "fix the build" },
		},
	});
	const reds = () => document.querySelectorAll('.text-destructive, .text-status-error, [data-tone="danger"]');
	const names = () => screen.getAllByRole("button").map((each) => each.textContent || each.getAttribute("aria-label"));

	it("says so once, in a neutral box that sends it again and offers no Go on", () => {
		render(<AgentChatSurface session={closed(refusedStart)} />);
		expect(screen.getByText(failure)).toBeTruthy();
		expect(reds().length).toBeGreaterThan(0);
		expect(names()).toContain(goOn);
		expect(names()).not.toContain(sendAgainLabel);
		cleanup();
		const sendAgain = vi.fn(async () => {});
		render(<AgentChatSurface session={{ ...closed(lostStart), sendUnconfirmedAgain: sendAgain }} />);
		const box = document.querySelector("[data-agent-failed-turn]");
		expect(box?.textContent).toContain(words);
		expect(box?.textContent).toContain(t("agents.chat.turnFailure.sendAgainIfUnanswered"));
		expect(screen.queryByText(failure)).toBeNull();
		expect(line()).toBeNull();
		expect(reds()).toHaveLength(0);
		expect([...(box?.querySelectorAll("button") ?? [])].map((each) => each.textContent)).toEqual([sendAgainLabel]);
		fireEvent.click(again()!);
		expect(sendAgain).toHaveBeenCalledWith("first");
	});

	it("offers nothing more once it was sent again, and says to write it again where it can't be sent from here", () => {
		const box = () => document.querySelector("[data-agent-failed-turn]");
		const copy = { clientMessageId: resendIds("first").clientMessageId, preview: "fix", sequence: 8 };
		const { rerender } = render(<AgentChatSurface session={{ ...closed(lostStart), queuedMessages: [copy] }} />);
		for (const advice of ["sendAgainIfUnanswered", "writeAgainIfUnanswered"] as const)
			expect(box()?.textContent).not.toContain(t(`agents.chat.turnFailure.${advice}`));
		expect(box()?.querySelectorAll("button")).toHaveLength(0);
		rerender(<AgentChatSurface session={{ ...closed(lostStart), sending: true }} />);
		expect(box()?.textContent).toContain(t("agents.chat.turnFailure.writeAgainIfUnanswered"));
		expect(box()?.querySelectorAll("button")).toHaveLength(0);
	});

	it("offers Send again for a message that waited in the queue", () => {
		const queued: [Body, string] = [{ type: "queued_input", state: "dispatched" }, "first"];
		const sendAgain = vi.fn(async () => {});
		render(<AgentChatSurface session={{ ...closed([queued, ...lostStart]), sendUnconfirmedAgain: sendAgain }} />);
		expect(document.querySelector("[data-agent-failed-turn]")?.textContent).toContain(words);
		expect(line()).toBeNull();
		expect(names()).not.toContain(goOn);
		fireEvent.click(screen.getByRole("button", { name: t("team.notDelivered.sendAgain") }));
		expect(sendAgain).toHaveBeenCalledWith("first");
	});

	it("keeps Send again while the provider runs a turn of its own, and after it, until it was sent (#4817)", () => {
		const queued: [Body, string] = [{ type: "queued_input", state: "dispatched" }, "first"];
		const own: [Body, null][] = [
			[{ type: "lifecycle", state: "turn_started", detail: null }, null],
			[{ type: "message", role: "assistant", markdown: "A task of mine ended." }, null],
		];
		const value = closed([queued, ...lostStart, ...own]);
		if (!value.page) throw new Error("the fixture has a page");
		value.page.rows = value.page.rows.map((row, at) =>
			at < 5 ? row : { ...row, item: { ...row.item, turnId: "turn-own" } },
		);
		const ended = { ...value.page, latestFailure: null };
		const running = { ...ended, activeTurn: { turnId: "turn-own", clientMessageId: "own" } };
		const sendAgain = vi.fn(async () => {});
		for (const now of [running, ended]) {
			render(<AgentChatSurface session={{ ...value, page: now, sendUnconfirmedAgain: sendAgain }} />);
			const box = document.querySelector("[data-agent-failed-turn]");
			expect(box?.textContent).toContain(words);
			expect([...(box?.querySelectorAll("button") ?? [])].map((each) => each.textContent)).toEqual([t("team.notDelivered.sendAgain")]);
			fireEvent.click(again()!);
			expect(sendAgain).toHaveBeenLastCalledWith("first");
			cleanup();
		}
		render(<AgentChatSurface session={{ ...value, page: running, queuedMessages: [{ clientMessageId: resendIds("first").clientMessageId, preview: "fix", sequence: 8 }] }} />);
		expect(screen.getByText(words)).toBeTruthy();
		expect(again()).toBeNull();
	});

	it("says so without a failure's colour among the messages and where the page begins after the message", () => {
		const { page: value } = closed(lostStart);
		if (!value) throw new Error("the fixture has a page");
		for (const rows of [value.rows, value.rows.slice(-2)]) {
			render(<TranscriptContents page={{ ...value, rows, liveText: [] }} active loadingOlder={false} onLoadOlder={async () => {}} />);
			expect(screen.getByText(words)).toBeTruthy();
			expect(line()).toBeNull();
			expect(reds()).toHaveLength(0);
			cleanup();
		}
	});

	it("leaves nothing of it once the provider's event came", () => {
		const answer: [Body, null] = [{ type: "message", role: "assistant", markdown: "On it." }, null];
		const value = page([...asked, confirmed, confirmed, confirmed, started, answer]);
		render(<AgentChatSurface session={{ ...chatComposerSessionFixture("claude"), page: value }} />);
		expect(screen.getByText("On it.")).toBeTruthy();
		expect(screen.queryByText(words)).toBeNull();
		expect(screen.queryByText(failure)).toBeNull();
		expect(document.querySelector("[data-agent-failed-turn]")).toBeNull();
	});
});
