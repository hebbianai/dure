// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import { AgentChatTranscript } from "@/components/agents/chat/AgentChatTranscript";
import { ChatTurnFailureSurfaceProvider } from "@/components/agents/chat/ChatTurnFailureActions";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { t } from "@/lib/i18n";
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
			sendAgainFor={sendAgainFor}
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
const retry = () =>
	screen.queryByRole("button", { name: t("agents.chat.retrySend") });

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
		expect(retry()).toBeNull();
	});

	it("offers the composer's Retry under the message its session can send again", () => {
		const send = vi.fn();
		show(joined, "second", send);
		fireEvent.click(retry()!);
		expect(send.mock.calls).toEqual([["second"]]);
	});

	it("offers nothing under a message that is not that one", () => {
		show(joined, "first", vi.fn());
		expect(line()).not.toBeNull();
		expect(retry()).toBeNull();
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
		expect(retry()).toBeNull();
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
	const session = (patch: Partial<AgentChatSessionView> = {}) => {
		const value = chatComposerSessionFixture("claude");
		return { ...value, ...patch, page: { ...page(joined), activeTurn: null } };
	};

	it("offers Retry for the newest message and sends it through the session", () => {
		const value = session();
		render(<AgentChatTranscript session={value} />);
		fireEvent.click(retry()!);
		expect(vi.mocked(value.sendUnconfirmedAgain).mock.calls).toEqual([
			["second"],
		]);
	});

	it("offers nothing while the session cannot send, where the composer is closed, or once it sent the message again", () => {
		for (const [patch, closed] of [
			[{ sending: true }, false],
			[{ sentAgainMessageId: "second" }, false],
			[{}, true],
		] as const) {
			render(
				<AgentChatTranscript session={session(patch)} composerClosed={closed} />,
			);
			expect(line(), JSON.stringify(patch)).not.toBeNull();
			expect(retry(), JSON.stringify(patch)).toBeNull();
			cleanup();
		}
	});
});
