// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import { ChatTurnFailureSurfaceProvider } from "@/components/agents/chat/ChatTurnFailureActions";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { formatDureSendHeader } from "@/lib/agents/dureSendHeader";
import { t } from "@/lib/i18n";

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

function show(
	bodies: readonly [Body, string | null][],
	sendAgain?: (clientMessageId: string, markdown: string) => void,
	sentAgain?: string,
) {
	render(
		<ChatTurnFailureSurfaceProvider sendAgain={sendAgain} sentAgain={sentAgain}>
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
		show([
			started,
			said("fix the build", "first"),
			said("and run clippy", "second"),
			[{ type: "message", role: "assistant", markdown: "On it." }, null],
			unconfirmed("second"),
		]);
		expect(line()?.textContent).toContain(
			t("ipc.agentConversation.deliveryUnconfirmed"),
		);
		expect(document.querySelectorAll('[data-slot="delivery-unconfirmed"]')).toHaveLength(1);
		expect(screen.queryByRole("alert")).toBeNull();
		const bubble = screen.getByText("and run clippy").closest("article");
		expect(bubble?.parentElement?.nextElementSibling?.contains(line())).toBe(true);
	});

	it("offers the composer's Retry, which sends the message as a new one", () => {
		const send = vi.fn();
		show(
			[
				started,
				said("fix the build", "first"),
				said("and run clippy", "second"),
				unconfirmed("second"),
			],
			send,
		);
		fireEvent.click(retry()!);
		expect(send).toHaveBeenCalledExactlyOnceWith("second", "and run clippy");
	});

	it("offers nothing for a message the session already sent again", () => {
		show(
			[
				started,
				said("fix the build", "first"),
				said("and run clippy", "second"),
				unconfirmed("second"),
			],
			vi.fn(),
			"second",
		);
		expect(line()).not.toBeNull();
		expect(retry()).toBeNull();
	});

	it("keeps the sentence and offers nothing once the person sent a newer message", () => {
		show(
			[
				started,
				said("fix the build", "first"),
				said("and run clippy", "second"),
				unconfirmed("second"),
				said("and run clippy", "third"),
			],
			vi.fn(),
		);
		expect(line()).not.toBeNull();
		expect(retry()).toBeNull();
	});

	it("offers nothing while the session cannot send, or for a message another agent sent", () => {
		const rows = [
			started,
			said("fix the build", "first"),
			said("and run clippy", "second"),
			unconfirmed("second"),
		];
		show(rows);
		expect(line()).not.toBeNull();
		expect(retry()).toBeNull();
		cleanup();
		const header = formatDureSendHeader({ agentName: "build agent" });
		show(
			[
				started,
				said("fix the build", "first"),
				said(`${header} and run clippy`, "second"),
				unconfirmed("second"),
			],
			vi.fn(),
		);
		expect(line()).not.toBeNull();
		expect(retry()).toBeNull();
	});

	it("says so by itself where the page does not hold the message", () => {
		show([started, said("fix the build", "first"), unconfirmed("second")], vi.fn());
		expect(line()?.textContent).toContain(
			t("ipc.agentConversation.deliveryUnconfirmed"),
		);
		expect(retry()).toBeNull();
		expect(screen.queryByRole("alert")).toBeNull();
	});
});
