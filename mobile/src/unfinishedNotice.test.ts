// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	parseSessionUnfinished,
	type SessionUnfinished,
	UNFINISHED_COPY_KEYS,
} from "@/lib/work/unfinishedCopy";
import { recentKey } from "@/lib/team/recentConversations";
import { t } from "./i18n";
import { en } from "./locales/en";
import { ko } from "./locales/ko";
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
					resume_session: true,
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
							messagesReceived: true,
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

	it("wires Talk unfinished bar Go on (with resume before post on stopped agents) and It's fine", async () => {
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
								unfinished: sampleEntry(),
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
		const post = vi.fn(async () => undefined);
		const notifyProblem = vi.fn();
		invokeMock.mockResolvedValue({ outcome: "resumed", session_id: "sess-2" });

		const talk = { key: recentKey("hub-1", "dm-1") };
		const card = talkAskCard(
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
		expect(card).toBeTruthy();
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		const goOnBtn = [...(card?.querySelectorAll("button") ?? [])].find(
			(b) => b.textContent === t("work.unfinished.goOn"),
		)!;
		goOnBtn.click();
		await vi.runAllTimersAsync();

		expect(invokeMock).toHaveBeenCalledWith(
			"hub_resume_session",
			expect.objectContaining({ id: "hub-1" }),
		);
		expect(post).toHaveBeenCalledWith(
			t("agents.chat.recovery.goOnMessage"),
			expect.any(String),
		);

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
});
