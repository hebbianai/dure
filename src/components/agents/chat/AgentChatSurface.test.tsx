// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { presentAgentRuntimeRepair } from "@/lib/agents/agentRuntimeRepair";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type {
	AgentTimelineLiveTextV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";
import {
	NO_PREVIOUS_BACKEND,
	usePreviousBackendStore,
} from "@/lib/platform/previousBackend";
import { compactDuration } from "@/lib/ui/moment";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { heldLiveText } from "@/test/chatLiveTextFixture";
import { previousBackendFixture } from "@/test/previousBackendFixture";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({
	copyTextToClipboard: vi.fn(async () => true),
}));

vi.mock("@/lib/platform/clipboardWrite", () => ({
	copyTextToClipboard: mocks.copyTextToClipboard,
}));

function session(): AgentChatSessionView {
	return {
		draftIdentity: {
			agentId: "agent-1",
			backendProfileId: "local",
			interactionSessionId: "interaction-1",
		},
		phase: "ready",
		reconnecting: false,
		sending: false,
		savingGoal: false,
		putGoal: vi.fn(async () => true),
		retryTurnAvailable: false,
		interrupting: false,
		loadingOlder: false,
		queuedMessages: [],
		page: {
			binding: {
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				agentId: "agent-1",
				providerId: "claude",
				executionProfile: { kind: "provider_default" },
				providerConversationRef: null,
				runtime: {
					runtimeGeneration: "runtime-1",
					providerEpoch: "query-1",
				},
				timelineEpoch: "timeline-1",
				bindingRevision: 1,
				historyComplete: true,
				createdAtMs: 1,
				updatedAtMs: 1,
			},
			rows: [
				{
					cursor: { epoch: "timeline-1", sequence: 1 },
					item: {
						itemId: "item-1",
						turnId: null,
						clientMessageId: null,
						providerMessageId: "provider-message-1",
						body: {
							type: "message",
							role: "assistant",
							markdown: "Hello from Claude",
						},
						createdAtMs: 1,
					},
				},
			],
			pendingRequests: [],
			activeTurn: null,
			recovery: null,
			latestFailure: null,
			goal: null,
			finalCursor: { epoch: "timeline-1", sequence: 1 },
			hasMore: false,
		},
		liveText: heldLiveText(),
		retryConnection: vi.fn(),
		loadOlder: vi.fn(async () => {}),
		readProviderHistory: vi.fn(async () => null),
		send: vi.fn(async () => {}),
		resendFailedTurn: vi.fn(async () => {}),
		sendUnconfirmedAgain: vi.fn(async () => {}),
		answerCloudQuestion: vi.fn(async () => {}),
		retryTurn: vi.fn(async () => {}),
		editRetryableTurn: vi.fn(async () => undefined),
		answerPending: vi.fn(async () => {}),
		interrupt: vi.fn(async () => {}),
		resumeProvider: vi.fn(async () => {}),
		dismissActionError: vi.fn(),
		loadMoreQueued: vi.fn(async () => {}),
		dequeueMessage: vi.fn(async () => ""),
	};
}

function reasoning(text: string): AgentTimelineLiveTextV1[] {
	return [
		{
			streamId: "stream-1",
			itemId: "live-1",
			kind: "reasoning",
			text,
			turnId: null,
			clientMessageId: null,
			providerMessageId: "provider-live-1",
			updatedAtMs: text.length,
		},
	];
}

describe("AgentChatSurface", () => {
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

	it("shows an observed terminal compaction between turns and drops it when the stream leaves", () => {
		const value = session();
		const agent = agentFixture({ id: value.draftIdentity.agentId });
		const previous = useStore.getState();
		const words = t("common.compactingConversation");
		try {
			useStore.setState({
				agents: [agent],
				sessionAgentRuntimeState: { [agent.sessionId]: {
					terminalEpoch: "epoch", revision: "1", observedThroughOutputSeq: "1",
					lifecycle: "running", activity: "waiting", attention: "none",
					source: "provider_event", compactingSinceUnixMs: Date.now(),
				} },
				sessionAgentRuntimeObservers: { [agent.sessionId]: { stream: "epoch" } },
			});
			render(<AgentChatSurface session={value} />);
			expect(screen.getByText(words)).toBeTruthy();
			act(() => useStore.setState({ sessionAgentRuntimeObservers: { [agent.sessionId]: {} } }));
			expect(screen.queryByText(words)).toBeNull();
		} finally {
			act(() => useStore.setState({
				agents: previous.agents,
				sessionAgentRuntimeState: previous.sessionAgentRuntimeState,
				sessionAgentRuntimeObservers: previous.sessionAgentRuntimeObservers,
			}));
		}
	});

	it("shows manual compaction without a turn until it ends and uses the pane title for queued messages", () => {
		vi.useFakeTimers();
		const value = session();
		value.queuedMessages = [{ clientMessageId: "next", sequence: 1, preview: "Please lint" }];
		const { agentId, interactionSessionId } = value.draftIdentity;
		const previous = useStore.getState();
		const agent = agentFixture({ id: agentId, name: "release", interactionProfile: {
			schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId,
		} });
		const show = (since?: number) => act(() => useStore.setState({
			agents: [agent],
			sessionTitle: { [agent.sessionId]: "Release walkthrough" },
			structuredAgentRuntimeTiers: { local: { [agentId]: {
				agentId, interactionSessionId, timelineEpoch: "timeline-1", turnCompletedSequence: "0",
				activity: "waiting", lifecycle: "running", attention: "none", compactingSinceUnixMs: since,
			} } },
		}));
		try {
			const now = Date.now();
			show(now);
			render(<AgentChatSurface session={value} />);
			const words = t("common.compactingConversation");
			const status = () => screen.getByText(words).parentElement?.textContent;
			expect(status()).toBe(words);
			expect(screen.queryByText(t("agents.chat.streaming"))).toBeNull();
			const caption = t("team.notDelivered.compacting", { agent: "Release walkthrough" });
			expect(screen.getByText(caption)).toBeTruthy();
			act(() => vi.advanceTimersByTime(6_000));
			expect(screen.getByText(caption)).toBeTruthy();
			show(now - 60_000);
			expect(status()).toBe(`${words} · ${compactDuration([[1, "minute"]])}`);
			show();
			expect(screen.queryByText(words)).toBeNull();
			expect(screen.queryByText(caption)).toBeNull();
			expect(screen.queryByText(t("agents.chat.streaming"))).toBeNull();
		} finally {
			vi.useRealTimers();
			act(() => useStore.setState({
				agents: previous.agents, sessionTitle: previous.sessionTitle,
				structuredAgentRuntimeTiers: previous.structuredAgentRuntimeTiers,
			}));
		}
	});

	it("times only compaction and updates the waiting message without a new turn", () => {
		const value = session();
		const active = { turnId: "turn-1", clientMessageId: "msg" };
		value.activeTurn = active;
		value.queuedMessages = [{ clientMessageId: "next", sequence: 1, preview: "Please lint" }];
		if (!value.page) throw new Error("expected a timeline page");
		value.page.activeTurn = active;
		const [first] = value.page.rows;
		value.page.rows = [
			{ ...first, item: { ...first.item, ...active, body: { type: "message", role: "user", markdown: "Run the tests" } } },
			{ cursor: { ...first.cursor, sequence: 2 }, item: {
				...first.item, clientMessageId: active.clientMessageId, itemId: "waiting",
				body: { type: "provider_evidence", namespace: "provider.claude", kind: "prompt_state", value: { state: "waiting" } },
			} },
		];
		value.page.finalCursor = value.page.rows[1].cursor;
		const { agentId, interactionSessionId } = value.draftIdentity;
		const agent = agentFixture({ id: agentId, name: "ada", displayName: "Ada", interactionProfile: {
			schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId,
		} });
		const previous = useStore.getState();
		const show = (since?: number) => act(() => useStore.setState({
			agents: [agent],
			structuredAgentRuntimeTiers: { local: { [agentId]: {
				agentId, interactionSessionId, timelineEpoch: "timeline-1", turnCompletedSequence: "0",
				activity: "working", lifecycle: "running", attention: "none", compactingSinceUnixMs: since,
			} } },
		}));
		try {
			const now = Date.now();
			show(now);
			render(<AgentChatSurface session={value} />);
			const status = () => screen.getByText(t("common.compactingConversation")).parentElement?.textContent;
			expect(status()).toBe(t("common.compactingConversation"));
			const caption = t("team.notDelivered.compacting", { agent: "Ada" });
			expect(screen.getAllByText(caption)).toHaveLength(2);
			expect(screen.getByText("Run the tests").closest("article")?.nextElementSibling?.textContent).toBe(caption);
			expect(screen.queryByText(t("agents.chat.queuedInput"))).toBeNull();
			expect(screen.queryByText(t("agents.chat.queuedHint"))).toBeNull();
			show(now - 31 * 60_000);
			expect(status()).toBe(`${t("common.compactingConversation")} · ${compactDuration([[31, "minute"]])}`);
			show();
			expect(screen.getByText(t("agents.chat.queuedInput"))).toBeTruthy();
			expect(screen.getByText(t("agents.chat.queuedHint"))).toBeTruthy();
		} finally {
			act(() => useStore.setState({ agents: previous.agents, structuredAgentRuntimeTiers: previous.structuredAgentRuntimeTiers }));
		}
	});

	it("renders provider Markdown while keeping raw HTML inert", () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		const message = value.page.rows[0]?.item.body;
		if (message?.type !== "message") throw new Error("expected a message");
		message.markdown =
			"# Safe result\n\nUse `rg`.\n\n<script>alert('no')</script>";

		const view = render(<AgentChatSurface session={value} />);
		expect(
			screen.getByRole("heading", { level: 1, name: "Safe result" }),
		).toBeTruthy();
		expect(screen.getByText("rg").tagName).toBe("CODE");
		expect(view.container.querySelector("script")).toBeNull();
		expect(screen.queryByText("<script>alert('no')</script>")).toBeNull();
	});

	it("identifies automatic goal input and lets the reader inspect its objective", () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		value.page.rows[0].item.body = {
			type: "goal_continuation",
			objective: "Finish the report",
			goalRevision: 2,
		};
		const view = render(<AgentChatSurface session={value} />);
		const label = screen.getByText(t("agents.chat.goal.continuing"));
		fireEvent.click(label);
		expect(label.closest("details")?.open).toBe(true);
		expect(screen.getByText("Finish the report")).toBeTruthy();
		expect(view.container.querySelector("article")).toBeNull();
	});

	it("shows confirmed question answers in the transcript without exposing sensitive values", () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		value.page.rows[0].item.body = {
			type: "pending_answer",
			idempotencyKey: "answer-1",
			request: {
				interactionSessionId: "interaction-1",
				runtime: value.page.binding.runtime,
				request: {
					requestId: "question-1",
					clientMessageId: "message-1",
					turnId: null,
					kind: "question",
					createdAtMs: 1,
					payload: {
						input: {
							questions: [
								{ id: "stack", question: "Which database?", options: [] },
								{
									id: "token",
									question: "Access token?",
									options: [],
									isSecret: true,
								},
							],
						},
					},
				},
			},
			answer: { answers: { stack: "Use SQLite", token: "private-answer" } },
		};
		const view = render(<AgentChatSurface session={value} />);
		expect(screen.getByText("Which database?")).toBeTruthy();
		expect(screen.getByText("Use SQLite")).toBeTruthy();
		expect(view.container.textContent).not.toContain("private-answer");
		expect(
			screen.getByText(t("agents.chat.answer.sensitiveHidden")),
		).toBeTruthy();
	});

	it("shows which connector the person reconnected or declined to", () => {
		const answered = (decision: "allow" | "deny") => {
			const value = session();
			if (!value.page) throw new Error("expected a timeline page");
			value.page.rows[0].item.body = {
				type: "pending_answer",
				idempotencyKey: "answer-1",
				request: {
					interactionSessionId: "interaction-1",
					runtime: value.page.binding.runtime,
					request: {
						requestId: "reconnect-1",
						clientMessageId: "message-1",
						turnId: null,
						kind: "question",
						createdAtMs: 1,
						payload: {
							reconnect: {
								connector: "GitHub",
								url: "https://chatgpt.com/apps/github/connector_1",
							},
						},
					},
				},
				answer: { decision },
			};
			return render(<AgentChatSurface session={value} />).container.textContent;
		};
		expect(answered("allow")).toContain(
			t("agents.chat.answer.reconnected", { connector: "GitHub" }),
		);
		cleanup();
		const declined = answered("deny");
		expect(declined).toContain(t("agents.chat.answer.declined"));
		expect(declined).toContain(
			t("agents.chat.reconnect.title", { connector: "GitHub" }),
		);
	});

	it("defers hidden rows and reveals committed and live updates together", () => {
		const visibility = vi.spyOn(document, "visibilityState", "get");
		const show = (state: DocumentVisibilityState) => {
			visibility.mockReturnValue(state);
			act(() => {
				document.dispatchEvent(new Event("visibilitychange"));
			});
		};
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		const message = value.page.rows[0]?.item.body;
		if (message?.type !== "message") throw new Error("expected a message");
		message.markdown = "Found the caller";
		const listeners = new Set<() => void>();
		let text = reasoning("Reading");
		const liveText: AgentChatSessionView["liveText"] = {
			subscribe(listener) {
				listeners.add(listener);
				return () => listeners.delete(listener);
			},
			read: () => text,
		};
		const initial = { ...value.page, rows: [] };
		const view = render(
			<AgentChatSurface session={{ ...value, page: initial, liveText }} />,
		);
		const log = screen.getByRole("log");
		expect(screen.getByText("Reading")).toBeTruthy();
		show("hidden");
		expect(listeners.size).toBe(0);
		text = reasoning("Checking the result");
		view.rerender(<AgentChatSurface session={{ ...value, liveText }} />);
		expect(screen.getByText("Reading")).toBeTruthy();
		expect(screen.queryByText("Found the caller")).toBeNull();
		show("visible");
		expect(screen.getByRole("log")).toBe(log);
		expect(screen.getByText("Found the caller")).toBeTruthy();
		expect(screen.getByText("Checking the result")).toBeTruthy();
		act(() => {
			text = reasoning("Finishing");
			for (const update of listeners) update();
		});
		expect(screen.getByText("Finishing")).toBeTruthy();
	});

	it("measures the list once its new rows are in place, never the rows before them", async () => {
		const value = session();
		const draw = (text: string) => (
			<AgentChatSurface
				session={{
					...value,
					liveText: heldLiveText(reasoning(text)),
				}}
			/>
		);
		const view = render(draw("I read"));
		const measured: boolean[] = [];
		vi.spyOn(Element.prototype, "scrollHeight", "get").mockImplementation(
			function (this: Element) {
				measured.push(Boolean(this.textContent?.includes("I read the caller")));
				return 10_000;
			},
		);
		view.rerender(draw("I read the caller"));
		expect(measured.length).toBeGreaterThan(0);
		expect(measured).not.toContain(false);

		// The same measure offers the way back to a reader who is not there.
		expect(
			screen.queryByRole("button", { name: t("agents.chat.scrollToLatest") }),
		).not.toBeNull();
	});

	it("shows a held wake before its first page arrives, including on a backend that has only a session ID", () => {
		const value = session();
		value.page = undefined;
		value.phase = "connecting";
		const openHolder = vi.fn();
		const draw = (conversationHolder?: { agentId: string; name: string }) => (
			<AgentChatSurface session={value} runtimeRepair={{
				...presentAgentRuntimeRepair({
					operationId: "wake-1", routeAuthority: testDureBackendRouteAuthority("local", "generation-1"),
					conversationHolderSessionId: "session-held", conversationHolder,
				}, { steps: [], resuming: false }),
				run: vi.fn(),
				openHolder,
			}} />
		);
		const { rerender } = render(draw());
		expect(screen.getByText(t("agents.chat.runtimeRepair.heldWakeUnnamed"))).toBeTruthy();
		expect(screen.queryByText(/session-held/)).toBeNull();
		value.phase = "error";
		value.error = "History unavailable";
		rerender(draw({ agentId: "agent-2", name: "Writer" }));
		expect(screen.getByRole("alert").textContent).toContain(value.error);
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		expect(value.retryConnection).toHaveBeenCalledOnce();
		fireEvent.click(screen.getByRole("button", { name: t("work.recoveryRisk.openAgent", { name: "Writer" }) }));
		expect(openHolder).toHaveBeenCalledExactlyOnceWith("agent-2");
	});

	it("keeps the old Chat's unsent queue and draft for copy or discard after continuing elsewhere", async () => {
		const value = session();
		const full = `Check the release notes. ${"More detail. ".repeat(80)}`;
		value.queuedMessages = [{ clientMessageId: "queued-1", sequence: 1, preview: "Check the release notes." }];
		value.readQueuedMessage = vi.fn(async () => full);
		useStore.getState().updateChatDraft(value.draftIdentity, () => ({ text: "Review the draft", attachments: [] }));
		render(<AgentChatSurface session={value} runtimeRepair={{
			...presentAgentRuntimeRepair({
				operationId: "stop-1", routeAuthority: testDureBackendRouteAuthority("local", "generation-1"),
				continuedIn: { agentId: "agent-2", name: "Writer" },
			}, { steps: [], resuming: false }),
			run: vi.fn(), openHolder: vi.fn(), removeSource: vi.fn(),
		}} />);
		expect(screen.getByText(t("terminal.recovery.continuesBody", { name: "Writer" }))).toBeTruthy();
		expect(screen.getByText(t("agents.chat.unsent"))).toBeTruthy();
		expect(screen.queryByText(t("agents.chat.queuedUntilRunning"))).toBeNull();
		expect(screen.queryByRole("textbox")).toBeNull();
		const queue = within(screen.getByText("Check the release notes.").parentElement!);
		const draft = within(screen.getByText("Review the draft").parentElement!);
		fireEvent.click(queue.getByRole("button", { name: t("common.copy") }));
		await waitFor(() => expect(mocks.copyTextToClipboard).toHaveBeenCalledWith(full));
		expect(value.dequeueMessage).not.toHaveBeenCalled();
		fireEvent.click(draft.getByRole("button", { name: t("common.copy") }));
		expect(mocks.copyTextToClipboard).toHaveBeenCalledWith("Review the draft");
		fireEvent.click(draft.getByRole("button", { name: t("agents.chat.discardDraft") }));
		expect(screen.queryByText("Review the draft")).toBeNull();
		fireEvent.click(queue.getByRole("button", { name: t("agents.chat.queuedRemove") }));
		expect(value.dequeueMessage).toHaveBeenCalledExactlyOnceWith("queued-1");
		expect(value.send).not.toHaveBeenCalled();
		expect(value.resumeProvider).not.toHaveBeenCalled();
	});

	it("keeps Connecting while waiting for the first page", () => {
		const value = session();
		value.page = undefined;
		value.phase = "connecting";
		value.backendWait = "waiting";
		render(<AgentChatSurface session={value} />);
		expect(screen.getByRole("status").textContent).toContain(t("agents.chat.connecting"));
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("announces transcript additions and initial connection states", () => {
		const value = session();
		const view = render(<AgentChatSurface session={value} />);
		const transcript = screen.getByRole("log", {
			name: t("agents.chat.transcript"),
		});
		expect(transcript.getAttribute("aria-relevant")).toBe("additions");

		value.page = undefined;
		value.phase = "connecting";
		view.rerender(<AgentChatSurface session={value} />);
		expect(screen.getByRole("status").textContent).toContain(
			t("agents.chat.connecting"),
		);

		value.phase = "error";
		value.error = "backend unavailable";
		view.rerender(<AgentChatSurface session={value} />);
		expect(screen.getByRole("alert").textContent).toContain(
			"backend unavailable",
		);
	});

	it("shows Updating your data for local chats across startup retries and reconnects once done", () => {
		try {
			const value = session();
			value.page = undefined;
			value.phase = "connecting";
			const view = render(<AgentChatSurface session={value} />);
			expect(screen.getByRole("status").textContent).toContain(
				t("agents.chat.connecting"),
			);

			act(() =>
				usePreviousBackendStore.setState({
					shown: previousBackendFixture(null, null, false, true),
				}),
			);
			expect(screen.getByRole("status").textContent).toContain(
				t("common.backend.updatingData"),
			);

			// Across the CLI's 15-second readiness retry, a transient startup error
			// keeps showing "Updating your data" instead of flashing an alert.
			value.phase = "error";
			value.error = "this computer's Dure backend has not started yet";
			view.rerender(<AgentChatSurface session={value} />);
			expect(screen.getByRole("status").textContent).toContain(
				t("common.backend.updatingData"),
			);
			expect(screen.queryByRole("alert")).toBeNull();

			// Once the upgrade finishes, the chat automatically retries connecting.
			act(() =>
				usePreviousBackendStore.setState({ shown: NO_PREVIOUS_BACKEND }),
			);
			expect(value.retryConnection).toHaveBeenCalledTimes(1);

			// Remote chats are unaffected by this computer's local store upgrade.
			const baseRemote = session();
			const remote: AgentChatSessionView = {
				...baseRemote,
				draftIdentity: {
					...baseRemote.draftIdentity,
					backendProfileId: "ssh-prod",
				},
				page: undefined,
				phase: "connecting",
			};
			act(() =>
				usePreviousBackendStore.setState({
					shown: previousBackendFixture(null, null, false, true),
				}),
			);
			view.rerender(<AgentChatSurface session={remote} />);
			expect(screen.getByRole("status").textContent).toContain(
				t("agents.chat.connecting"),
			);
		} finally {
			act(() =>
				usePreviousBackendStore.setState({ shown: NO_PREVIOUS_BACKEND }),
			);
		}
	});

	it("connects while this computer's backend starts, and shows a failure only once the start failed (#4418)", () => {
		const start = (start: "starting" | "failed" | "up") =>
			act(() => usePreviousBackendStore.setState({ shown: { ...NO_PREVIOUS_BACKEND, start } }));
		try {
			const value: AgentChatSessionView = { ...session(), page: undefined, phase: "error", error: "not started yet" };
			start("starting");
			const view = render(<AgentChatSurface session={value} />);
			expect(screen.getByRole("status").textContent).toBe(t("agents.chat.connecting"));
			expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
			start("failed");
			expect(screen.getByRole("alert").textContent).toContain(t("agents.chat.backendNotStarted"));
			expect(screen.getByRole("button", { name: t("common.retry") })).toBeTruthy();
			expect(value.retryConnection).not.toHaveBeenCalled();
			start("up");
			expect(value.retryConnection).toHaveBeenCalledTimes(1);

			// A server's chat says what the server does.
			start("starting");
			const remote = { ...value, draftIdentity: { ...value.draftIdentity, backendProfileId: "ssh-prod" } };
			view.rerender(<AgentChatSurface session={remote} />);
			expect(screen.getByRole("alert").textContent).toContain("not started yet");
		} finally {
			act(() => usePreviousBackendStore.setState({ shown: NO_PREVIOUS_BACKEND }));
		}
	});

	it("keeps canonical row anchors when an older lifecycle row regroups a tool", async () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		value.page.rows[0]!.cursor.sequence = 2;
		value.page.rows[0]!.item.itemId = "item-2";
		value.page.rows[0]!.item.turnId = "turn-1";
		value.page.rows[0]!.item.clientMessageId = "message-1";
		value.page.rows[0]!.item.body = {
			type: "tool",
			toolCallId: "tool-1",
			name: "Read",
			state: "running",
			input: { path: "README.md" },
			output: null,
		};
		value.page.finalCursor.sequence = 2;
		value.page.hasMore = true;
		value.loadOlder = vi.fn(() => {
			value.loadingOlder = true;
			return new Promise<void>(() => {});
		});
		const view = render(<AgentChatSurface session={value} />);
		const log = screen.getByRole("log", {
			name: t("agents.chat.transcript"),
		});
		const scroller = log.firstElementChild as HTMLElement;

		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.chat.loadEarlierHistory"),
			}),
		);
		expect(value.loadOlder).toHaveBeenCalledTimes(1);
		value.page = {
			...value.page,
			rows: [
				{
					cursor: { epoch: "timeline-1", sequence: 1 },
					item: {
						itemId: "item-1",
						turnId: "turn-1",
						clientMessageId: "message-1",
						providerMessageId: null,
						body: {
							type: "lifecycle",
							state: "turn_started",
							detail: null,
						},
						createdAtMs: 0,
					},
				},
				...value.page.rows,
				{
					cursor: { epoch: "timeline-1", sequence: 3 },
					item: {
						itemId: "item-3",
						turnId: "turn-1",
						clientMessageId: "message-1",
						providerMessageId: "provider-message-tool-1",
						body: {
							type: "tool",
							toolCallId: "tool-1",
							name: "Read",
							state: "completed",
							input: null,
							output: "contents",
						},
						createdAtMs: 3,
					},
				},
			],
			finalCursor: { epoch: "timeline-1", sequence: 3 },
			hasMore: false,
		};
		view.rerender(<AgentChatSurface session={value} />);

		const regrouped = [
			...scroller.querySelectorAll<HTMLElement>(
				"[data-agent-chat-row-anchors]",
			),
		].find((candidate) =>
			candidate.dataset.agentChatRowAnchors
				?.split(" ")
				.includes("timeline-1:2"),
		);
		expect(regrouped?.dataset.agentChatRowAnchors?.split(" ")).toEqual(
			expect.arrayContaining(["timeline-1:2", "timeline-1:3"]),
		);
		// Real layout/scroll anchoring is exercised by agent-chat-virtualization.mjs.
	});

	describe("history older than the seeded window", () => {
		/** A Chat timeline seeded from the newest part of a provider
		 * conversation, behind a boundary placed at transcript offset 900. */
		function seeded() {
			const value = session();
			if (!value.page) throw new Error("expected a timeline page");
			value.page.binding.providerConversationRef = "conversation-1";
			value.page.rows = [
				{
					cursor: { epoch: "timeline-1", sequence: 1 },
					item: {
						itemId: "history-boundary",
						turnId: null,
						clientMessageId: null,
						providerMessageId: null,
						body: {
							type: "history_boundary",
							reason: "provider_conversation_compacted",
							requestedAfterProviderSequence: 0,
							droppedThroughProviderSequence: 900,
						},
						createdAtMs: 1,
					},
				},
				...value.page.rows.map((row) => ({
					...row,
					cursor: { ...row.cursor, sequence: 2 },
				})),
			];
			return value;
		}

		const loadEarlier = () =>
			screen.getByRole("button", {
				name: t("agents.chat.loadEarlierHistory"),
			});

		it("pages it in through the session's own backend", async () => {
			const value = seeded();
			value.readProviderHistory = vi.fn(async () => ({
				schemaVersion: 1 as const,
				provider: "claude",
				conversationId: "conversation-1",
				historyComplete: true,
				finalResponse: null,
				entries: [
					{ role: "user" as const, text: "Before the move" },
					{ role: "agent" as const, text: "Answered in the terminal" },
				],
			}));
			render(<AgentChatSurface session={value} />);
			expect(screen.queryByText(t("agents.chat.historyBoundary"))).toBeNull();

			fireEvent.click(loadEarlier());

			await screen.findByText("Answered in the terminal");
			expect(value.readProviderHistory).toHaveBeenCalledWith(900, 0);
			expect(screen.getByText("Before the move")).toBeTruthy();
			expect(screen.getByText("Hello from Claude")).toBeTruthy();
			expect(
				screen.queryByRole("button", {
					name: t("agents.chat.loadEarlierHistory"),
				}),
			).toBeNull();
		});

		it("keeps the boundary when the backend cannot read it", async () => {
			const value = seeded();
			render(<AgentChatSurface session={value} />);

			fireEvent.click(loadEarlier());

			await screen.findByText(t("agents.chat.historyBoundary"));
			expect(value.readProviderHistory).toHaveBeenCalledTimes(1);
			expect(
				screen.queryByRole("button", {
					name: t("agents.chat.loadEarlierHistory"),
				}),
			).toBeNull();
		});
	});

	describe("history a continued timeline skips", () => {
		/** The first Chat session's answer, the gap placed between where its
		 * records end (400) and where the newest window starts (900) in the
		 * transcript, then the window. */
		function continued() {
			const value = session();
			if (!value.page) throw new Error("expected a timeline page");
			const held = value.page.rows[0];
			if (!held) throw new Error("expected a held row");
			value.page.binding.providerConversationRef = "conversation-1";
			value.page.rows = [
				held,
				{
					cursor: { epoch: "timeline-1", sequence: 2 },
					item: {
						itemId: "history-gap",
						turnId: null,
						clientMessageId: null,
						providerMessageId: null,
						body: {
							type: "history_boundary",
							reason: "provider_transcript_gap",
							requestedAfterProviderSequence: 400,
							droppedThroughProviderSequence: 900,
						},
						createdAtMs: 1,
					},
				},
				{
					cursor: { epoch: "timeline-1", sequence: 3 },
					item: {
						itemId: "item-newest",
						turnId: null,
						clientMessageId: null,
						providerMessageId: "provider-message-9",
						body: {
							type: "message",
							role: "assistant",
							markdown: "Newest answer",
						},
						createdAtMs: 3,
					},
				},
			];
			value.page.finalCursor = { epoch: "timeline-1", sequence: 3 };
			return value;
		}

		it("pages the skipped turns into the gap, between the rows around it", async () => {
			const value = continued();
			value.readProviderHistory = vi.fn(async () => ({
				schemaVersion: 1 as const,
				provider: "claude",
				conversationId: "conversation-1",
				historyComplete: true,
				finalResponse: null,
				entries: [
					{ role: "user" as const, text: "Asked in the terminal" },
					{ role: "agent" as const, text: "Answered in the terminal" },
				],
			}));
			render(<AgentChatSurface session={value} />);
			expect(screen.queryByText(t("agents.chat.historyBoundary"))).toBeNull();

			fireEvent.click(
				screen.getByRole("button", {
					name: t("agents.chat.loadEarlierHistory"),
				}),
			);

			const between = await screen.findByText("Answered in the terminal");
			expect(value.readProviderHistory).toHaveBeenCalledWith(900, 400);
			const before = screen.getByText("Hello from Claude");
			const after = screen.getByText("Newest answer");
			expect(
				before.compareDocumentPosition(between) &
					Node.DOCUMENT_POSITION_FOLLOWING,
			).toBeTruthy();
			expect(
				between.compareDocumentPosition(after) &
					Node.DOCUMENT_POSITION_FOLLOWING,
			).toBeTruthy();
			expect(
				screen.queryByRole("button", {
					name: t("agents.chat.loadEarlierHistory"),
				}),
			).toBeNull();
		});

		it("keeps the gap's notice when the backend cannot read it", async () => {
			const value = continued();
			render(<AgentChatSurface session={value} />);

			fireEvent.click(
				screen.getByRole("button", {
					name: t("agents.chat.loadEarlierHistory"),
				}),
			);

			await screen.findByText(t("agents.chat.historyBoundary"));
			expect(value.readProviderHistory).toHaveBeenCalledTimes(1);
			expect(
				screen.queryByRole("button", {
					name: t("agents.chat.loadEarlierHistory"),
				}),
			).toBeNull();
		});
	});

	it("keeps a tail-following reader pinned when an older read fails", async () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		value.page.hasMore = true;
		value.loadOlder = vi.fn(async () => {
			throw new Error("history unavailable");
		});
		render(<AgentChatSurface session={value} />);

		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.chat.loadEarlierHistory"),
			}),
		);
		await waitFor(() => expect(value.loadOlder).toHaveBeenCalledTimes(1));

		expect(
			screen.queryByRole("button", { name: t("agents.chat.scrollToLatest") }),
		).toBeNull();
	});

	it("projects a completed turn into one copyable status footer", () => {
		mocks.copyTextToClipboard.mockClear();
		const response = `## Done\n\nFirst answer.\n\n${Array.from(
			{ length: 2000 },
			(_, index) => `- Item ${index}`,
		).join("\n")}`;
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		value.page.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "turn-start-1",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_started", detail: null },
					createdAtMs: 1_000,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 2 },
				item: {
					itemId: "user-1",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "message", role: "user", markdown: "Inspect it" },
					createdAtMs: 1_000,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 3 },
				item: {
					itemId: "assistant-1",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-message-1",
					body: {
						type: "message",
						role: "assistant",
						markdown: response,
					},
					createdAtMs: 2_000,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 4 },
				item: {
					itemId: "assistant-2",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-message-2",
					body: {
						type: "message",
						role: "assistant",
						markdown: "Second answer.",
					},
					createdAtMs: 3_000,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 5 },
				item: {
					itemId: "turn-completed-1",
					turnId: null,
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_completed", detail: null },
					createdAtMs: 4_000,
				},
			},
		];

		const view = render(<AgentChatSurface session={value} />);
		expect(
			screen.queryByText(t("agents.chat.lifecycle.turn_started")),
		).toBeNull();
		const footer = view.container.querySelector("[data-agent-turn-footer]");
		expect(footer).toBeTruthy();
		expect(view.container.querySelectorAll("li").length).toBeLessThan(100);
		expect(screen.queryByText("Item 1999")).toBeNull();
		// A completed turn stays quiet — no per-turn status announcement.
		expect(
			screen.queryByText(t("agents.chat.lifecycle.turn_completed")),
		).toBeNull();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.chat.copyResponse") }),
		);
		expect(mocks.copyTextToClipboard).toHaveBeenCalledWith(
			`${response}\n\nSecond answer.`,
		);

		const terminal = value.page.rows[value.page.rows.length - 1];
		if (terminal?.item.body.type !== "lifecycle") {
			throw new Error("expected the terminal lifecycle row");
		}
		value.page = {
			...value.page,
			rows: [
				...value.page.rows.slice(0, -1),
				{
					...terminal,
					item: {
						...terminal.item,
						body: { type: "lifecycle", state: "turn_failed", detail: null },
					},
				},
			],
		};
		view.rerender(<AgentChatSurface session={value} />);
		expect(
			screen.getByText(t("agents.chat.lifecycle.turn_failed")),
		).toBeTruthy();
	});

	it("keeps provider evidence out of the conversation transcript", () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		value.page.rows.push({
			cursor: { epoch: "timeline-1", sequence: 2 },
			item: {
				itemId: "evidence-1",
				turnId: null,
				clientMessageId: null,
				providerMessageId: null,
				body: {
					type: "provider_evidence",
					namespace: "claude",
					kind: "provider_event",
					value: { type: "command_lifecycle", subtype: null },
				},
				createdAtMs: 2,
			},
		});

		const view = render(<AgentChatSurface session={value} />);
		expect(screen.getByText("Hello from Claude")).toBeTruthy();
		expect(view.container.querySelector("details")).toBeNull();
		expect(screen.queryByText(/command_lifecycle/)).toBeNull();

		value.page = {
			...value.page,
			rows: value.page.rows.filter(
				(row) => row.item.body.type === "provider_evidence",
			),
		};
		view.rerender(<AgentChatSurface session={value} />);
		expect(screen.getByText(t("agents.chat.empty"))).toBeTruthy();
	});

	it("keeps the empty hint below hooks that don't run, until somebody speaks", () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		const said = value.page.rows;
		const hooks = {
			cursor: { epoch: "timeline-1", sequence: 1 },
			item: {
				itemId: "hooks",
				turnId: null,
				clientMessageId: null,
				providerMessageId: null,
				body: {
					type: "provider_evidence" as const,
					namespace: "provider.codex",
					kind: "hooks_skipped",
					value: {
						count: 1,
						hooks: [{ event: "Stop", source: "project", reason: "new" }],
					},
				},
				createdAtMs: 1,
			},
		};
		value.page = { ...value.page, rows: [hooks] };
		const view = render(<AgentChatSurface session={value} />);
		expect(screen.getByText(t("agents.chat.skippedHooks.one"))).toBeTruthy();
		expect(screen.getByText(t("agents.chat.empty"))).toBeTruthy();

		value.page = { ...value.page, rows: [hooks, ...said] };
		view.rerender(<AgentChatSurface session={value} />);
		expect(screen.getByText(t("agents.chat.skippedHooks.one"))).toBeTruthy();
		expect(screen.queryByText(t("agents.chat.empty"))).toBeNull();
	});

	it("shows the empty hint when the timeline contains only hidden lifecycle rows", () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		const visibleRows = value.page.rows;
		value.page.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "session-ready",
					turnId: null,
					clientMessageId: null,
					providerMessageId: null,
					body: { type: "lifecycle", state: "session_ready", detail: null },
					createdAtMs: 1,
				},
			},
		];

		const view = render(<AgentChatSurface session={value} />);
		expect(screen.getByText(t("agents.chat.empty"))).toBeTruthy();

		value.page = {
			...value.page,
			rows: visibleRows,
		};
		view.rerender(<AgentChatSurface session={value} />);
		expect(screen.queryByText(t("agents.chat.empty"))).toBeNull();
		expect(screen.getByText("Hello from Claude")).toBeTruthy();
	});

	it("preserves an opened tool card while its snapshot completes", async () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		value.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
		const turnStart: AgentTimelineRowV1 = {
			cursor: { epoch: "timeline-1", sequence: 1 },
			item: {
				itemId: "turn-start",
				turnId: "turn-1",
				clientMessageId: "message-1",
				providerMessageId: null,
				body: { type: "lifecycle", state: "turn_started", detail: null },
				createdAtMs: 1,
			},
		};
		const running: AgentTimelineRowV1 = {
			cursor: { epoch: "timeline-1", sequence: 2 },
			item: {
				itemId: "tool-running",
				turnId: null,
				clientMessageId: null,
				providerMessageId: "provider-tool-1",
				body: {
					type: "tool",
					toolCallId: "tool-call-1",
					name: "Read",
					state: "running",
					input: { file_path: "README.md" },
					output: null,
				},
				createdAtMs: 2,
			},
		};
		value.page.rows = [turnStart, running];

		const view = render(<AgentChatSurface session={value} />);
		// Running state is carried by the shimmer treatment, not a status label.
		expect(view.container.querySelector(".chat-shimmer")).toBeTruthy();
		fireEvent.click(view.container.querySelector("summary")!);
		const details = (await screen.findByText("Read")).closest("details");
		if (!details) throw new Error("expected tool details");
		fireEvent.click(details.querySelector("summary")!);
		await waitFor(() => expect(details.open).toBe(true));

		const completed: AgentTimelineRowV1 = {
			cursor: { epoch: "timeline-1", sequence: 3 },
			item: {
				...running.item,
				itemId: "tool-completed",
				body: {
					type: "tool",
					toolCallId: "tool-call-1",
					name: "Read",
					state: "completed",
					input: null,
					output: "contents",
				},
				createdAtMs: 3,
			},
		};
		value.page = {
			...value.page,
			rows: [turnStart, running, completed],
			finalCursor: { epoch: "timeline-1", sequence: 3 },
		};
		view.rerender(<AgentChatSurface session={value} />);

		expect(view.container.querySelector("details .chat-shimmer")).toBeNull();
		expect(view.container.querySelectorAll(".chat-shimmer")).toHaveLength(1);
		const updated = screen.getByText("Read").closest("details");
		expect(updated).toBe(details);
		expect(updated?.open).toBe(true);
		expect(view.container.textContent).toContain("README.md");

		value.page = {
			...value.page,
			rows: [turnStart, completed],
			finalCursor: { epoch: "timeline-1", sequence: 4 },
		};
		view.rerender(<AgentChatSurface session={value} />);
		expect(view.container.textContent).not.toContain("README.md");
		expect(view.container.querySelector("details details")).toBe(details);
	});

	it("summarizes a tool call as verb plus argument with JSON behind it", async () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		value.page.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "tool-1",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-tool-1",
					body: {
						type: "tool",
						toolCallId: "tool-call-1",
						name: "Bash",
						state: "completed",
						input: { command: "pnpm gate:scope", description: "Classify" },
						output: null,
					},
					createdAtMs: 1,
				},
			},
		];
		const view = render(<AgentChatSurface session={value} />);
		fireEvent.click(view.container.querySelector("summary")!);
		expect(await screen.findByText("Bash")).toBeTruthy();
		expect(screen.getByText("pnpm gate:scope")).toBeTruthy();
		const details = screen.getByText("Bash").closest("details");
		expect(details?.open).toBe(false);
		expect(screen.queryByText(t("agents.chat.toolState.completed"))).toBeNull();
	});

	it("collapses a settled burst of tool calls into one aggregated line", () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		const tool = (
			itemId: string,
			sequence: number,
			name: string,
			state: "completed" | "failed",
		): AgentTimelineRowV1 => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId,
				turnId: null,
				clientMessageId: null,
				providerMessageId: `provider-${itemId}`,
				body: {
					type: "tool",
					toolCallId: itemId,
					name,
					state,
					input: null,
					output: null,
				},
				createdAtMs: sequence,
			},
		});
		value.page.rows = [
			tool("tool-1", 1, "Read", "completed"),
			tool("tool-2", 2, "Read", "completed"),
			tool("tool-3", 3, "Bash", "completed"),
		];
		const view = render(<AgentChatSurface session={value} />);
		expect(
			screen.getByText(
				`${t("agents.chat.workReadMany", { count: 2 })} · ${t(
					"agents.chat.workRunOne",
				)}`,
			),
		).toBeTruthy();
		const burst = view.container.querySelector("details");
		expect(burst?.open).toBe(false);

		value.page = {
			...value.page,
			rows: [...value.page.rows, tool("tool-4", 4, "Grep", "failed")],
		};
		view.rerender(<AgentChatSurface session={value} />);
		expect(screen.getByText(t("agents.chat.workFailedOne"))).toBeTruthy();
	});

	it("renders a recognized plan as a checklist and opaque plans as JSON when expanded", async () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		const planRow = (itemId: string, planValue: unknown) => ({
			cursor: { epoch: "timeline-1", sequence: itemId === "plan-1" ? 1 : 2 },
			item: {
				itemId,
				turnId: null,
				clientMessageId: null,
				providerMessageId: null,
				body: { type: "plan" as const, value: planValue },
				createdAtMs: 1,
			},
		});
		value.page.rows = [
			planRow("plan-1", {
				explanation: "Fix the pane",
				steps: [
					{ step: "Reproduce", status: "completed" },
					{ step: "Restyle", status: "in_progress" },
				],
			}),
			planRow("plan-2", { opaque: true }),
		];
		const view = render(<AgentChatSurface session={value} />);
		expect(screen.getByText("Reproduce")).toBeTruthy();
		expect(screen.getByText("Restyle")).toBeTruthy();
		expect(screen.getByText("Fix the pane")).toBeTruthy();
		expect(view.container.textContent).not.toContain('"steps"');
		expect(view.container.textContent).not.toContain('"opaque"');
		fireEvent.click(view.container.querySelector("details summary")!);
		await screen.findByText(/"opaque": true/);
	});

	it("scales the pane typography from the shared settings", () => {
		const value = session();
		const view = render(
			<AgentChatSurface
				session={value}
				typography={{ fontSize: 16, lineHeight: 1.4 }}
			/>,
		);
		const root = view.container.firstElementChild as HTMLElement;
		expect(root.style.fontSize).toBe("16px");
		expect(root.style.lineHeight).toBe("1.4");
		// Provider markdown must inherit inline — `.prose-terminal` pins its own
		// unlayered 14px/1.7 that beats any utility class.
		const prose = view.container.querySelector(
			".prose-terminal",
		) as HTMLElement;
		expect(prose.style.fontSize).toBe("inherit");
		expect(prose.style.lineHeight).toBe("inherit");
		const bare = render(<AgentChatSurface session={session()} />);
		expect(
			(bare.container.firstElementChild as HTMLElement).style.fontSize,
		).toBe("");
	});

	it.each([
		["ended_while_backend_was_down", "backendDown"],
		["chat_move_failed:agent_runtime_transition_conflict", "moveFailed"],
		["chat_move_interrupted", "moveInterrupted"],
		["sdk_stream_failed:result_without_turn", "streamFailed"],
		["sdk_stream_failed:initialize_cwd_mismatch", "streamFailed"],
		["process_exit_invalid", "invalidExit"],
		["relay_transport_error", "relayError"],
		["future_reason:some_detail", "unknown"],
	])("explains %s in the exit notice and divider", (reason, copy) => {
		const value = session();
		value.page!.rows[0].item.body = {
			type: "lifecycle",
			state: "session_exited",
			detail: JSON.stringify({ reason }),
		};
		render(<AgentChatSurface session={value} />);
		const sentence = t(`agents.chat.sessionExit.${copy}`);
		const divider = screen.getByText(
			t("agents.chat.lifecycle.session_exited"),
		).parentElement!;
		expect(within(divider).getByText(sentence).title).toBe(reason);
		expect(divider.textContent).not.toContain(reason);
		const notice = screen
			.getByRole("button", { name: t("agents.chat.resumeSession") })
			.closest("[data-slot=alert]")!;
		expect(notice.textContent).toContain(sentence);
		expect(notice.querySelector("[data-selectable] code")?.textContent).toBe(reason);
	});

	it.each([
		[true, undefined, "check", "startNew"],
		[true, true, "followed", "check"],
		[false, undefined, "startNew", "check"],
	] as const)("says calmly that contact with a cloud turn was lost, resumable %s, followed %s", (resumable, followed, next, other) => {
		const value = session();
		const page = value.page!;
		page.binding.providerId = "codex";
		const cause = "Dure restarted while the turn was running.";
		const states = [
			["turn_started", null],
			[
				"session_exited",
				JSON.stringify({
					kind: "codex_cloud_contact_lost",
					reason: "The whole reason in English",
					cause,
					resumable,
					followed,
				}),
			],
			["session_ready", null],
		] as const;
		page.rows = states.map(([state, detail], index) => ({
			cursor: { epoch: "timeline-1", sequence: index + 1 },
			item: {
				...page.rows[0].item,
				itemId: state,
				turnId: "turn-1",
				clientMessageId: "prompt-1",
				body: { type: "lifecycle", state, detail },
			},
		}));
		page.activeTurn = null;
		page.finalCursor = page.rows[2].cursor;
		const { container } = render(<AgentChatSurface session={value} />);
		const text = container.textContent;
		expect(text).toContain(t("agents.chat.cloudContactLost.said"));
		expect(screen.getByText(cause)).toBeTruthy();
		expect(text).toContain(t(`agents.chat.cloudContactLost.${next}`));
		expect(text).not.toContain(t(`agents.chat.cloudContactLost.${other}`));
		expect(text).not.toContain("The whole reason in English");
		expect(text).not.toContain(t("agents.chat.lifecycle.session_exited"));
		expect(text).not.toContain(t("agents.chat.lifecycle.turn_interrupted"));
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it.each([
		["Dure restarted while the turn was running.", "restarted", "작업 중에 Dure가 다시 시작되었습니다."],
		["Codex CLI ended with exit status: 1.", undefined, "Codex CLI ended with exit status: 1."],
		["A cause of a newer Dure.", "later", "A cause of a newer Dure."],
	])("says a cause of Dure's own in the person's language: %s", async (cause, code, shown) => {
		await ensureLangLoaded("ko");
		const before = currentLang();
		onTestFinished(() => setLang(before));
		setLang("ko");
		const value = session();
		const page = value.page!;
		page.binding.providerId = "codex";
		page.rows = [{ ...page.rows[0], item: { ...page.rows[0].item, body: {
			type: "lifecycle", state: "session_exited",
			detail: JSON.stringify({ kind: "codex_cloud_contact_lost", reason: "Lost", cause, cause_code: code, resumable: true }),
		} } }];
		page.activeTurn = null;
		render(<AgentChatSurface session={value} />);
		expect(screen.getByText(shown)).toBeTruthy();
	});

	it("quiets expected lifecycle rows and humanizes exit payloads", () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		const lifecycle = (
			itemId: string,
			sequence: number,
			state: string,
			detail: string | null,
		): AgentTimelineRowV1 => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId,
				turnId: null,
				clientMessageId: null,
				providerMessageId: null,
				body: { type: "lifecycle", state, detail } as Extract<
					AgentTimelineRowV1["item"]["body"],
					{ type: "lifecycle" }
				>,
				createdAtMs: sequence,
			},
		});
		value.page.rows = [
			lifecycle("ready-1", 1, "session_ready", null),
			lifecycle("exit-1", 2, "session_exited", '{"code":0,"signal":null}'),
		];
		const view = render(<AgentChatSurface session={value} />);
		expect(
			screen.queryByText(t("agents.chat.lifecycle.session_ready")),
		).toBeNull();
		// A clean exit adds no explanation to the notice and no divider.
		const ended = t("sessions.recovery.ended");
		expect(screen.getByText(ended).textContent).toBe(ended);
		expect(
			screen.queryByText(t("agents.chat.lifecycle.session_exited")),
		).toBeNull();
		expect(view.container.textContent).not.toContain('"code"');

		value.page = {
			...value.page,
			rows: [
				lifecycle("exit-2", 3, "session_exited", '{"code":1,"signal":null}'),
			],
		};
		view.rerender(<AgentChatSurface session={value} />);
		const exitRow = screen.getByText(
			t("agents.chat.lifecycle.session_exited"),
		).parentElement!;
		expect(within(exitRow).getByText("exit 1")).toBeTruthy();
	});

	it("shows a live streaming indicator only while a turn is active", () => {
		const value = session();
		const view = render(<AgentChatSurface session={value} />);
		expect(screen.queryByText(t("agents.chat.streaming"))).toBeNull();
		value.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
		view.rerender(<AgentChatSurface session={value} />);
		const streaming = screen.getByText(t("agents.chat.streaming"));
		expect(streaming).toBeTruthy();
		expect(view.container.querySelectorAll(".chat-shimmer")).toHaveLength(1);
	});

	describe("live shimmer ownership", () => {
		const runningTool = (
			itemId: string,
			sequence: number,
			name: string,
			turnId = "turn-1",
			clientMessageId = "message-1",
			toolCallId = itemId,
		): AgentTimelineRowV1 => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId,
				turnId,
				clientMessageId,
				providerMessageId: `provider-${itemId}`,
				body: {
					type: "tool",
					toolCallId,
					name,
					state: "running",
					input: null,
					output: null,
				},
				createdAtMs: sequence,
			},
		});
		const lifecycle = (
			itemId: string,
			sequence: number,
			state: "turn_started" | "turn_completed",
			turnId = "turn-1",
			clientMessageId = "message-1",
		): AgentTimelineRowV1 => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId,
				turnId,
				clientMessageId,
				providerMessageId: null,
				body: { type: "lifecycle", state, detail: null },
				createdAtMs: sequence,
			},
		});
		const reasoning = (
			itemId: string,
			sequence: number,
			turnId = "turn-1",
			clientMessageId = "message-1",
		): AgentTimelineRowV1 => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId,
				turnId,
				clientMessageId,
				providerMessageId: null,
				body: { type: "reasoning", text: itemId },
				createdAtMs: sequence,
			},
		});
		it("renders one live shimmer for an active tool burst", () => {
			const value = session();
			if (!value.page) throw new Error("expected a timeline page");
			value.activeTurn = {
				turnId: "turn-1",
				clientMessageId: "message-1",
			};
			value.page.rows = [
				lifecycle("turn-start", 1, "turn_started"),
				runningTool("tool-1", 2, "Read"),
				runningTool("tool-2", 3, "Bash"),
			];

			const view = render(<AgentChatSurface session={value} />);
			const shimmers = view.container.querySelectorAll(".chat-shimmer");
			expect(shimmers).toHaveLength(1);
			expect(shimmers[0]?.closest("details")).toBe(
				view.container.querySelector("details"),
			);
		});

		it("selects only the newest running burst in the active turn", () => {
			const value = session();
			if (!value.page) throw new Error("expected a timeline page");
			value.activeTurn = {
				turnId: "turn-1",
				clientMessageId: "message-1",
			};
			value.page.rows = [
				lifecycle("turn-start", 1, "turn_started"),
				runningTool("tool-old", 2, "OlderTool"),
				reasoning("reasoning", 3),
				runningTool("tool-new", 4, "NewestTool"),
			];

			const view = render(<AgentChatSurface session={value} />);
			const shimmers = view.container.querySelectorAll(".chat-shimmer");
			expect(shimmers).toHaveLength(1);
			expect(shimmers[0]?.textContent).toBe("NewestTool");
		});

		it("draws the light on the same words, capital letter included", () => {
			const value = session();
			if (!value.page) throw new Error("expected a timeline page");
			value.activeTurn = {
				turnId: "turn-1",
				clientMessageId: "message-1",
			};
			value.page.rows = [
				lifecycle("turn-start", 1, "turn_started"),
				runningTool("tool-1", 2, "lookUpTicket"),
			];

			const view = render(<AgentChatSurface session={value} />);
			const line = view.container.querySelector(".chat-shimmer");
			expect(line?.textContent).toBe("LookUpTicket");
			expect(
				line?.querySelector("[data-text]")?.getAttribute("data-text"),
			).toBe("LookUpTicket");
		});

		it("leaves a terminal turn's stale running snapshot static", () => {
			const value = session();
			if (!value.page) throw new Error("expected a timeline page");
			value.page.rows = [
				lifecycle("turn-start", 1, "turn_started"),
				runningTool("tool-stale", 2, "StaleTool"),
				lifecycle("turn-completed", 3, "turn_completed"),
			];

			const view = render(<AgentChatSurface session={value} />);
			expect(view.container.textContent).toContain("StaleTool");
			expect(view.container.querySelectorAll(".chat-shimmer")).toHaveLength(0);
		});

		it("ignores an older stale turn when the authoritative turn has no tool", () => {
			const value = session();
			if (!value.page) throw new Error("expected a timeline page");
			value.activeTurn = {
				turnId: "turn-2",
				clientMessageId: "message-2",
			};
			value.page.rows = [
				lifecycle("turn-1-start", 1, "turn_started"),
				runningTool("tool-stale", 2, "StaleTool"),
				lifecycle("turn-2-start", 3, "turn_started", "turn-2", "message-2"),
				reasoning("turn-2-reasoning", 4, "turn-2", "message-2"),
			];

			const view = render(<AgentChatSurface session={value} />);
			const shimmers = view.container.querySelectorAll(".chat-shimmer");
			expect(shimmers).toHaveLength(1);
			expect(shimmers[0]?.textContent).toBe(t("agents.chat.streaming"));
		});

		it("fences a reused tool identity to the authoritative turn", () => {
			const value = session();
			if (!value.page) throw new Error("expected a timeline page");
			value.activeTurn = {
				turnId: "turn-2",
				clientMessageId: "message-2",
			};
			value.page.rows = [
				lifecycle("turn-1-start", 1, "turn_started"),
				runningTool(
					"tool-old",
					2,
					"OlderTool",
					"turn-1",
					"message-1",
					"shared-call",
				),
				lifecycle("turn-2-start", 3, "turn_started", "turn-2", "message-2"),
				runningTool(
					"tool-new",
					4,
					"NewestTool",
					"turn-2",
					"message-2",
					"shared-call",
				),
			];

			const view = render(<AgentChatSurface session={value} />);
			const shimmers = view.container.querySelectorAll(".chat-shimmer");
			expect(shimmers).toHaveLength(1);
			expect(shimmers[0]?.textContent).toBe("NewestTool");
		});

		it("preserves the full turn identity when turn and tool IDs are reused", () => {
			const value = session();
			if (!value.page) throw new Error("expected a timeline page");
			value.activeTurn = {
				turnId: "shared-turn",
				clientMessageId: "message-2",
			};
			value.page.rows = [
				lifecycle(
					"turn-1-start",
					1,
					"turn_started",
					"shared-turn",
					"message-1",
				),
				runningTool(
					"tool-old",
					2,
					"OlderTool",
					"shared-turn",
					"message-1",
					"shared-call",
				),
				lifecycle(
					"turn-2-start",
					3,
					"turn_started",
					"shared-turn",
					"message-2",
				),
				runningTool(
					"tool-new",
					4,
					"NewestTool",
					"shared-turn",
					"message-2",
					"shared-call",
				),
			];

			const view = render(<AgentChatSurface session={value} />);
			const shimmers = view.container.querySelectorAll(".chat-shimmer");
			expect(shimmers).toHaveLength(1);
			expect(shimmers[0]?.textContent).toBe("NewestTool");
		});

		it("shows reconnect status without presenting it as a runtime switch", () => {
			const value = session();
			if (!value.page) throw new Error("expected a timeline page");
			value.activeTurn = {
				turnId: "turn-1",
				clientMessageId: "message-1",
			};
			value.reconnecting = true;
			value.page.rows = [
				lifecycle("turn-start", 1, "turn_started"),
				runningTool("tool-running", 2, "RunningTool"),
			];

			const view = render(
				<AgentChatSurface session={value} replacing={false} />,
			);
			expect(view.container.querySelectorAll(".chat-shimmer")).toHaveLength(0);
			expect(screen.getByText(t("agents.chat.reconnecting"))).toBeTruthy();
		});

		it("gives an intentional runtime switch the sole composer shimmer", () => {
			const value = session();
			if (!value.page) throw new Error("expected a timeline page");
			value.activeTurn = {
				turnId: "turn-1",
				clientMessageId: "message-1",
			};
			value.page.rows = [
				lifecycle("turn-start", 1, "turn_started"),
				runningTool("tool-running", 2, "RunningTool"),
			];

			const view = render(
				<AgentChatSurface session={value} replacing />,
			);
			const shimmers = view.container.querySelectorAll(".chat-shimmer");
			expect(shimmers).toHaveLength(1);
			expect(shimmers[0]?.closest("form")).toBeTruthy();
			expect(shimmers[0]?.textContent).toBe(t("agents.chat.switching"));
		});
	});

	it("does not reserialize an unchanged tool snapshot for live text", async () => {
		const value = session();
		if (!value.page) throw new Error("expected a timeline page");
		const input = { file_path: "README.md" };
		value.page.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "tool-running",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-tool-1",
					body: {
						type: "tool",
						toolCallId: "tool-call-1",
						name: "Read",
						state: "running",
						input,
						output: null,
					},
					createdAtMs: 1,
				},
			},
		];
		const stringify = vi.spyOn(JSON, "stringify");
		const view = render(<AgentChatSurface session={value} />);
		expect(
			stringify.mock.calls.filter(([entry]) => entry === input),
		).toHaveLength(0);
		fireEvent.click(view.container.querySelector("summary")!);
		const tool = (await screen.findByText("Read")).closest("details")!;
		fireEvent.click(tool.querySelector("summary")!);
		await screen.findByText(/"file_path"/);
		expect(
			stringify.mock.calls.filter(([entry]) => entry === input),
		).toHaveLength(1);

		const liveText = heldLiveText([
			{
				streamId: "assistant-live",
				itemId: "assistant-live-item",
				kind: "assistant",
				text: "working",
				turnId: null,
				clientMessageId: null,
				providerMessageId: "provider-message-1",
				updatedAtMs: 2,
			},
		]);
		view.rerender(<AgentChatSurface session={{ ...value, liveText }} />);
		expect(
			stringify.mock.calls.filter(([entry]) => entry === input),
		).toHaveLength(1);
	});

	it("submits with Enter and keeps Shift+Enter for a newline", () => {
		const value = session();
		render(<AgentChatSurface session={value} />);
		const composer = screen.getByRole("textbox");
		fireEvent.change(composer, { target: { value: "hello" } });
		fireEvent.keyDown(composer, { key: "Enter", shiftKey: true });
		expect(value.send).not.toHaveBeenCalled();
		fireEvent.keyDown(composer, { key: "Enter" });
		expect(value.send).toHaveBeenCalledWith("hello", expect.any(Function));
	});

	it("does not infer an expired sign-in from a provider failure", () => {
		const value = session();
		value.page = undefined;
		value.phase = "error";
		value.error = "agent_conversation_provider_failed";
		// Recovery handlers exist; only an explicit provider-reported reason
		// may ever surface them.
		render(
			<AgentChatSurface
				session={value}
				recovery={{
					switchAccount: { targetName: "other", run: vi.fn() },
					manageAccounts: vi.fn(),
					signIn: { label: "Sign in", run: vi.fn() },
				}}
			/>,
		);
		expect(screen.getByText("agent_conversation_provider_failed")).toBeTruthy();
		expect(screen.getAllByRole("button")).toHaveLength(1);
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		expect(value.retryConnection).toHaveBeenCalledTimes(1);
	});

	it("keeps durable history visible and offers explicit runtime recovery", () => {
		const value = session();
		value.error = "backend unavailable";
		render(<AgentChatSurface session={value} />);
		expect(screen.getByText("backend unavailable")).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		expect(value.retryConnection).toHaveBeenCalledTimes(1);
	});

	it("reports the first authoritative snapshot as pane-ready once", () => {
		const value = session();
		const onReady = vi.fn();
		const view = render(<AgentChatSurface session={value} onReady={onReady} />);
		expect(onReady).toHaveBeenCalledTimes(1);
		view.rerender(<AgentChatSurface session={value} onReady={onReady} />);
		expect(onReady).toHaveBeenCalledTimes(1);
	});
});

beforeEach(() => useStore.setState({ chatDrafts: {} }));
