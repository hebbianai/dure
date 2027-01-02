// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { ensureLangLoaded, setLang } from "@/lib/i18n";

vi.mock("@/lib/ipc", () => ({
	readChatAttachment: vi.fn(),
	readProviderTranscriptImages: vi.fn(),
}));

beforeEach(() => {
	setLang("en");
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

const user = (markdown: string): Body => ({ type: "message", role: "user", markdown });
const answer: Body = { type: "message", role: "assistant", markdown: "Done" };
const lines = () =>
	[...document.querySelectorAll('[data-slot="private-details-left-out"]')].map((line) => line.textContent);

function show(omitted: AgentTimelinePageV1["privateDetailsOmitted"], providerId?: string) {
	const value = page([
		[user("First"), "message-1"],
		[answer, "message-1"],
		[user("Second"), "message-2"],
		[answer, "message-2"],
	]);
	return render(
		<TranscriptContents
			page={{ ...value, binding: { ...value.binding, ...(providerId ? { providerId } : {}) }, place: { kind: "cloud" }, privateDetailsOmitted: omitted }}
			loadingOlder={false}
			onLoadOlder={async () => {}}
		/>,
	);
}

it("says at the message itself that the cloud got it without some details, once and with nothing to press", () => {
	show({ "message-1": 2 });
	expect(lines()).toEqual(["Claude Cloud got this with 2 details left out."]);
	const row = screen.getByText("First").closest("[data-agent-chat-row-anchors]");
	expect(row?.textContent).toContain("Claude Cloud got this with 2 details left out.");
	expect(screen.queryByRole("alert")).toBeNull();
	expect(screen.queryAllByRole("button")).toEqual([]);
});

it("counts one as one", () => {
	show({ "message-2": 1 });
	expect(lines()).toEqual(["Claude Cloud got this with 1 detail left out."]);
});

it("says it in Korean", async () => {
	await ensureLangLoaded("ko");
	setLang("ko");
	show({ "message-1": 2 });
	expect(lines()).toEqual(["Claude Cloud에는 이 메시지에서 정보 2건을 빼고 보냈습니다."]);
});

it("says the cloud where its name isn't known", () => {
	show({ "message-1": 2 }, "later");
	expect(lines()).toEqual(["The cloud got this with 2 details left out."]);
});

it("shows nothing for a backend that does not say", () => {
	show(undefined);
	expect(lines()).toEqual([]);
});
