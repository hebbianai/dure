// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	parseSessionUnfinished,
	type SessionUnfinished,
	UNFINISHED_COPY_KEYS,
} from "@/lib/work/unfinishedCopy";
import { recentKey } from "@/lib/team/recentConversations";
import { hubSessionOrigin } from "./allSessions";
import { createChatOnlyScreens } from "./chatOnlyScreen";
import { t } from "./i18n";
import { ipc } from "./ipc";
import { en } from "./locales/en";
import { ko } from "./locales/ko";
import { personalCommands } from "./personalCommands";
import { createRequestPresses, NEW_CARD_HOLD_MS } from "./requestPress";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";
import { talkAskCard } from "./talkAsk";
import { createUnfinishedChoices } from "./unfinishedChoices";
import {
	presentationAllowsUnfinished,
	renderUnfinishedCard,
	unfinishedRowParts,
} from "./unfinishedNotice";
import { projectWork } from "./workList";
import { renderWorkList } from "./workListView";

const invokeMock = vi.fn();
vi.mock("./invokeCommand", () => ({
	invoke: (...args: unknown[]) => invokeMock(...args),
}));

function sampleEntry(
	overrides: Partial<SessionUnfinished> = {},
): SessionUnfinished {
	return {
		episode: "rest:term:ep1:1",
		trigger: "stopped",
		worktree: {
			uncommittedFiles: 4,
			unpushedCommits: 1,
			branch: "agent/auth-refresh",
		},
		lastSentence: "Ran out of turns before committing.",
		observedAtMs: 1_700_000_000_000,
		dismissable: true,
		...overrides,
	};
}

function setLanguage(language: "en" | "ko"): void {
	saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
}

beforeEach(() => {
	localStorage.clear();
	invokeMock.mockReset();
	setLanguage("en");
});

afterEach(() => {
	vi.useRealTimers();
	localStorage.clear();
});

describe("mobile unfinished-agent copy & catalog parity (#4859)", () => {
	it("defines every shared unfinished copy key in both en and ko phone locales", () => {
		for (const key of UNFINISHED_COPY_KEYS) {
			expect(en[key], `missing en key: ${key}`).toBeTruthy();
			expect(ko[key], `missing ko key: ${key}`).toBeTruthy();
		}
	});

	it("parses valid wire payloads and drops unknown triggers or zero-count worktrees", () => {
		expect(
			parseSessionUnfinished({
				episode: "ep-1",
				trigger: "future_trigger",
				observedAtMs: 1_700_000_000_000,
			}),
		).toBeUndefined();
		expect(
			parseSessionUnfinished({
				episode: "ep-1",
				trigger: "ended",
				observedAtMs: 0,
			}),
		).toBeUndefined();

		const parsed = parseSessionUnfinished({
			episode: "ep-2",
			trigger: "ended",
			worktree: { uncommittedFiles: 0, unpushedCommits: 0 },
			cause: "no_completed_turn",
			observedAtMs: 1_700_000_000_000,
			extraFutureField: true,
		});
		expect(parsed).toEqual({
			episode: "ep-2",
			trigger: "ended",
			cause: "no_completed_turn",
			observedAtMs: 1_700_000_000_000,
		});
	});

	it("breaks branch names only after `/` in English and keeps Korean particles attached", () => {
		setLanguage("en");
		const enParts = unfinishedRowParts(
			sampleEntry({
				trigger: "ended",
				worktree: {
					uncommittedFiles: 0,
					unpushedCommits: 1,
					branch: "agent/auth-refresh",
				},
			}),
		);
		expect(enParts.map((p) => p.text).join("")).toBe(
			"Ended without a result · 1 commit not pushed on agent/auth-refresh",
		);
		expect(enParts.filter((p) => p.whole).map((p) => p.text)).toEqual([
			"agent/",
			"auth-refresh",
		]);

		setLanguage("ko");
		const koParts = unfinishedRowParts(
			sampleEntry({
				trigger: "stopped",
				worktree: {
					uncommittedFiles: 0,
					unpushedCommits: 2,
					branch: "agent/auth-refresh",
				},
			}),
		);
		expect(koParts.map((p) => p.text).join("")).toBe(
			"결과 없이 멈춤 · agent/auth-refresh에 푸시되지 않은 커밋 2개",
		);
		expect(koParts.filter((p) => p.whole).map((p) => p.text)).toEqual([
			"agent/",
			"auth-refresh에",
		]);
	});

	it("respects quiet-state precedence over unfinished notices", () => {
		expect(
			presentationAllowsUnfinished({ reachable: true, displayState: "exited" }),
		).toBe(true);
		expect(
			presentationAllowsUnfinished({ reachable: true, displayState: "waiting" }),
		).toBe(true);
		expect(
			presentationAllowsUnfinished({ reachable: false, displayState: "exited" }),
		).toBe(false);
		expect(
			presentationAllowsUnfinished({ reachable: true, displayState: "working" }),
		).toBe(false);
		expect(
			presentationAllowsUnfinished({ reachable: true, displayState: "error" }),
		).toBe(false);
		expect(
			presentationAllowsUnfinished({
				reachable: true,
				displayState: "waiting",
				hasNeed: true,
			}),
		).toBe(false);
		expect(
			presentationAllowsUnfinished({
				reachable: true,
				displayState: "waiting",
				continuesAtMs: 1_700_000_050_000,
			}),
		).toBe(false);
	});

	it("renders quiet bar with headline, slash-wrapped branch, quote, and action buttons", () => {
		vi.useFakeTimers();
		const onDismiss = vi.fn();
		const onGoOn = vi.fn();
		const presses = createRequestPresses();
		const card = renderUnfinishedCard({
			entry: sampleEntry(),
			requestKey: "hub-1:agent-1:ep1",
			presses,
			onDismiss,
			onGoOn,
		});
		expect(card.classList.contains("talk-ask--offer")).toBe(true);
		expect(card.classList.contains("talk-ask--unfinished")).toBe(true);
		expect(card.querySelector('[role="status"]')?.textContent).toContain(
			"Stopped without a result · 4 changed files not committed · 1 commit not pushed on agent/auth-refresh",
		);
		expect(
			[...card.querySelectorAll(".text-whole")].map((el) => el.textContent),
		).toEqual(["agent/", "auth-refresh"]);
		expect(card.querySelector(".talk-ask__unfinished-quote")?.textContent).toBe(
			"“Ran out of turns before committing.”",
		);
		const buttons = [...card.querySelectorAll("button")].map(
			(b) => b.textContent,
		);
		expect(buttons).toEqual([t("work.unfinished.itsFine"), t("work.unfinished.goOn")]);

		// Surfaces dismiss error inline while keeping buttons retryable once the new-card hold ends.
		const errored = renderUnfinishedCard({
			entry: sampleEntry({ dismissable: true }),
			requestKey: "hub-1:agent-1:ep1",
			presses,
			dismissState: "unavailable",
			onDismiss,
			onGoOn,
		});
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		expect(errored.querySelector('[role="alert"]')?.textContent).toBe(
			t("work.unfinished.dismissFailed"),
		);
		expect(
			[...errored.querySelectorAll("button")].every((b) => !b.disabled),
		).toBe(true);

		// Omits It's fine when dismissable is false and omits Go on when handler absent.
		const readOnly = renderUnfinishedCard({
			entry: sampleEntry({ dismissable: false }),
			requestKey: "hub-1:agent-1:ep2",
			presses,
		});
		expect(readOnly.querySelectorAll("button").length).toBe(0);

		// While Go on is sending, both buttons are disabled; once Go on is sent,
		// only Go on stays disabled while It's fine remains clickable (#4859).
		const sendingCard = renderUnfinishedCard({
			entry: sampleEntry(),
			requestKey: "hub-1:agent-1:ep1",
			presses,
			goOnState: "sending",
			onDismiss,
			onGoOn,
		});
		expect([...sendingCard.querySelectorAll("button")].map((b) => b.disabled)).toEqual([
			true,
			true,
		]);

		const sentCard = renderUnfinishedCard({
			entry: sampleEntry(),
			requestKey: "hub-1:agent-1:ep1",
			presses,
			goOnState: "sent",
			onDismiss,
			onGoOn,
		});
		const [fineAfterGoOn, goOnAfterSent] = [...sentCard.querySelectorAll("button")];
		expect(fineAfterGoOn?.disabled).toBe(false);
		expect(goOnAfterSent?.disabled).toBe(true);
		fineAfterGoOn?.click();
		expect(onDismiss).toHaveBeenCalledTimes(1);
	});

	it("renders Work row with work-row--unfinished and slash-only branch wrapping, respecting quiet precedence", () => {
		const now = 1_700_000_000_000;
		const hub = {
			hubId: "hub-1",
			hubLabel: "Studio",
			reachable: true,
			sessions: [
				{
					session_id: "sess-1",
					session_name: "auth-refactor",
					workspace_id: "ws-1",
					session_class: "managed",
					lifecycle: "exited",
					provider_id: "claude",
					runner_principal: "me",
					runner_instance: "r1",
					channel_epoch: "e1",
					host_instance_id: "h1",
					terminal_epoch: "t1",
					capabilities: [],
					box_id: "this-laptop",
					box_label: "Studio",
					ready: false,
					last_conversation: true,
					presentation: {
						agentId: "agent-1",
						displayState: "exited" as const,
						projectName: "dure",
						unfinished: sampleEntry(),
					},
				},
			],
		};
		const census = {
			census: [],
			hubs: [hub],
			layout: { placements: {}, desktop_order: [] },
			said: [
				{
					id: "hub-1",
					label: "Studio",
					reachable: true,
					readAtMs: now,
					rows: [
						{
							conversation: "dm-1",
							kind: "dm" as const,
							with: [
								{
									kind: "agent" as const,
									agentId: "agent-1",
									principal: "p-1",
									name: "auth-refactor",
								},
							],
							newest: {
								seq: 1,
								author: "p-1",
								atMs: now - 10_000,
								text: "Old summary text",
								files: 0,
							},
							unread: 0,
							asking: 0,
							lastReadSeq: 1,
						},
					],
				},
			],
		};
		const { list } = projectWork(census, { now });
		const dom = document.createElement("div");
		dom.append(
			...renderWorkList(
				{ list, now, approvalAnswers: {} },
				{ open: vi.fn(), openTalk: vi.fn() },
			),
		);
		const row = dom.querySelector(".work-row--unfinished");
		expect(row).toBeTruthy();
		expect(row?.querySelector(".work-row__words")?.textContent).toBe(
			"Stopped without a result · 4 changed files not committed · 1 commit not pushed on agent/auth-refresh",
		);
		expect(
			[...(row?.querySelectorAll(".text-whole") ?? [])].map((el) => el.textContent),
		).toEqual(["agent/", "auth-refresh"]);

		// Unanswered person DM that the agent already received (`messagesReceived: true`,
		// `messageWaits: false`) still shows the unfinished summary instead of "Not running".
		const unansweredCensus = {
			...census,
			said: [
				{
					...census.said[0],
					rows: [
						{
							...census.said[0].rows[0],
							newest: {
								seq: 2,
								author: "prn-me",
								atMs: now - 5_000,
								text: "Please finish this",
								files: 0,
							},
							lastReadSeq: 2,
							messagesReceived: true as const,
						},
					],
				},
			],
		};
		const unansweredDom = document.createElement("div");
		unansweredDom.append(
			...renderWorkList(
				{ list: projectWork(unansweredCensus, { now }).list, now, approvalAnswers: {} },
				{ open: vi.fn(), openTalk: vi.fn() },
			),
		);
		expect(
			unansweredDom.querySelector(".work-row--unfinished .work-row__words")?.textContent,
		).toBe(
			"Stopped without a result · 4 changed files not committed · 1 commit not pushed on agent/auth-refresh",
		);

		// A message waiting to be delivered (`messagesReceived` absent) still preempts unfinished.
		const waitingMsgCensus = {
			...census,
			said: [
				{
					...census.said[0],
					rows: [
						{
							...census.said[0].rows[0],
							newest: {
								seq: 2,
								author: "prn-me",
								atMs: now - 5_000,
								text: "Please finish this",
								files: 0,
							},
							lastReadSeq: 2,
						},
					],
				},
			],
		};
		const waitingMsgDom = document.createElement("div");
		waitingMsgDom.append(
			...renderWorkList(
				{ list: projectWork(waitingMsgCensus, { now }).list, now, approvalAnswers: {} },
				{ open: vi.fn(), openTalk: vi.fn() },
			),
		);
		expect(waitingMsgDom.querySelector(".work-row--unfinished")).toBeNull();

		// Unread message takes precedence over unfinished on the row.
		const unreadCensus = {
			...census,
			said: [
				{
					...census.said[0],
					rows: [{ ...census.said[0].rows[0], unread: 1 }],
				},
			],
		};
		const unreadDom = document.createElement("div");
		unreadDom.append(
			...renderWorkList(
				{ list: projectWork(unreadCensus, { now }).list, now, approvalAnswers: {} },
				{ open: vi.fn(), openTalk: vi.fn() },
			),
		);
		expect(unreadDom.querySelector(".work-row--unfinished")).toBeNull();
		expect(unreadDom.querySelector(".work-row__words")?.textContent).toBe(
			"Old summary text",
		);
	});

	it("wires Talk unfinished bar Go on (with resume before post on ended agents), retry IDs, and It's fine", async () => {
		vi.useFakeTimers();
		const now = 1_700_000_000_000;
		const makeListing = (patch: Record<string, unknown> = {}) => ({
			census: [],
			hubs: [
				{
					hubId: "hub-1",
					hubLabel: "Studio",
					reachable: true,
					sessions: [
						{
							session_id: "sess-1",
							session_name: "auth-refactor",
							workspace_id: "ws-1",
							session_class: "managed",
							lifecycle: "exited",
							provider_id: "claude",
							runner_principal: "me",
							runner_instance: "r1",
							channel_epoch: "e1",
							host_instance_id: "h1",
							terminal_epoch: "t1",
							capabilities: [],
							box_id: "this-laptop",
							box_label: "Studio",
							ready: false,
							last_conversation: true,
							resume_session: true,
							presentation: {
								agentId: "agent-1",
								displayState: "exited" as const,
								projectName: "dure",
								unfinished: sampleEntry({ trigger: "ended" }),
							},
							...patch,
						},
					],
				},
			],
			layout: { placements: {}, desktop_order: [] },
			said: [
				{
					id: "hub-1",
					label: "Studio",
					reachable: true,
					readAtMs: now,
					rows: [
						{
							conversation: "dm-1",
							kind: "dm" as const,
							with: [
								{
									kind: "agent" as const,
									agentId: "agent-1",
									principal: "p-1",
									name: "auth-refactor",
								},
							],
							newest: {
								seq: 1,
								author: "p-1",
								atMs: now - 10_000,
								text: "Earlier note",
								files: 0,
							},
							unread: 0,
							asking: 0,
							lastReadSeq: 1,
						},
					],
				},
			],
		});

		const readAgain = vi.fn();
		const dismiss = vi.fn(async () => ({ outcome: "dismissed" as const }));
		const choices = createUnfinishedChoices({ changed: vi.fn(), readAgain, dismiss });
		const post = vi
			.fn<
				(
					body: string,
					clientId: string,
				) => Promise<{ readonly why: string; readonly unsure: boolean } | undefined>
			>()
			.mockResolvedValueOnce({ why: "Refused", unsure: false })
			.mockResolvedValueOnce(undefined);
		const notifyProblem = vi.fn();
		// First press: definite resume failure -> mints new resumeId on retry.
		// Second press: resume succeeds, post definitely fails -> keeps resumeId, mints new postId.
		// Third press: both succeed.
		invokeMock
			.mockResolvedValueOnce({ outcome: "failed" })
			.mockResolvedValueOnce({ outcome: "resumed", session_id: "sess-2" })
			.mockResolvedValueOnce({ outcome: "already_resumed", session_id: "sess-2" });

		const talk = { key: recentKey("hub-1", "dm-1") };
		const renderCard = () =>
			talkAskCard(
				{
					listing: () => makeListing(),
					answers: () => ({}),
					open: vi.fn(),
					answer: vi.fn(),
					unfinishedChoices: () => choices,
					refreshHubs: async () => {},
					notifyProblem,
				},
				talk,
				post,
			);

		const pressGoOn = async () => {
			const card = renderCard();
			expect(card).toBeTruthy();
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			const btn = [...(card?.querySelectorAll("button") ?? [])].find(
				(b) => b.textContent === t("work.unfinished.goOn"),
			)!;
			btn.click();
			await vi.runAllTimersAsync();
		};

		await pressGoOn();
		expect(post).not.toHaveBeenCalled();

		await pressGoOn();
		expect(notifyProblem).toHaveBeenCalledWith("Refused");

		await pressGoOn();
		expect(invokeMock).toHaveBeenCalledWith(
			"hub_resume_session",
			expect.objectContaining({ id: "hub-1" }),
		);
		const resumeIds = invokeMock.mock.calls.map(
			(call) => (call[1] as { input: { action_id: string } }).input.action_id,
		);
		expect(resumeIds).toHaveLength(3);
		expect(resumeIds[1]).not.toBe(resumeIds[0]);
		expect(resumeIds[2]).toBe(resumeIds[1]);
		expect(post).toHaveBeenCalledTimes(2);
		expect(post.mock.calls[0]?.[0]).toBe(t("agents.chat.recovery.goOnMessage"));
		expect(post.mock.calls[1]?.[1]).not.toBe(post.mock.calls[0]?.[1]);

		// Stopped/exited without resume_session omits Go on while keeping It's fine.
		const noResumeCard = talkAskCard(
			{
				listing: () =>
					makeListing({
						resume_session: false,
						presentation: {
							agentId: "agent-1",
							displayState: "exited" as const,
							projectName: "dure",
							unfinished: sampleEntry({ episode: "rest:term:ep2:1" }),
						},
					}),
				answers: () => ({}),
				open: vi.fn(),
				answer: vi.fn(),
				unfinishedChoices: () => choices,
			},
			talk,
			post,
		);
		expect(
			[...(noResumeCard?.querySelectorAll("button") ?? [])].map((b) => b.textContent),
		).toEqual([t("work.unfinished.itsFine")]);

		// Pressing It's fine calls dismiss.
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		noResumeCard?.querySelector("button")?.click();
		await vi.runAllTimersAsync();
		expect(dismiss).toHaveBeenCalledWith("hub-1", "agent-1", "rest:term:ep2:1");
	});

	it("wires Chat-owned agent unfinished bar: relaunching/queued succeed, It's fine stays usable after Go on, and failures after leaving do not mark sent", async () => {
		vi.useFakeTimers();
		const timelineRead = vi.spyOn(ipc, "hubAgentChatTimeline").mockResolvedValue({
			outcome: "timeline",
			timeline: {
				provider_id: "claude",
				items: [{ kind: "message", sequence: 1, role: "agent", text: "Stopped early." }],
				older: null,
				history_complete: true,
				latest: 1,
				turn: null,
				latest_failure: null,
				live_text: null,
				pending: [],
				queued: [],
			},
		});
		const chatAction = vi.spyOn(ipc, "hubAgentChatAction");
		try {
			const makeSession = (episode: string) => ({
				session_id: "chat-agent-1",
				session_name: "login-flake",
				workspace_id: "ws-1",
				session_class: "chat_owned",
				agent_chat: true,
				lifecycle: "ready",
				provider_id: "claude",
				runner_principal: "me",
				runner_instance: "r1",
				channel_epoch: "e1",
				host_instance_id: "h1",
				terminal_epoch: "t1",
				capabilities: [],
				box_id: "this-laptop",
				box_label: "Studio",
				ready: true,
				presentation: {
					agentId: "chat-agent-1",
					displayState: "waiting" as const,
					projectName: "dure",
					unfinished: sampleEntry({ episode, trigger: "rested" }),
				},
			});

			// 1) Relaunching delivery counts as sent with NO error alert, and It's fine still dismisses afterward.
			let session = makeSession("rest:chat:ep1");
			const listing = () => ({
				census: [],
				hubs: [{ hubId: "hub-1", hubLabel: "Studio", reachable: true, personal: true as const, sessions: [session] }],
				layout: { placements: {}, desktop_order: [] },
				said: [],
			});
			let screens!: ReturnType<typeof createChatOnlyScreens>;
			const dismiss = vi.fn(async () => ({ outcome: "dismissed" as const }));
			const choices = createUnfinishedChoices({
				changed: () => screens.listed(),
				readAgain: vi.fn(),
				dismiss,
			});
			screens = createChatOnlyScreens({
				copyText: async () => true,
				openLink: vi.fn(),
				holdBack: vi.fn(() => () => {}),
				agent: () => ({}),
				talking: vi.fn(),
				approvalGate: vi.fn(),
				asks: {
					listing,
					answers: () => ({}),
					open: vi.fn(),
					answer: vi.fn(),
					unfinishedChoices: () => choices,
				},
			});

			const source = hubSessionOrigin({
				kind: "hub",
				hubId: "hub-1",
				hubLabel: "Studio",
				reachable: true,
				session,
			});
			const page = screens.render({ source, session }, vi.fn());
			document.body.append(page);
			screens.sync({ source, session }, true);
			await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);

			chatAction.mockResolvedValueOnce({ state: "done", delivery: "relaunching" });
			const goOnBtn = [...page.querySelectorAll<HTMLButtonElement>(".talk-ask--unfinished button")].find(
				(b) => b.textContent === t("work.unfinished.goOn"),
			)!;
			goOnBtn.click();
			await vi.advanceTimersByTimeAsync(10);

			const key1 = JSON.stringify(["hub-1", "chat-agent-1", "rest:chat:ep1"]);
			expect(choices.goOnState(key1)).toBe("sent");
			expect(page.querySelector(".talk-ask--unfinished [role='alert']")).toBeNull();
			expect(chatAction).toHaveBeenCalledWith(
				"hub-1",
				{ boxId: "this-laptop", agentId: "chat-agent-1" },
				expect.objectContaining({
					kind: "send",
					text: t("agents.chat.recovery.goOnMessage"),
				}),
			);

			// It's fine stays clickable after Go on is sent and hides the bar on dismiss.
			const fineBtn = [...page.querySelectorAll<HTMLButtonElement>(".talk-ask--unfinished button")].find(
				(b) => b.textContent === t("work.unfinished.itsFine"),
			)!;
			expect(fineBtn.disabled).toBe(false);
			fineBtn.click();
			await vi.advanceTimersByTimeAsync(10);
			expect(dismiss).toHaveBeenCalledWith("hub-1", "chat-agent-1", "rest:chat:ep1");
			expect(page.querySelector(".talk-ask--unfinished")).toBeNull();

			// 2) Leaving the Chat screen while Go on is in flight and the send fails
			// records failure (never "sent"), and retrying after a rejected send mints a fresh actionId.
			screens.sync(undefined);
			page.remove();

			session = makeSession("rest:chat:ep2");
			const source2 = hubSessionOrigin({
				kind: "hub",
				hubId: "hub-1",
				hubLabel: "Studio",
				reachable: true,
				session,
			});
			const page2 = screens.render({ source: source2, session }, vi.fn());
			document.body.append(page2);
			screens.sync({ source: source2, session }, true);
			await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);

			let rejectSend!: (answer: { state: "refused"; code: "rejected"; detail: string }) => void;
			chatAction.mockImplementationOnce(
				() => new Promise((resolve) => { rejectSend = resolve; }),
			);
			const goOn2 = [...page2.querySelectorAll<HTMLButtonElement>(".talk-ask--unfinished button")].find(
				(b) => b.textContent === t("work.unfinished.goOn"),
			)!;
			goOn2.click();
			// Person navigates away while the send is still in flight.
			screens.sync(undefined);
			page2.remove();
			rejectSend({ state: "refused", code: "rejected", detail: "session busy" });
			await vi.advanceTimersByTimeAsync(10);

			const key2 = JSON.stringify(["hub-1", "chat-agent-1", "rest:chat:ep2"]);
			expect(choices.goOnState(key2)).toEqual({
				failed: t("agentChat.refused.rejected", { detail: "session busy" }),
			});

			// Re-opening shows the inline error and retries with a NEW actionId (and queued delivery succeeds).
			const page2Again = screens.render({ source: source2, session }, vi.fn());
			document.body.append(page2Again);
			screens.sync({ source: source2, session }, true);
			await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);
			expect(page2Again.querySelector(".talk-ask--unfinished [role='alert']")?.textContent).toBe(
				t("agentChat.refused.rejected", { detail: "session busy" }),
			);

			chatAction.mockResolvedValueOnce({ state: "done", delivery: "queued" });
			const retryBtn = [...page2Again.querySelectorAll<HTMLButtonElement>(".talk-ask--unfinished button")].find(
				(b) => b.textContent === t("work.unfinished.goOn"),
			)!;
			retryBtn.click();
			await vi.advanceTimersByTimeAsync(10);

			const firstFailedActionId = (chatAction.mock.calls[1]?.[2] as { actionId?: string } | undefined)?.actionId;
			const retryActionId = (chatAction.mock.calls[2]?.[2] as { actionId?: string } | undefined)?.actionId;
			expect(firstFailedActionId).toBeTruthy();
			expect(retryActionId).toBeTruthy();
			expect(retryActionId).not.toBe(firstFailedActionId);
			expect(choices.goOnState(key2)).toBe("sent");
			expect(page2Again.querySelector(".talk-ask--unfinished [role='alert']")).toBeNull();

			screens.dispose();
			page2Again.remove();
		} finally {
			timelineRead.mockRestore();
			chatAction.mockRestore();
		}
	});

	it("wires Ended conversation unfinished bar: Go on, It's fine, and resume-succeeded with refused message", async () => {
		vi.useFakeTimers();
		const transcriptRead = vi.spyOn(ipc, "hubConversationTranscript").mockResolvedValue({
			outcome: "transcript",
			provider: "claude",
			conversation_id: "conv-1",
			entries: [
				{ role: "user", text: "Fix the token refresh." },
				{ role: "agent", text: "Ran out of turns before committing." },
			],
			history_complete: true,
		});
		const personalCmd = vi.spyOn(personalCommands, "hubPersonalCommand");
		try {
			const makeEndedSession = (
				episode: string,
				overrides: Record<string, unknown> = {},
			) => ({
				session_id: "term-ended-1",
				session_name: "auth-refactor",
				workspace_id: "ws-1",
				session_class: "managed",
				lifecycle: "exited",
				provider_id: "claude",
				runner_principal: "me",
				runner_instance: "r1",
				channel_epoch: "e1",
				host_instance_id: "h1",
				terminal_epoch: "t1",
				capabilities: [],
				box_id: "this-laptop",
				box_label: "Studio",
				ready: false,
				last_conversation: true,
				resume_session: true,
				presentation: {
					agentId: "agent-ended-1",
					displayState: "exited" as const,
					projectName: "dure",
					unfinished: sampleEntry({ episode, trigger: "ended" }),
				},
				...overrides,
			});

			let session = makeEndedSession("rest:term:ended-1:1");
			const listing = () => ({
				census: [],
				hubs: [
					{
						hubId: "hub-1",
						hubLabel: "Studio",
						reachable: true,
						personal: true as const,
						sessions: [session],
					},
				],
				layout: { placements: {}, desktop_order: [] },
				said: [],
			});
			let screens!: ReturnType<typeof createChatOnlyScreens>;
			const dismiss = vi.fn(async () => ({ outcome: "dismissed" as const }));
			const notifyProblem = vi.fn();
			const write = vi.fn(async () => undefined);
			const refresh = vi.fn(async () => {});
			const choices = createUnfinishedChoices({
				changed: () => screens.listed(),
				readAgain: vi.fn(),
				dismiss,
			});
			screens = createChatOnlyScreens({
				copyText: async () => true,
				openLink: vi.fn(),
				holdBack: vi.fn(() => () => {}),
				agent: () => ({}),
				talking: vi.fn(),
				approvalGate: vi.fn(),
				write,
				resume: { trackScreen: () => () => true, refresh, leave: vi.fn() },
				asks: {
					listing,
					answers: () => ({}),
					open: vi.fn(),
					answer: vi.fn(),
					unfinishedChoices: () => choices,
					notifyProblem,
				},
			});

			// 1) Resuming works, but the continuation message is refused:
			// surfaces alert + notifyProblem, keeps resumeId, mints new postId on retry, then succeeds.
			const source1 = hubSessionOrigin({
				kind: "hub",
				hubId: "hub-1",
				hubLabel: "Studio",
				reachable: true,
				session,
			});
			const page1 = screens.render({ source: source1, session }, vi.fn());
			document.body.append(page1);
			screens.sync({ source: source1, session }, true);
			await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);

			invokeMock
				.mockResolvedValueOnce({ outcome: "resumed", session_id: "term-resumed-2" })
				.mockResolvedValueOnce({ outcome: "already_resumed", session_id: "term-resumed-2" });
			personalCmd
				.mockResolvedValueOnce({ result: { conversation: "dm-1" } })
				.mockResolvedValueOnce({ failed: "phone_not_allowed" })
				.mockResolvedValueOnce({ result: { conversation: "dm-1" } })
				.mockResolvedValueOnce({ result: { reply: { reply: "posted", seq: 2 } } });

			const goOnBtn1 = [...page1.querySelectorAll<HTMLButtonElement>(".talk-ask--unfinished button")].find(
				(b) => b.textContent === t("work.unfinished.goOn"),
			)!;
			goOnBtn1.click();
			await vi.advanceTimersByTimeAsync(10);

			expect(notifyProblem).toHaveBeenCalledWith(t("agentChat.refused.unavailable"));
			expect(page1.querySelector(".talk-ask--unfinished [role='alert']")?.textContent).toBe(
				t("agentChat.refused.unavailable"),
			);
			expect(write).not.toHaveBeenCalled();

			// Retry after post refusal: keeps the same resumeId and mints a fresh post clientId.
			const retryBtn1 = [...page1.querySelectorAll<HTMLButtonElement>(".talk-ask--unfinished button")].find(
				(b) => b.textContent === t("work.unfinished.goOn"),
			)!;
			retryBtn1.click();
			await vi.advanceTimersByTimeAsync(10);

			const resumeIds = invokeMock.mock.calls.map(
				(call) => (call[1] as { input: { action_id: string } }).input.action_id,
			);
			expect(resumeIds).toEqual([resumeIds[0], resumeIds[0]]);
			const postCalls = personalCmd.mock.calls.filter(
				(call) => (call[1] as { do: string }).do === "post",
			);
			expect(postCalls).toHaveLength(2);
			const firstPostId = (postCalls[0]?.[1] as { clientId?: string } | undefined)?.clientId;
			const secondPostId = (postCalls[1]?.[1] as { clientId?: string } | undefined)?.clientId;
			expect(firstPostId).toBeTruthy();
			expect(secondPostId).toBeTruthy();
			expect(firstPostId).not.toBe(secondPostId);
			expect(write).toHaveBeenCalledWith("hub-1", "agent-ended-1", {
				name: "auth-refactor",
				label: "Studio",
			});

			// 2) Pressing It's fine on an ended conversation (without Go on) dismisses and hides the bar.
			screens.sync(undefined);
			page1.remove();

			session = makeEndedSession("rest:term:ended-2:0", {
				session_id: "term-ended-2",
				resume_session: false,
				presentation: {
					agentId: "agent-ended-1",
					displayState: "exited" as const,
					projectName: "dure",
					unfinished: sampleEntry({
						episode: "rest:term:ended-2:0",
						trigger: "stopped",
					}),
				},
			});
			const source2 = hubSessionOrigin({
				kind: "hub",
				hubId: "hub-1",
				hubLabel: "Studio",
				reachable: true,
				session,
			});
			const page2 = screens.render({ source: source2, session }, vi.fn());
			document.body.append(page2);
			screens.sync({ source: source2, session }, true);
			await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);

			const buttons2 = [...page2.querySelectorAll<HTMLButtonElement>(".talk-ask--unfinished button")];
			expect(buttons2.map((b) => b.textContent)).toEqual([t("work.unfinished.itsFine")]);
			buttons2[0]!.click();
			await vi.advanceTimersByTimeAsync(10);

			expect(dismiss).toHaveBeenCalledWith("hub-1", "agent-ended-1", "rest:term:ended-2:0");
			expect(page2.querySelector(".talk-ask--unfinished")).toBeNull();

			screens.dispose();
			page2.remove();
		} finally {
			transcriptRead.mockRestore();
			personalCmd.mockRestore();
		}
	});
});
