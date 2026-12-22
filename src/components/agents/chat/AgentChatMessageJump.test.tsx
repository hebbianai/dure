// @vitest-environment jsdom

import { useState } from "react";
import {
	act,
	cleanup,
	fireEvent,
	render,
	renderHook,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentChatTranscript } from "@/components/agents/chat/AgentChatTranscript";
import { useChatMessageJump } from "@/components/agents/chat/useChatMessageJump";
import { WorkspaceRuntimeProvider } from "@/components/workspace/WorkspaceRuntimeContext";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type {
	AgentTimelinePageV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import { useChatMessageJumpStore } from "@/lib/agents/chat/chatMessageJumpStore";
import { t } from "@/lib/i18n";
import { onOpenNativeSearch } from "@/lib/search/nativeSearchBus";
import { TerminalPresentationRoleStore } from "@/lib/terminal/presentation/terminalPresentationRoleStore";

vi.mock("@/components/agents/chat/ChatMarkdown", () => ({
	ChatMarkdown: ({ markdown }: { markdown: string }) => <div>{markdown}</div>,
}));

function messageRow(
	sequence: number,
	role: "user" | "assistant",
	markdown: string,
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `msg-${sequence}`,
			turnId: `turn-${Math.ceil(sequence / 2)}`,
			clientMessageId: `turn-${Math.ceil(sequence / 2)}`,
			providerMessageId: null,
			body: { type: "message", role, markdown },
			createdAtMs: sequence * 1_000,
		},
	};
}

function buildPage(
	rows: AgentTimelineRowV1[],
	hasMore: boolean,
): AgentTimelinePageV1 {
	return {
		binding: {
			schemaVersion: 1,
			interactionSessionId: "session-ended",
			agentId: "agent-ended",
			providerId: "claude",
			executionProfile: { kind: "provider_default" },
			providerConversationRef: null,
			runtime: { runtimeGeneration: "gen-1", providerEpoch: "epoch-1" },
			timelineEpoch: "timeline-1",
			bindingRevision: 1,
			historyComplete: !hasMore,
			createdAtMs: 1,
			updatedAtMs: 1,
		},
		rows,
		liveText: [],
		pendingRequests: [],
		activeTurn: null,
		latestFailure: null,
		recovery: null,
		goal: null,
		finalCursor: {
			epoch: "timeline-1",
			sequence: rows[rows.length - 1]?.cursor.sequence ?? 0,
		},
		hasMore,
	};
}

const EMPTY_LIVE_TEXT: readonly [] = [];

function sessionView(
	page: AgentTimelinePageV1,
	overrides: Partial<AgentChatSessionView> = {},
): AgentChatSessionView {
	const { liveText: _, ...settledPage } = page;
	return {
		phase: "ready",
		page: settledPage,
		reconnecting: false,
		sending: false,
		savingGoal: false,
		retryTurnAvailable: false,
		interrupting: false,
		loadingOlder: false,
		queuedMessages: [],
		liveText: { subscribe: () => () => {}, read: () => EMPTY_LIVE_TEXT },
		draftIdentity: {
			agentId: "agent-ended",
			backendProfileId: "local",
			interactionSessionId: "session-ended",
		},
		putGoal: vi.fn(async () => true),
		retryConnection: vi.fn(),
		loadOlder: vi.fn(async () => {}),
		readProviderHistory: vi.fn(async () => null),
		send: vi.fn(async () => {}),
		dequeueMessage: vi.fn(async () => ""),
		loadMoreQueued: vi.fn(async () => {}),
		retryTurn: vi.fn(async () => {}),
		editRetryableTurn: vi.fn(async () => {}),
		answerPending: vi.fn(async () => {}),
		interrupt: vi.fn(async () => {}),
		resumeProvider: vi.fn(async () => {}),
		dismissActionError: vi.fn(),
		...overrides,
	};
}

describe("AgentChatTranscript message jump", () => {
	beforeEach(() => {
		vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
			function (this: HTMLElement) {
				return this.hasAttribute("data-index") ? 32 : 600;
			},
		);
		useChatMessageJumpStore.setState({ jump: null, returnBanner: null });
	});

	afterEach(() => {
		cleanup();
		vi.restoreAllMocks();
		useChatMessageJumpStore.setState({ jump: null, returnBanner: null });
	});

	it("pages older retained history of an ended conversation without restarting it or sending input, highlights the target with nearby replies, and returns to search", async () => {
		const newerRows: AgentTimelineRowV1[] = [
			messageRow(5, "user", "Follow-up prompt"),
			messageRow(6, "assistant", "Follow-up answer"),
			{
				cursor: { epoch: "timeline-1", sequence: 7 },
				item: {
					itemId: "exit-7",
					turnId: null,
					clientMessageId: null,
					providerMessageId: null,
					body: {
						type: "lifecycle",
						state: "session_exited",
						detail: "completed",
					},
					createdAtMs: 7_000,
				},
			},
		];
		const olderRows: AgentTimelineRowV1[] = [
			messageRow(1, "user", "Check the postgres crash"),
			messageRow(2, "assistant", "Investigated ECONNREFUSED on port 5432"),
			messageRow(3, "user", "What fixed it?"),
			messageRow(4, "assistant", "Restarted the replica pool"),
		];

		const roleStore = new TerminalPresentationRoleStore();
		const send = vi.fn(async () => {});
		const resumeProvider = vi.fn(async () => {});
		const loadOlderSpy = vi.fn();

		function Harness() {
			const [page, setPage] = useState(() => buildPage(newerRows, true));
			const loadOlder = async () => {
				loadOlderSpy();
				setPage(buildPage([...olderRows, ...newerRows], false));
			};
			return (
				<WorkspaceRuntimeProvider
					desktopId="desk-1"
					active
					presentationRoleStore={roleStore}
					commitLayout={() => true}
				>
					<AgentChatTranscript
						session={sessionView(page, {
							loadOlder,
							send,
							resumeProvider,
						})}
					/>
				</WorkspaceRuntimeProvider>
			);
		}

		useChatMessageJumpStore.getState().requestJump({
			backendProfileId: "local",
			agentId: "agent-ended",
			interactionSessionId: "session-ended",
			timelineEpoch: "timeline-1",
			sequence: 2,
			itemId: "msg-2",
			query: "ECONNREFUSED",
			accountScopeKey: "scope-1",
		});

		render(<Harness />);

		await waitFor(() => expect(loadOlderSpy).toHaveBeenCalledTimes(1));

		// Ended conversation was only read: never restarted, never sent input.
		expect(resumeProvider).not.toHaveBeenCalled();
		expect(send).not.toHaveBeenCalled();

		// Target message is highlighted and nearby replies are visible alongside it.
		await waitFor(() => {
			const highlighted = document.querySelector('[data-highlighted="true"]');
			expect(highlighted?.textContent).toContain("ECONNREFUSED on port 5432");
		});
		expect(screen.getByText("Check the postgres crash")).toBeTruthy();
		expect(screen.getByText("Restarted the replica pool")).toBeTruthy();

		// Clicking "Back to search results" reopens search preserving query and place.
		const reopened = vi.fn();
		const unsubscribe = onOpenNativeSearch(reopened);
		try {
			const backButton = screen.getByRole("button", {
				name: t("search.message.backToResults"),
			});
			act(() => {
				fireEvent.click(backButton);
			});
			expect(reopened).toHaveBeenCalledWith("", { restoreMessageSearch: true });
		} finally {
			unsubscribe();
		}
	});

	it("keeps jumpTarget stable with its monotonic token after landing and clears it on session switch", async () => {
		const page = buildPage(
			[
				messageRow(1, "user", "First prompt"),
				messageRow(2, "assistant", "Matched reply"),
			],
			false,
		);
		const loadOlder = vi.fn(async () => {});

		const requested = useChatMessageJumpStore.getState().requestJump({
			backendProfileId: "local",
			agentId: "agent-ended",
			interactionSessionId: "session-ended",
			timelineEpoch: "timeline-1",
			sequence: 2,
			itemId: "msg-2",
			query: "Matched",
			accountScopeKey: "scope-1",
		});

		const { result, rerender } = renderHook(
			({
				backendProfileId,
				interactionSessionId,
			}: {
				backendProfileId: string;
				interactionSessionId: string;
			}) =>
				useChatMessageJump({
					backendProfileId,
					interactionSessionId,
					page,
					loadOlder,
				}),
			{
				initialProps: {
					backendProfileId: "local",
					interactionSessionId: "session-ended",
				},
			},
		);

		await waitFor(() => {
			expect(result.current.jumping).toBe(false);
			expect(result.current.jumpTarget).toEqual({
				timelineEpoch: "timeline-1",
				sequence: 2,
				itemId: "msg-2",
				token: requested.id,
			});
		});

		// Subsequent re-renders keep jumpTarget defined so the virtualizer never loses showRow.
		rerender({
			backendProfileId: "local",
			interactionSessionId: "session-ended",
		});
		expect(result.current.jumpTarget).toEqual({
			timelineEpoch: "timeline-1",
			sequence: 2,
			itemId: "msg-2",
			token: requested.id,
		});

		// Switching to another conversation clears the landed jump target.
		rerender({
			backendProfileId: "local",
			interactionSessionId: "session-other",
		});
		await waitFor(() => {
			expect(result.current.jumpTarget).toBeUndefined();
		});
	});
});
