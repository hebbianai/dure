import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentApprovalChoice, PendingApproval } from "@/lib/agents/approvalRequest";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import type { PendingQuestion } from "@/lib/agents/questionRequest";
import type { SessionPresentation } from "@/lib/hub/sessionPresentation";
import type { HubProbe, HubProbeSession } from "./ipc";

const native = vi.hoisted(() => ({
	hubList: vi.fn(),
	hubLayouts: vi.fn(),
	listServers: vi.fn(),
	takeSessionCensus: vi.fn(),
	hubOpen: vi.fn(),
	hubAgentApprovalAnswer: vi.fn(),
	hubAgentQuestionAnswer: vi.fn(),
	hubAgentChatTimeline: vi.fn(),
	hubAgentChatAction: vi.fn(),
	prepareChatAlert: vi.fn(),
	attachHubSession: vi.fn(),
	detachSession: vi.fn(async () => {}),
	pushActivations: vi.fn(),
	pushAlertActions: vi.fn(),
}));
const biometric = vi.hoisted(() => ({ authenticate: vi.fn() }));
vi.mock("./ipc", () => ({ ipc: native }));
vi.mock("@tauri-apps/plugin-biometric", () => ({
	checkStatus: () => Promise.resolve({ isAvailable: true }),
	authenticate: biometric.authenticate,
}));

import { startApp } from "./app";
import { renderHomeScreen, type CensusModel } from "./censusView";
import { recoveryText } from "./agentRowText";
import { homeRows, openRequests, type NeedsYouCard } from "./homeProjection";
import { t } from "./i18n";
import { limitAlertCopy } from "./limitAlert";
import { projectWork, workItems } from "./workList";
import { renderWorkList } from "./workListView";
import { needsYouKey, placeWaits, type WaitActions } from "./workWaits";
import { preserveHomeScroll } from "./homeScroll";
import type { PushActivation } from "./pushActivation";
import { NEW_CARD_HOLD_MS } from "./requestPress";
import {
	DEFAULT_SETTINGS_PREFERENCES,
	saveSettingsPreferences,
} from "./settingsPreferences";

const now = 1_700_000_000_000;
const approval: PendingApproval = {
	attentionId: "attention-7",
	request: {
		toolName: "Bash",
		summary: "cargo test -p dure",
		choices: ["approve", "approve_always", "deny"],
		dialogName: "approve Bash: cargo test -p dure",
		whole: true,
	},
};
const question: PendingQuestion = {
	attentionId: "attention-8",
	request: {
		questions: [
			{
				header: "Database",
				question: "Which database should it use?",
				options: [{ label: "SQLite", description: "One file" }, { label: "Postgres" }],
				otherAnswer: true,
			},
		],
		dialogName: "Which database should it use?",
	},
};
/** The same approval while its dialog is not on the terminal, or from a
 * computer that cannot say so. */
const answeredElsewhere: PendingApproval[] = [
	{ ...approval, request: { ...approval.request, choices: [] } },
	{ ...approval, request: { ...approval.request, dialogName: undefined } },
];

function session(
	id: string,
	displayState: string,
	patch: Partial<HubProbeSession> = {},
): HubProbeSession {
	return {
		session_id: id,
		session_name: `Agent ${id}`,
		workspace_id: "qa",
		session_class: "managed",
		lifecycle: "ready",
		provider_id: "claude",
		runner_principal: "qa",
		runner_instance: "i",
		channel_epoch: "e",
		host_instance_id: "h",
		terminal_epoch: `epoch-${id}`,
		capabilities: [],
		ready: true,
		box_id: "this-laptop",
		box_label: "QA Mac",
		conversation: true,
		approval_answer: true,
		...patch,
		presentation: {
			displayState: displayState as never,
			activityAt: now,
			projectName: "Dure",
			kind: "agent",
			provider: "claude",
			...patch.presentation,
		},
	};
}

/** The Host's exit record, as the computer copies it to the catalog. */
const exitOf = (id: string, code = "provider_exited", epoch = `epoch-${id}`) => ({
	code,
	terminal_epoch: epoch,
	occurred_unix_ms: String(now - 5_000),
});

function model(sessions: HubProbeSession[], reachable = true): CensusModel {
	return {
		census: [],
		hubs: [{ hubId: "qa-hub", hubLabel: "QA Mac", reachable, sessions }],
		layout: {
			desktop_order: ["Work", "Personal"],
			placements: Object.fromEntries(
				sessions.map((row, order) => [
					row.session_id,
					{ desktop: order % 2 ? "Personal" : "Work", project: "Dure", order },
				]),
			),
		},
		failures: [],
		busy: false,
		emptyMessage: "",
	};
}

const cardsOf = (sessions: HubProbeSession[], reachable = true) =>
	openRequests(homeRows(model(sessions, reachable)).rows);

describe("openRequests", () => {
	it("lists every agent only a person can move forward, across Spaces, newest wait first, and nothing else", () => {
		const cards = cardsOf([
			session("older-approval", "blocked", { presentation: { activityAt: now - 60_000 } }),
			session("working", "working"),
			session("idle", "waiting"),
			session("question", "input", { presentation: { activityAt: now - 1_000 } }),
			session("errored", "error"),
		]);
		expect(cards.map((card) => [card.view.row.sessionId, card.status.kind])).toEqual([
			["errored", "error"],
			["question", "input"],
			["older-approval", "approval"],
		]);
	});

	/** #726: the computer's backend continues a limited agent by itself
	 * after the reset, so its error waits for no one on the phone either. A
	 * question or an approval still does. */
	it("leaves out an error the computer continues after its limit resets", () => {
		const waiting = { presentation: { continuesAtMs: now + 600_000 } };
		const sessions = [
			session("limited", "error", waiting),
			session("question", "input", waiting),
			session("approval", "blocked", waiting),
			session("errored", "error"),
		];
		expect(cardsOf(sessions).map((card) => [card.view.row.sessionId, card.status.kind])).toEqual([
			["approval", "approval"],
			["errored", "error"],
			["question", "input"],
		]);
		const rows = homeRows(model(sessions)).rows;
		const row = (id: string) => rows.find((view) => view.row.sessionId === id);
		expect(row("limited")?.need).toBeUndefined();
		// The row says when it continues; a row listed for a person says why.
		expect(row("limited")?.agent?.continuesAtMs).toBe(now + 600_000);
		expect(row("question")?.agent?.continuesAtMs).toBeUndefined();
	});

	/** #1329: the row names the account a held agent waits for and why; a
	 * reason this phone does not know yet reads as a plain wait. */
	it("carries why the computer's recovery keeps a waiting agent on its account", () => {
		const held = (heldReason: string) => ({
			presentation: {
				continuesAtMs: now + 600_000,
				heldReason,
				heldAccount: "Work",
			} as SessionPresentation,
		});
		const rows = homeRows(
			model([
				session("pinned", "error", held("pinned")),
				session("later", "error", held("a_later_reason")),
			]),
		).rows;
		const agentOf = (id: string) => rows.find((view) => view.row.sessionId === id)?.agent;
		expect(agentOf("pinned")).toMatchObject({
			continuesAtMs: now + 600_000,
			heldReason: "pinned",
			heldAccount: "Work",
		});
		expect(agentOf("later")?.continuesAtMs).toBe(now + 600_000);
		expect(agentOf("later")).not.toHaveProperty("heldReason");
		expect(agentOf("later")).not.toHaveProperty("heldAccount");
	});

	it("lists an agent that exited on its own even though its session cannot be opened", () => {
		const cards = cardsOf([
			session("crashed", "exited", { ready: false, lifecycle: "exited", failure: exitOf("crashed") }),
			session("signed-out", "exited", {
				ready: false,
				lifecycle: "exited",
				failure: exitOf("signed-out", "provider_exited_at_sign_in"),
			}),
			// The record wins over what the screen last showed: that process is gone.
			session("was-asking", "blocked", { ready: false, failure: exitOf("was-asking") }),
			session("asking", "input"),
		]);
		expect(cards.map((card) => [card.view.row.sessionId, card.status.kind])).toEqual([
			["asking", "input"],
			["crashed", "unexpected_exit"],
			["signed-out", "sign_in_exit"],
			["was-asking", "unexpected_exit"],
		]);
	});

	it("leaves out a stop someone asked for, an exit from an earlier process, and an offline computer", () => {
		expect(cardsOf([session("stopped", "exited", { ready: false, lifecycle: "exited" })])).toEqual([]);
		expect(
			cardsOf([
				session("restarted", "working", { failure: exitOf("restarted", "provider_exited", "epoch-old") }),
			]),
		).toEqual([]);
		expect(cardsOf([session("crashed", "exited", { ready: false, failure: exitOf("crashed") })], false)).toEqual([]);
	});

	/** #2014: a session on one of the computer's servers carries that
	 * server's exit record the same way, and a server whose `hmux` predates
	 * it sends none, which leaves the row as it was. */
	it("lists an agent on a server that exited on its own, and nothing for a server that sent no record", () => {
		const onServer = (id: string, patch: Partial<HubProbeSession> = {}): HubProbeSession => ({
			...session(id, "exited", {
				ready: false,
				lifecycle: "exited",
				box_id: "build-box",
				box_label: "Build box",
				conversation: false,
				approval_answer: false,
				...patch,
			}),
			// The computer's screen draws no state for a server's session.
			presentation: undefined,
		});
		const cards = cardsOf([
			onServer("crashed", { failure: exitOf("crashed") }),
			onServer("signed-out", { failure: exitOf("signed-out", "provider_exited_at_sign_in") }),
			onServer("older-server"),
		]);
		expect(cards.map((card) => [card.view.row.sessionId, card.status.kind])).toEqual([
			["crashed", "unexpected_exit"],
			["signed-out", "sign_in_exit"],
		]);
		expect(cards[0].view).toMatchObject({ kind: "ssh", hostId: "build-box", hostLabel: "Build box" });
		// Where the person acts: the server, by the name the row's machine has.
		expect(cards.map((card) => card.server)).toEqual(["Build box", "Build box"]);
		expect(cardsOf([session("crashed", "exited", { ready: false, failure: exitOf("crashed") })])[0].server).toBeUndefined();
	});

	/** #2014: an agent on one of this phone's own servers, which no computer
	 * lists, carries the server's exit record in the phone's own listing, and
	 * a server whose `hmux` predates the record sends none. */
	it("lists an agent on the phone's own server that exited on its own, from that server's listing", () => {
		const own = (id: string, failure?: ReturnType<typeof exitOf>) => ({
			serverId: "srv-1",
			serverLabel: "Build box",
			reachable: true,
			session: {
				session_id: id,
				session_name: `Agent ${id}`,
				workspace_id: "build",
				session_class: "managed",
				lifecycle: "exited",
				provider_id: "claude",
				runner_principal: "dev",
				runner_instance: "runner",
				channel_epoch: "1",
				host_instance_id: "host",
				terminal_epoch: `epoch-${id}`,
				capabilities: [],
				ready: false,
				...(failure ? { failure } : {}),
			},
		});
		const phoneOnly: CensusModel = {
			...model([]),
			hubs: [],
			layout: { desktop_order: [], placements: {} },
			census: [own("crashed", exitOf("crashed")), own("signed-out", exitOf("signed-out", "provider_exited_at_sign_in")), own("older")],
		};
		const cards = openRequests(homeRows(phoneOnly).rows);
		expect(cards.map((card) => [card.view.row.sessionId, card.status.kind, card.server])).toEqual([
			["crashed", "unexpected_exit", "Build box"],
			["signed-out", "sign_in_exit", "Build box"],
		]);

		// A server that stopped answering no longer vouches for what it said:
		// its remembered row carries no need, as a quiet computer's does not.
		const quiet = homeRows(
			{ ...phoneOnly, census: [{ ...own("crashed", exitOf("crashed")), reachable: false }] },
		).rows;
		expect(quiet.map((view) => [view.row.sessionId, view.need])).toEqual([["crashed", undefined]]);
	});

	it("leaves out agents that cannot be opened now", () => {
		expect(cardsOf([session("gone", "blocked", { ready: false })])).toEqual([]);
		expect(cardsOf([session("offline", "blocked")], false)).toEqual([]);
	});

	it("answers in place only an approval the computer carried and answers from here", () => {
		const [answerable] = cardsOf([
			session("a", "blocked", { presentation: { approval } }),
		]);
		expect(answerable.approval).toEqual(approval);

		// The same validator as the Host's own record: a malformed request, or
		// a computer that does not answer approvals, leaves the card to open the agent.
		for (const patch of [
			{ approval_answer: false, presentation: { approval } },
			{ presentation: { approval: { attentionId: "", request: approval.request } } },
			{ presentation: { approval: { ...approval, request: { toolName: "Bash", choices: ["approve"] } } } },
			{},
		] as Partial<HubProbeSession>[]) {
			const [card] = cardsOf([session("b", "blocked", patch)]);
			expect(card.status).toEqual({ kind: "approval" });
			expect(card.approval).toBeUndefined();
		}
		// An approval rides only on the wait it names.
		const [question] = cardsOf([session("c", "input", { presentation: { approval } })]);
		expect(question.approval).toBeUndefined();
	});

	it("answers in place only a one-choice question the computer carried whole and answers from here (#2011)", () => {
		const asks = (patch: Partial<HubProbeSession>) => cardsOf([session("q", "input", patch)])[0];
		expect(asks({ question_answer: true, presentation: { question } }).question).toEqual(question);

		const [asked] = question.request.questions;
		const of = (request: unknown, attentionId = question.attentionId) =>
			({ question_answer: true, presentation: { question: { attentionId, request } } }) as Partial<HubProbeSession>;
		for (const patch of [
			{ presentation: { question } },
			{ question_answer: true },
			of(question.request, ""),
			of({ ...question.request, dialogName: undefined }),
			of({ ...question.request, questions: [{ ...asked, multiSelect: true }] }),
			of({ ...question.request, questions: [{ ...asked, options: [] }] }),
			of({ ...question.request, questions: [asked, { ...asked, question: "And which port?" }] }),
			of({ questions: "Which?" }),
		]) {
			const card = asks(patch);
			expect(card.status).toEqual({ kind: "input" });
			expect(card.question).toBeUndefined();
		}
		// It rides only on the wait it names.
		const [blocked] = cardsOf([session("q", "blocked", { question_answer: true, presentation: { question } })]);
		expect(blocked.question).toBeUndefined();
	});
});

const buttonIn = (card: Element, label: string) => {
	const found = [...card.querySelectorAll("button")].find(
		(button) => button.textContent === label,
	);
	if (!found) throw new Error(`Missing ${label}: ${card.textContent}`);
	return found;
};

describe("what waits on the Work list", () => {
	afterEach(() => vi.useRealTimers());

	function draw(
		sessions: HubProbeSession[],
		approvalAnswers: CensusModel["approvalAnswers"] = {},
		search?: CensusModel["search"],
	) {
		const open = vi.fn();
		const openTerminal = vi.fn();
		const info = vi.fn();
		const answerApproval = vi.fn<(card: NeedsYouCard, choice: AgentApprovalChoice) => void>();
		const answerQuestion = vi.fn<NonNullable<WaitActions["answerQuestion"]>>();
		document.body.replaceChildren(
			renderHomeScreen(
				{ ...model(sessions), approvalAnswers, ...(search ? { search } : {}) },
				{
					open,
					openTerminal,
					info,
					answerApproval,
					answerQuestion,
					pair: () => {},
					settings: () => {},
					refresh: () => {},
					hold: () => {},
				},
			),
		);
		return { open, openTerminal, info, answerApproval, answerQuestion };
	}
	/** Whatever waits on the person: an approval's row, or a row that waits. */
	const waits = () => document.querySelectorAll(".work-approval, .work-row--waits");
	/** The row of a wait other than an approval, by its agent. */
	const row = (id: string) => document.querySelector<HTMLElement>(`.work-row:has([data-session-id="${id}"])`)!;
	const words = (id: string) => row(id)?.querySelector(".work-row__words")?.textContent;
	const pressRow = (id: string) =>
		document.querySelector<HTMLButtonElement>(`.work-row__open[data-session-id="${id}"]`)!.click();

	it("has no wait while nothing waits, and lists every agent", () => {
		draw([session("working", "working"), session("idle", "waiting")]);
		expect(waits()).toHaveLength(0);
		expect(document.querySelectorAll(".work-row")).toHaveLength(2);
	});

	it("says on the agent's row when it continues instead of waiting on the person", () => {
		const at = Date.now() + 600_000;
		draw([session("limited", "error", { presentation: { continuesAtMs: at } })]);
		expect(waits()).toHaveLength(0);
		const state = row("limited").querySelector(".work-row__state");
		expect(state?.firstElementChild?.textContent).toBe(
			recoveryText({ continuesAtMs: at }, Date.now()),
		);
		// While recovery waits, the row wears no red error badge on its glyph.
		expect(row("limited").querySelector(".session-row__badge")).toBeNull();

		// Without that, the failed turn waits for the person, as on the desktop.
		draw([session("limited", "error")]);
		expect(waits()).toHaveLength(1);
		expect(row("limited").classList).toContain("work-row--waits");
		expect(words("limited")).toBe(t("agents.chat.lifecycle.turn_failed"));
	});

	it("says on the agent's row when recovery is switching its account", () => {
		draw([
			session("moving", "connecting", { presentation: { switchingAccount: true } }),
		]);
		expect(waits()).toHaveLength(0);
		const state = row("moving").querySelector(".work-row__state");
		expect(state?.firstElementChild?.textContent).toBe(t("home.row.switchingAccount"));
	});

	/** #3928: its session exited, but a message wakes it, so it isn't one that
	 * ended. A Chat's session reads ready, and its computer may say no state. */
	it("says on the agent's row that it rests and since when, and never of one that ended, crashed or woke", () => {
		const since = Date.now() - 50 * 3_600_000;
		const exited = { ready: false, lifecycle: "exited" };
		const resting = { presentation: { restingSinceMs: since } };
		const chat = session("chat", "exited", resting);
		draw([
			session("terminal", "exited", { ...exited, ...resting }),
			{ ...chat, presentation: { ...chat.presentation, displayState: undefined } },
			session("ended", "exited", exited),
			session("crashed", "exited", { ...exited, ...resting, failure: exitOf("crashed") }),
			session("woken", "working", resting),
		]);
		for (const id of ["terminal", "chat"]) {
			expect(words(id)).toContain(recoveryText({ restingSinceMs: since }, Date.now()));
			expect(words(id)).not.toContain(t("common.exited"));
		}
		for (const id of ["ended", "crashed", "woken"]) expect(words(id) ?? "").not.toContain(t("home.row.resting"));
	});

	/** #3928: resting settles nothing for the person. Its terminal exited, and a
	 * Chat's session reads ready. */
	it("still counts an agent whose last turn failed while it rests", () => {
		const exited = { ready: false, lifecycle: "exited" };
		const resting = { presentation: { restingSinceMs: Date.now() - 50 * 3_600_000 } };
		draw([
			session("terminal", "error", { ...exited, ...resting }),
			session("chat", "error", resting),
			session("ended", "error", exited),
		]);
		expect(waits()).toHaveLength(2);
		for (const id of ["terminal", "chat"]) {
			expect(row(id).classList).toContain("work-row--waits");
			expect(words(id)).toBe(t("agents.chat.lifecycle.turn_failed"));
		}
	});

	it("says on the agent's row when its limit is reached, only while the reset is in the future (#2170)", () => {
		const future = Date.now() + 600_000;
		draw([session("limited", "error", { presentation: { limitResetsAtMs: future } })]);
		expect(waits()).toHaveLength(1);
		const state = row("limited").querySelector(".work-row__state");
		expect(state?.firstElementChild?.textContent).toBe(
			recoveryText({ limitResetsAtMs: future }, Date.now()),
		);
		// It says which error it was, so the row doesn't also say there was one.
		expect(words("limited")).toBe(recoveryText({ limitResetsAtMs: future }, Date.now()));
		expect(state?.classList).not.toContain("work-row__state--leads");
		// Such a row wraps, so that the time is never cut.
		expect(row("limited").classList).toContain("work-row--stopped");

		// Once the reset time has passed, the row keeps no stale limit line.
		draw([session("limited", "error", { presentation: { limitResetsAtMs: Date.now() - 60_000 } })]);
		expect(row("limited").querySelector(".work-row__state")).toBeNull();
		expect(words("limited")).toBe(t("agents.chat.lifecycle.turn_failed"));

		// With `atLimit` and no reset time, the row says Limit reached instead of a generic error (#4724).
		draw([
			session("limited-no-time", "error", { presentation: { atLimit: true } }),
			session("limited-past", "error", { presentation: { atLimit: true, limitResetsAtMs: Date.now() - 60_000 } }),
			session("limited-with-time", "error", { presentation: { atLimit: true, limitResetsAtMs: future } }),
		]);
		expect(words("limited-no-time")).toBe(t("agents.status.limitReached"));
		expect(row("limited-no-time").classList).toContain("work-row--stopped");
		expect(words("limited-past")).toBe(t("agents.status.limitReached"));
		expect(words("limited-with-time")).toBe(recoveryText({ limitResetsAtMs: future }, Date.now()));
	});

	it("says it on a Chat agent's row as well, resting or not", () => {
		const limitResetsAtMs = Date.now() + 600_000;
		const chat = { agent_chat: true, session_class: "chat_owned" };
		const resting = { restingSinceMs: Date.now() - 60_000 };
		const continuesAtMs = Date.now() + 1_200_000;
		draw([
			session("limited", "error", { ...chat, presentation: { limitResetsAtMs } }),
			session("rests", "error", { ...chat, presentation: { limitResetsAtMs, ...resting } }),
			session("older", "error", chat),
			session("goes-on", "working", { ...chat, presentation: { limitResetsAtMs } }),
			session("continues", "error", { ...chat, presentation: { limitResetsAtMs, continuesAtMs } }),
		]);
		const reached = recoveryText({ limitResetsAtMs }, Date.now());
		expect(words("limited")).toBe(reached);
		expect(words("rests")).toBe(reached);
		expect(words("older")).toBe(t("agents.chat.lifecycle.turn_failed"));
		expect(row("goes-on").textContent).not.toContain(reached);
		// Going on by itself is what the person needs to know.
		const continues = recoveryText({ continuesAtMs }, Date.now()) ?? "";
		expect(continues).not.toBe("");
		expect(row("continues").textContent).toContain(continues);
		expect(row("continues").textContent).not.toContain(reached);
	});

	it("takes no press meant for the card that stood there before", () => {
		vi.useFakeTimers();
		const asks = (id: string, attentionId: string) =>
			session(id, "blocked", { presentation: { approval: { ...approval, attentionId } } });
		const allow = () =>
			buttonIn(document.querySelector(".needs-you__card")!, t("home.needsYou.approve"));
		const pointer = (type: string, detail = 0) =>
			allow().dispatchEvent(new MouseEvent(type, { bubbles: true, detail }));

		// The finger goes down on one request and up on the agent's next one.
		draw([asks("a", "attention-1")]);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		expect(allow().disabled).toBe(false);
		pointer("pointerdown");
		const next = draw([asks("a", "attention-2")]);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		pointer("click", 1);
		expect(next.answerApproval).not.toHaveBeenCalled();

		// A second press, on the agent below that moved up.
		draw([asks("a", "attention-2"), asks("b", "attention-3")]);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		const below = draw([asks("b", "attention-3")]);
		expect(allow().disabled).toBe(true);
		pointer("pointerdown");
		pointer("click", 1);
		expect(below.answerApproval).not.toHaveBeenCalled();
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		pointer("pointerdown");
		pointer("click", 1);
		expect(below.answerApproval).toHaveBeenCalledOnce();
	});

	it("holds a request that passes from its lead to the person, and nothing while the lead has it", () => {
		vi.useFakeTimers();
		const asks = (id: string, waitsForLead?: true) =>
			session(id, "blocked", { presentation: { approval, waitsForLead } });
		const cards = () => [...document.querySelectorAll<HTMLElement>(".needs-you__card")];
		const allow = (card: HTMLElement) => buttonIn(card, t("home.needsYou.approve"));

		draw([asks("mine")]);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		// It has no card on this list yet, so the one that stands isn't held.
		draw([asks("mine"), asks("worker", true)]);
		expect(cards().map((card) => card.dataset.needsYou)).toEqual(["mine"]);
		expect(allow(cards()[0]).disabled).toBe(false);

		draw([asks("worker", true)]);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		const { answerApproval } = draw([asks("worker")]);
		const [card] = cards();
		expect(card.dataset.needsYou).toBe("worker");
		expect(allow(card).disabled).toBe(true);
		allow(card).click();
		expect(answerApproval).not.toHaveBeenCalled();
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		allow(card).click();
		expect(answerApproval).toHaveBeenCalledOnce();
	});

	it("keeps apart two agents' approvals that count to the same id", () => {
		vi.useFakeTimers();
		const asks = (id: string, epoch = "t") =>
			session(id, "blocked", { terminal_epoch: epoch, presentation: { approval } });
		const cards = () =>
			[...document.querySelectorAll<HTMLElement>(".needs-you__card")].map((card) => [
				card.dataset.needsYou,
				card.querySelector(".needs-you__problem")?.textContent,
			]);
		const [one] = cardsOf([asks("one")]);
		const failed = { attentionId: "attention-7", state: "failed", problem: "chat.approval.failed" } as const;
		draw([asks("one"), asks("two")], { [needsYouKey(one)]: failed });
		// What home's place across a render goes by (`homeScroll.ts`).
		expect(
			document.querySelector<HTMLElement>(".home__body [data-request]")
				?.dataset.request,
		).toBe(needsYouKey(one));
		expect(cards()).toEqual([
			["one", t("chat.approval.failed")],
			["two", undefined],
		]);
		const sent = { [needsYouKey(one)]: { attentionId: "attention-7", state: "sent" } } as const;
		draw([asks("one"), asks("two")], sent);
		expect(cards()).toEqual([["two", undefined]]);
		// The same agent in its next terminal.
		draw([asks("one", "t2")], sent);
		expect(cards()).toEqual([["one", undefined]]);

		// A press that began on one does not answer the other.
		const allow = () =>
			buttonIn(document.querySelector(".needs-you__card")!, t("home.needsYou.approve"));
		draw([asks("one")]);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		allow().dispatchEvent(new Event("pointerdown"));
		const { answerApproval } = draw([asks("two")]);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		allow().dispatchEvent(new MouseEvent("click", { detail: 1 }));
		expect(answerApproval).not.toHaveBeenCalled();
	});

	describe.each(["Home", "Work"])("file approvals on %s", (surface) => {
		const long = "+one\n".repeat(13);
		const short = "-old\n+new\n";
		const allow = t("agentChat.permission.allow");
		const deny = t("agentChat.permission.deny");
		const show = "Show all changes";
		const button = (label: string) => buttonIn(document.body, label);
		const offered = (label: string) => [...document.querySelectorAll("button")].some((b) => b.textContent === label);

		function approvalCard() {
			vi.useFakeTimers();
			const data = model([session(`diff-list-${surface}`, "blocked", {
				session_class: "chat_owned", agent_chat: true, approval_answer: false,
			})]);
			const key = homeRows(data).rows[0]!.row.key;
			const answerChat = vi.fn();
			const open = vi.fn();
			const render = (diffs: (string | undefined)[], request_id = "review") => {
				const pending = {
					request_id, kind: "permission" as const, whole_with_files: !diffs.includes(undefined),
					files: diffs.map((diff, i) => ({ path: String(i), change: "update", diff })),
				};
				const input = { ...data, chatPending: { [key]: [pending] } };
				if (surface === "Home") {
					document.body.replaceChildren(renderHomeScreen(input, {
						open, answerChat, pair: vi.fn(), settings: vi.fn(), refresh: vi.fn(), hold: vi.fn(),
					}));
				} else {
					const { list } = projectWork(input);
					document.body.replaceChildren(...renderWorkList({ list, now, approvalAnswers: {} }, { open, answerChat }));
				}
			};
			return { render, open, answerChat };
		}

		it("opens both changes without answering or letting a second tap through a redraw", () => {
			const { render, open, answerChat } = approvalCard();
			render([long, long]);
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			expect(offered(allow)).toBe(false);
			expect(button(show).classList.contains("needs-you__action--primary")).toBe(false);
			button(show).click();
			expect(document.activeElement).toBe(document.querySelectorAll(".diff__row")[12]);
			expect(document.querySelectorAll(".diff__row")).toHaveLength(26);
			// When the buttons move down, a second tap can land on a newly revealed line.
			const text = document.querySelectorAll<HTMLElement>(".diff__text")[12];
			const second = new Event("pointerdown", { bubbles: true, cancelable: true });
			text.dispatchEvent(second);
			text.click();
			expect(open).not.toHaveBeenCalled();
			expect(second.defaultPrevented).toBe(true);
			preserveHomeScroll(document.body, () => render([long, long]));
			if (surface === "Home") expect(document.activeElement).toBe(document.querySelectorAll(".diff__row")[12]);
			expect(offered(show)).toBe(false);
			expect(button(allow).disabled).toBe(true);
			button(allow).click();
			expect(open).not.toHaveBeenCalled();
			expect(answerChat).not.toHaveBeenCalled();
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			button(allow).click();
			expect(answerChat).toHaveBeenCalledExactlyOnceWith(expect.anything(), "review", {
				kind: "permission", allow: true, shown: { scope: "once", files: true, diffs: true },
			});
		});

		it("guards the new lines on the first reveal while another file stays folded", () => {
			const { render, open, answerChat } = approvalCard();
			render([long, long], "partial-reveal");
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			const reveal = () => button(t("agentChat.files.showAll", { count: 13 })).click();
			reveal();
			expect(offered(show)).toBe(true);
			expect(offered(allow)).toBe(false);
			const line = document.querySelectorAll<HTMLElement>(".diff__text")[12];
			const tap = new Event("pointerdown", { bubbles: true, cancelable: true });
			line.dispatchEvent(tap);
			line.click();
			expect(open).not.toHaveBeenCalled();
			expect(tap.defaultPrevented).toBe(true);
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			line.click();
			expect(open).toHaveBeenCalledOnce();
			reveal();
			expect(button(allow).disabled).toBe(true);
			button(allow).click();
			expect(answerChat).not.toHaveBeenCalled();
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			button(allow).click();
			expect(answerChat).toHaveBeenCalledOnce();
		});

		it("guards a reveal even when another change is missing and only Deny is offered", () => {
			const { render, open, answerChat } = approvalCard();
			render([long, undefined], "withheld");
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			button(t("agentChat.files.showAll", { count: 13 })).click();
			document.querySelectorAll<HTMLElement>(".diff__text")[12].click();
			expect(open).not.toHaveBeenCalled();
			expect(offered(allow)).toBe(false);
			button(deny).click();
			expect(answerChat).toHaveBeenCalledExactlyOnceWith(expect.anything(), "withheld", {
				kind: "permission", allow: false,
			});
		});

		it("allows short changes immediately and a mixed request after its one fold opens", () => {
			const { render, answerChat } = approvalCard();
			render([short, short]);
			expect(offered(show)).toBe(false);
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			button(allow).click();
			expect(answerChat.mock.calls[0][2].shown.diffs).toBe(true);
			render([short, long], "mixed");
			expect(offered(allow)).toBe(false);
			button(t("agentChat.files.showAll", { count: 13 })).click();
			expect(offered(show)).toBe(false);
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			button(allow).click();
			expect(answerChat.mock.calls[1][2].shown.diffs).toBe(true);
		});

		it("starts over for another request and for changed files under the same ID", () => {
			const { render, answerChat } = approvalCard();
			render([long], "first");
			button(t("agentChat.files.showAll", { count: 13 })).click();
			expect(offered(allow)).toBe(true);
			render([long], "next");
			expect(document.querySelectorAll(".diff__row")).toHaveLength(12);
			button(t("agentChat.files.showAll", { count: 13 })).click();
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			const stale = button(allow);
			render([long.replace("one", "two")], "next");
			expect(document.querySelectorAll(".diff__row")).toHaveLength(12);
			expect(offered(allow)).toBe(false);
			stale.click();
			expect(answerChat).not.toHaveBeenCalled();
			button(deny).click();
			expect(answerChat).toHaveBeenCalledExactlyOnceWith(expect.anything(), "next", {
				kind: "permission", allow: false,
			});
		});
	});

	it("keeps the opened change and reading position on Home until its request goes", () => {
		const data = model([session("diff-home", "blocked", {
			session_class: "chat_owned", agent_chat: true, approval_answer: false,
		})]);
		const key = homeRows(data).rows[0]!.row.key;
		const render = (waiting: boolean) => {
			const edit = {
				request_id: "edit", kind: "permission" as const, whole_with_files: true,
				files: [{ path: "a", change: "update", diff: "+one\n".repeat(40) }],
			};
			document.body.replaceChildren(renderHomeScreen(
				{ ...data, chatPending: { [key]: waiting ? [edit] : [] } },
				{ open: vi.fn(), pair: vi.fn(), settings: vi.fn(), refresh: vi.fn(), hold: vi.fn() },
			));
		};
		render(true);
		buttonIn(document.body, t("agentChat.files.showAll", { count: 40 })).click();
		document.querySelector(".home__body")!.scrollTop = 351;
		preserveHomeScroll(document.body, () => render(true));
		expect(document.querySelectorAll(".diff__row")).toHaveLength(40);
		// A screen reader reads on from the first line the press revealed.
		expect(document.activeElement).toBe(document.querySelectorAll(".diff__row")[12]);
		expect(document.querySelector(".home__body")!.scrollTop).toBe(351);
		render(false);
		render(true);
		expect(document.querySelectorAll(".diff__row")).toHaveLength(12);
	});

	it("gives the focus back to the same request's button", () => {
		vi.useFakeTimers();
		const asks = (id: string) => session(id, "blocked", { presentation: { approval } });
		const allow = (index: number) =>
			buttonIn(document.querySelectorAll(".needs-you__card")[index], t("home.needsYou.approve"));
		draw([asks("one"), asks("two")]);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		allow(1).focus();
		preserveHomeScroll(document.body, () => draw([asks("one"), asks("two")]));
		expect(document.activeElement).toBe(allow(1));
	});

	it("shows the agent and the approval it asks in its row, with Allow once and Deny", () => {
		vi.useFakeTimers();
		const { answerApproval, open } = draw([
			session("approve-me", "blocked", { presentation: { approval } }),
			session("ask-me", "input"),
		]);
		expect(waits()).toHaveLength(2);
		const first = document.querySelector('[data-needs-you="approve-me"]')!;
		expect(first.querySelector(".work-approval__agent")?.textContent).toBe("Agent approve-me");
		expect(first.querySelector(".work-approval__tag")?.textContent).toBe(
			t("agents.status.approvalRequired"),
		);
		expect(first.querySelector(".needs-you__ask")?.textContent).toBe(
			t("chat.approval.title", { tool: "Bash" }),
		);
		expect(first.querySelector(".needs-you__summary")?.textContent).toBe("cargo test -p dure");
		expect(first.querySelector(".needs-you__elsewhere")).toBeNull();
		// Allow once and Deny only: "don't ask again" stays with the chat and terminal.
		expect([...first.querySelectorAll("button")].map((button) => button.textContent)).toEqual([
			t("home.needsYou.open"),
			t("home.needsYou.deny"),
			t("home.needsYou.approve"),
		]);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		buttonIn(first, t("home.needsYou.approve")).click();
		buttonIn(first, t("home.needsYou.deny")).click();
		expect(answerApproval.mock.calls.map(([card, choice]) => [card.view.row.sessionId, choice])).toEqual([
			["approve-me", "approve"],
			["approve-me", "deny"],
		]);

		// A question is a row that waits, saying what for; a press opens the agent.
		expect(words("ask-me")).toBe(t("home.needsYou.input"));
		expect(row("ask-me").querySelector(".work-row__unread")?.getAttribute("aria-label")).toBe(
			t("work.waiting"),
		);
		pressRow("ask-me");
		expect(open).toHaveBeenCalledWith(expect.objectContaining({ kind: "hub", hubId: "qa-hub" }));
		expect(open.mock.calls[0][0].session.session_id).toBe("ask-me");
	});

	it("opens a chat-owned agent's approval on its chat, without the terminal's reason", () => {
		const { open, openTerminal } = draw([
			session("chat", "blocked", {
				session_class: "chat_owned",
				agent_chat: true,
				presentation: { approval: answeredElsewhere[0] },
			}),
		]);
		const card = document.querySelector('[data-needs-you="chat"]')!;
		expect(card.querySelector(".needs-you__elsewhere")).toBeNull();
		expect([...card.querySelectorAll("button")].map((button) => button.textContent)).toEqual([
			t("home.needsYou.open"),
		]);
		buttonIn(card, t("home.needsYou.open")).click();
		expect(open.mock.calls.map(([source]) => source.session.session_id)).toEqual(["chat"]);
		expect(openTerminal).not.toHaveBeenCalled();
	});

	it("shows an approval that is answered in the terminal without answers", () => {
		for (const elsewhere of answeredElsewhere) {
			const { open, openTerminal } = draw([
				session("asks", "blocked", { presentation: { approval: elsewhere } }),
			]);
			const card = document.querySelector(".needs-you__card")!;
			expect(card.querySelector(".needs-you__summary")?.textContent).toBe("cargo test -p dure");
			expect(card.querySelector(".needs-you__elsewhere")?.textContent).toBe(
				t("chat.approval.inTerminal"),
			);
			expect([...card.querySelectorAll("button")].map((button) => button.textContent)).toEqual([
				t("chat.openTerminal"),
			]);
			buttonIn(card, t("chat.openTerminal")).click();
			expect(openTerminal.mock.calls.map(([source]) => source.session.session_id)).toEqual(["asks"]);
			expect(open).not.toHaveBeenCalled();
		}
	});

	it("says what a card that takes Allow once leaves to the terminal, on a line that opens it", () => {
		vi.useFakeTimers();
		const asks = (toolName: string, summary: string) =>
			session("asks", "blocked", {
				presentation: {
					approval: {
						...approval,
						request: { ...approval.request, toolName, summary, whole: undefined },
					},
				},
			});
		for (const [toolName, summary, key] of [
			["Write", "/tmp/a.ts", "chat.approval.unshown.file_change"],
			["WebFetch", "https://example.com", "chat.approval.unshown.other"],
		]) {
			const { open, openTerminal, answerApproval } = draw([asks(toolName, summary)]);
			const card = document.querySelector(".needs-you__card")!;
			// Read before the answers; Open still leads to the agent.
			expect([...card.querySelectorAll("button")].map((button) => button.textContent)).toEqual([
				t(key),
				t("home.needsYou.open"),
				t("home.needsYou.deny"),
				t("home.needsYou.approve"),
			]);
			// The answers are held while the card is new; the line answers nothing.
			expect(buttonIn(card, t("home.needsYou.approve")).disabled).toBe(true);
			expect(buttonIn(card, t(key)).disabled).toBe(false);
			buttonIn(card, t(key)).click();
			expect(openTerminal.mock.calls.map(([source]) => source.session.session_id)).toEqual(["asks"]);
			expect(open).not.toHaveBeenCalled();
			expect(answerApproval).not.toHaveBeenCalled();
		}
	});

	it("says a dialog is open in the agent's terminal, and opens the agent on a press", () => {
		const { open } = draw([session("dialog", "input", { presentation: { terminalDialog: true } })]);
		expect(words("dialog")).toBe(t("home.needsYou.dialog"));
		pressRow("dialog");
		expect(open.mock.calls.map(([source]) => source.session.session_id)).toEqual(["dialog"]);
	});

	it("explains the long conversation choice and opens only its terminal on a route without answers", () => {
		const presentation = { terminalDialog: true, resumeChoice: "attention-9", rememberResume: true } as const;
		const { open, openTerminal, answerApproval } = draw([session("docs", "input", { presentation })]);
		const card = document.querySelector<HTMLElement>('[data-needs-you="docs"]')!;
		expect(card).not.toBeNull();
		expect(card.querySelector(".needs-you__ask")?.textContent).toBe(
			t("home.resumeChoice.question", { provider: PROVIDERS.claude.label }),
		);
		expect(card.querySelector(".needs-you__elsewhere")?.textContent).toBe(t("home.resumeChoice.effect"));
		expect(card.querySelector('input[type="checkbox"]')).toBeNull();
		expect([...card.querySelectorAll("button")].map((button) => button.textContent)).toEqual([
			t("home.resumeChoice.terminal"),
		]);
		buttonIn(card, t("home.resumeChoice.terminal")).click();
		expect(openTerminal.mock.calls.map(([source]) => source.session.session_id)).toEqual(["docs"]);
		expect(open).not.toHaveBeenCalled();
		expect(answerApproval).not.toHaveBeenCalled();

		draw([session("docs", "waiting")]);
		expect(document.querySelector('[data-needs-you="docs"]')).toBeNull();
		expect(waits()).toHaveLength(0);
	});

	it("offers only the choices the paired computer accepts", () => {
		for (const rememberResume of [undefined, false]) {
			draw([session("docs", "input", {
				question_answer: true,
				presentation: { terminalDialog: true, resumeChoice: "7", rememberResume },
			})]);
			const card = document.querySelector('[data-needs-you="docs"]')!;
			expect([...card.querySelectorAll("button")].map((button) => button.textContent)).toEqual([
				t("home.resumeChoice.summary"),
				...(rememberResume === undefined ? [] : [t("home.resumeChoice.full")]),
				t("home.resumeChoice.terminal"),
			]);
			expect(card.querySelector('input[type="checkbox"]')).toBeNull();
		}
	});

	it("keeps the check only on the same agent, terminal and resume menu across refreshes", () => {
		vi.useFakeTimers();
		const asks = (id: string, resumeChoice: string, epoch = "epoch") => session(id, "input", {
			question_answer: true,
			box_label: id === "one" ? "Office" : " ",
			terminal_epoch: epoch,
			presentation: { terminalDialog: true, resumeChoice, rememberResume: true },
		});
		const check = (id: string) =>
			document.querySelector<HTMLInputElement>(`[data-needs-you="${id}"] input[type="checkbox"]`)!;
		const { answerQuestion, openTerminal } = draw([asks("one", "7"), asks("two", "7")]);
		expect(document.querySelector('[data-needs-you="one"] :is(input, button)')).toBe(check("one"));
		for (const [id, computer] of [["one", "Office"], ["two", "QA Mac"]]) {
			expect(check(id).labels![0].textContent).toBe(t("home.resumeChoice.remember", {
				provider: PROVIDERS.claude.label, computer,
			}));
		}
		expect(check("one").disabled).toBe(true);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		check("one").focus();
		check("one").click();
		expect(openTerminal).not.toHaveBeenCalled();
		expect(answerQuestion).not.toHaveBeenCalled();
		preserveHomeScroll(document.body, () => draw([asks("one", "7"), asks("two", "7")]));
		expect(check("one").checked).toBe(true);
		expect(document.activeElement).toBe(check("one"));
		expect(check("two").checked).toBe(false);
		check("two").click();
		preserveHomeScroll(document.body, () => draw([asks("one", "8"), asks("two", "7", "next")]));
		expect(check("one").checked).toBe(false);
		expect(check("two").checked).toBe(false);
	});

	it("says how many messages unsent text holds", () => {
		draw([
			session("held", "input", { presentation: { heldPrompts: 6 } }),
			session("one", "input", { presentation: { heldPrompts: 1 } }),
		]);
		expect(words("held")).toBe(t("home.needsYou.heldPrompts.other", { n: 6 }));
		expect(words("one")).toBe(t("home.needsYou.heldPrompts.one"));
	});

	it("says the agent waits without inventing a request it was not given, and sends it to the terminal", () => {
		const { openTerminal } = draw([session("plan", "blocked")]);
		const card = document.querySelector('[data-needs-you="plan"]')!;
		// The head's badge says it once; no line under it says it again.
		expect(card.textContent).not.toContain(t("home.needsYou.approval"));
		expect(card.querySelector(".needs-you__ask")).toBeNull();
		expect(card.querySelector(".needs-you__elsewhere")?.textContent).toBe(
			t("chat.approval.inTerminal"),
		);
		expect([...card.querySelectorAll("button")].map((button) => button.textContent)).toEqual([
			t("chat.openTerminal"),
		]);
		buttonIn(card, t("chat.openTerminal")).click();
		expect(openTerminal.mock.calls.map(([source]) => source.session.session_id)).toEqual(["plan"]);
	});

	it("shows Open the terminal with the reason when the computer does not answer approvals", () => {
		draw([session("old", "blocked", { approval_answer: false, presentation: { approval } })]);
		const card = document.querySelector('[data-needs-you="old"]')!;
		expect(card.querySelector(".needs-you__elsewhere")?.textContent).toBe(
			t("chat.approval.inTerminal"),
		);
		expect([...card.querySelectorAll("button")].map((button) => button.textContent)).toEqual([
			t("chat.openTerminal"),
		]);
	});

	it("says why an agent stopped, and leads an exited one, found by Search, to its details instead of attaching", () => {
		const exit = (code: string) => ({ code, terminal_epoch: "epoch-gone", occurred_unix_ms: String(now) });
		const sessions = [
			session("broke", "error"),
			session("gone", "exited", { ready: false, terminal_epoch: "epoch-gone", failure: exit("provider_exited") }),
			session("ended", "exited", { ready: false, lifecycle: "exited" }),
		];
		draw(sessions);
		// The list leaves the ended ones out, as the desktop's does.
		expect(row("gone")).toBeNull();
		expect(row("ended")).toBeNull();
		const { open, info } = draw(sessions, {}, { query: "" });
		expect(row("gone").classList).not.toContain("work-row--waits");
		// One that ended with no word of why still says what happened, in the
		// word its hollow mark is named by, so the mark is not named again.
		expect(words("ended")).toBe(t("common.exited"));
		expect(row("ended").querySelector(".session-row__badge")?.getAttribute("aria-hidden")).toBe("true");
		expect(words("gone")).toBe(t("home.needsYou.unexpectedExit"));
		expect(words("broke")).toBe(t("agents.chat.lifecycle.turn_failed"));
		pressRow("broke");
		expect(open.mock.calls[0][0].session.session_id).toBe("broke");

		expect(words("gone")).toBe(t("home.needsYou.unexpectedExit"));
		expect(row("gone").querySelector(".work-row__unread")).toBeNull();
		pressRow("gone");
		expect(info).toHaveBeenCalledWith(expect.objectContaining({ sessionId: "gone" }));
		expect(open).toHaveBeenCalledTimes(1);

		draw(
			[
				session("signed-out", "exited", {
					ready: false,
					terminal_epoch: "epoch-gone",
					failure: exit("provider_exited_at_sign_in"),
				}),
			],
			{},
			{ query: "" },
		);
		expect(words("signed-out")).toBe(t("home.needsYou.signInExit"));
	});

	/** #2014: the person signs in again where the agent runs, so a server's
	 * agent names the server; one on the computer keeps the computer's words,
	 * and an exit that needs no sign-in reads the same on both. The name is
	 * kept whole with the letters joined to it, and nothing invisible rides
	 * along in the text a person copies. */
	it.each([
		["en", "Exited at sign-in. Sign in again on build-server-seoul-02", "build-server-seoul-02"],
		["ko", "로그인 화면에서 종료됨. build-server-seoul-02에서 다시 로그인하세요", "build-server-seoul-02에서"],
	] as const)("names the server an agent signs in again on, in %s", (language, words, whole) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		const exit = (code: string) => ({ code, terminal_epoch: "epoch-gone", occurred_unix_ms: String(now) });
		const onServer = (code: string): Partial<HubProbeSession> => ({
			ready: false,
			lifecycle: "exited",
			terminal_epoch: "epoch-gone",
			box_id: "build-box",
			box_label: "build-server-seoul-02",
			failure: exit(code),
		});
		try {
			draw([
				session("server-signed-out", "exited", onServer("provider_exited_at_sign_in")),
				session("server-crashed", "exited", onServer("provider_exited")),
				session("signed-out", "exited", {
					ready: false,
					terminal_epoch: "epoch-gone",
					failure: exit("provider_exited_at_sign_in"),
				}),
			], {}, { query: "" });
			const ask = (id: string) => row(id)?.querySelector(".work-row__words")?.textContent;
			expect(ask("server-signed-out")).toBe(words);
			for (const hidden of ["\u0000", "\u00a0", "\u2060", "\u200b"])
				expect(ask("server-signed-out")).not.toContain(hidden);
			const kept = (id: string) =>
				[...row(id).querySelectorAll(".text-whole")].map((node) => node.textContent);
			expect(kept("server-signed-out")).toEqual([whole]);
			expect(ask("server-crashed")).toBe(t("home.needsYou.unexpectedExit"));
			expect(kept("server-crashed")).toEqual([]);
			expect(ask("signed-out")).toBe(t("home.needsYou.signInExit"));
			expect(kept("signed-out")).toEqual([]);
		} finally {
			saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
		}
	});

	it("holds the buttons while an answer is out, names a refusal, and leaves once one landed", () => {
		const sessions = [session("approve-me", "blocked", { presentation: { approval } })];
		const key = needsYouKey(cardsOf(sessions)[0]);
		draw(sessions, { [key]: { attentionId: approval.attentionId, state: "sending" } });
		const card = document.querySelector(".needs-you__card")!;
		expect(buttonIn(card, t("home.needsYou.approve")).disabled).toBe(true);

		draw(sessions, {
			[key]: {
				attentionId: approval.attentionId,
				state: "failed",
				problem: "chat.approval.changed",
			},
		});
		expect(document.querySelector(".needs-you__problem")?.textContent).toBe(
			t("chat.approval.changed"),
		);

		draw(sessions, { [key]: { attentionId: approval.attentionId, state: "sent" } });
		expect(document.querySelector(".work-approval")).toBeNull();
	});
});

describe("answering from home", () => {
	const hub = { id: "qa-hub", box_label: "QA computer", endpoint: "qa", relay_offered: true };
	function probe(sessions: HubProbeSession[]): HubProbe {
		return {
			...hub,
			device_label: "QA phone",
			sessions,
			layout_note: null,
			direct_pairing: null,
			direct_pairing_error: null,
			unreachable: [],
			layout: {
				desktop_order: ["QA"],
				placements: Object.fromEntries(
					sessions.map((row, order) => [row.session_id, { desktop: "QA", project: "Dure", order }]),
				),
			},
		};
	}
	/** Microtasks and the biometric plugin's dynamic import, without moving the catalog clock. */
	async function settle(): Promise<void> {
		for (let i = 0; i < 5; i += 1) {
			await vi.dynamicImportSettled();
			for (let tick = 0; tick < 20; tick += 1) await Promise.resolve();
		}
	}
	let root: HTMLElement;
	let dispose: (() => void) | undefined;
	/** The native side's channel for alert taps and actions. */
	let activate: ((activation: PushActivation) => void) | undefined;
	const waiting = session("approve-me", "blocked", { presentation: { approval } });
	const card = () => root.querySelector('[data-needs-you="approve-me"]');
	const press = (label: string) => {
		const found = [...(card()?.querySelectorAll("button") ?? [])].find(
			(button) => button.textContent === label,
		);
		if (!found) throw new Error(`Missing ${label}: ${root.textContent}`);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		found.click();
	};

	beforeEach(() => {
		vi.useFakeTimers();
		vi.clearAllMocks();
		localStorage.clear();
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, approvalBiometric: true });
		Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
		native.hubList.mockResolvedValue([hub]);
		native.hubLayouts.mockResolvedValue({});
		native.listServers.mockResolvedValue({ version: 3, servers: [] });
		native.takeSessionCensus.mockResolvedValue([]);
		native.hubOpen.mockResolvedValue(probe([waiting]));
		native.hubAgentApprovalAnswer.mockResolvedValue({ state: "written_to_pty", record_id: "r" });
		biometric.authenticate.mockResolvedValue(undefined);
		native.pushAlertActions.mockResolvedValue(undefined);
		native.pushActivations.mockImplementation(async (listener: (activation: PushActivation) => void) => {
			activate = listener;
		});
		activate = undefined;
		root = document.createElement("div");
		document.body.replaceChildren(root);
	});
	afterEach(() => {
		dispose?.();
		dispose = undefined;
		root.remove();
		vi.useRealTimers();
	});

	it("answers past Face ID with the exact approval, then the card leaves as the agent moves on", async () => {
		dispose = startApp(root);
		await settle();
		expect(card()).not.toBeNull();

		press(t("home.needsYou.approve"));
		await settle();
		expect(biometric.authenticate).toHaveBeenCalledTimes(1);
		expect(native.hubAgentApprovalAnswer).toHaveBeenCalledWith(
			"qa-hub",
			{ boxId: "this-laptop", workspaceId: "qa", sessionId: "approve-me" },
			"epoch-approve-me",
			"attention-7",
			"approve",
			{ scope: "once" },
		);
		// Landed: gone at once, and the agent's next catalog read keeps it gone.
		expect(card()).toBeNull();
		native.hubOpen.mockResolvedValue(probe([session("approve-me", "working")]));
		await vi.advanceTimersByTimeAsync(2_000);
		expect(root.querySelector(".work-approval")).toBeNull();
		expect(root.querySelector('[data-session-id="approve-me"]')).not.toBeNull();
	});

	it("asks for Face ID and answers for each of two agents whose approvals count to the same id", async () => {
		native.hubOpen.mockResolvedValue(
			probe([waiting, session("approve-too", "blocked", { presentation: { approval } })]),
		);
		dispose = startApp(root);
		await settle();
		press(t("home.needsYou.approve"));
		await settle();
		expect(card()).toBeNull();
		const other = root.querySelector('[data-needs-you="approve-too"]');
		expect(other).not.toBeNull();

		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		buttonIn(other!, t("home.needsYou.deny")).click();
		await settle();
		expect(biometric.authenticate).toHaveBeenCalledTimes(2);
		expect(native.hubAgentApprovalAnswer.mock.calls.map((call) => [call[1].sessionId, call[4]])).toEqual([
			["approve-me", "approve"],
			["approve-too", "deny"],
		]);
	});

	it("sends nothing when the sheet is cancelled, and says so", async () => {
		biometric.authenticate.mockRejectedValue("userCancel");
		dispose = startApp(root);
		await settle();

		press(t("home.needsYou.deny"));
		await settle();
		expect(native.hubAgentApprovalAnswer).not.toHaveBeenCalled();
		expect(root.querySelector(".toast--destructive")?.textContent).toBe(
			t("approval.biometricCancelled"),
		);
		// Still waiting, and answerable again.
		expect(card()).not.toBeNull();
	});

	/** #625: the alert's actions mirror the sheet's preference and the app's copy. */
	it("registers the alert's Allow once, Deny and Reply with the approval preference and their copy", async () => {
		dispose = startApp(root);
		await settle();
		expect(native.pushAlertActions).toHaveBeenCalledWith({
			ownerCheck: true,
			details: true,
			approve: t("home.needsYou.approve"),
			deny: t("home.needsYou.deny"),
			more: t("notifications.push.approvalMore"),
			failed: t("notifications.push.answer.failed"),
			gone: t("notifications.push.answer.gone"),
			unconfirmed: t("agentChat.uncertain"),
			turnFailed: t("notifications.push.turnFailed"),
			deliveryUnconfirmed: t("work.conversations.deliveryUnconfirmed"),
			reply: t("home.needsYou.reply"),
			send: t("chat.composer.send"),
			placeholder: t("chat.composer.placeholder"),
			replyFailed: t("notifications.push.reply.failed"),
			answerFailed: t("notifications.push.message.failed"),
			via: t("notifications.push.messageVia"),
			summaryOne: t("notifications.push.summaryOne"),
			summaryMany: t("notifications.push.summaryMany"),
			stoppedAgents: t("notifications.push.stoppedAgents"),
			serverCommandTitle: t("notifications.push.serverCommandTitle"),
			limit: limitAlertCopy(),
		});
		// The extension puts the server's name in, so each line keeps its slot.
		expect(t("notifications.push.messageVia")).toContain("{server}");
		expect(t("notifications.push.serverCommandTitle")).toContain("{server}");
		expect(t("notifications.push.summaryMany")).toContain("{count}");
	});

	/** #3572: the first start after the update turns the setting on, and the alert's actions with it. */
	it("registers the owner check for a phone whose saved settings predate the default", async () => {
		const { approvalBiometric: _, ...rest } = DEFAULT_SETTINGS_PREFERENCES;
		localStorage.setItem("hebbian.settings.v1", JSON.stringify({ ...rest, approvalBiometric: false }));
		dispose = startApp(root);
		await settle();
		expect(native.pushAlertActions).toHaveBeenLastCalledWith(expect.objectContaining({ ownerCheck: true }));
	});

	/** #625: with Face ID on, an alert's action opens the app and answers past the sheet. */
	it("answers an alert's Allow once through the card's path, past Face ID", async () => {
		dispose = startApp(root);
		await settle();
		activate?.({
			hub: "qa-hub",
			sessionId: "approve-me",
			answer: { choice: "approve", attentionId: "attention-7", terminalEpoch: "epoch-approve-me", shown: "Bash: cargo test -p dure" },
		});
		await settle();
		expect(biometric.authenticate).toHaveBeenCalledTimes(1);
		expect(native.hubAgentApprovalAnswer).toHaveBeenCalledWith(
			"qa-hub",
			{ boxId: "this-laptop", workspaceId: "qa", sessionId: "approve-me" },
			"epoch-approve-me",
			"attention-7",
			"approve",
			{ scope: "once" },
		);
		expect(card()).toBeNull();
	});

	/** #3089: the Work list stands every agent, whatever Space the computer's sidebar seats it in, so an alert answers one it seats nowhere too. */
	it("answers an alert's Allow once for an agent no Space on the computer seats", async () => {
		native.hubOpen.mockResolvedValue({
			...probe([waiting, session("seated", "working")]),
			layout: { desktop_order: ["QA"], placements: { seated: { desktop: "QA", project: "Dure", order: 0 } } },
		});
		dispose = startApp(root);
		await settle();
		expect(card()).not.toBeNull();
		activate?.({
			hub: "qa-hub",
			sessionId: "approve-me",
			answer: { choice: "approve", attentionId: "attention-7", terminalEpoch: "epoch-approve-me", shown: "Bash: cargo test -p dure" },
		});
		await settle();
		expect(root.textContent).not.toContain(t("notifications.push.answer.gone"));
		expect(native.hubAgentApprovalAnswer).toHaveBeenCalledWith(
			"qa-hub",
			{ boxId: "this-laptop", workspaceId: "qa", sessionId: "approve-me" },
			"epoch-approve-me",
			"attention-7",
			"approve",
			{ scope: "once" },
		);
	});

	it("opens the agent instead when the alert's Allow once did not say the whole request", async () => {
		// The agent is being opened; how that ends is not this test's.
		native.attachHubSession.mockReturnValueOnce(new Promise(() => {}));
		dispose = startApp(root);
		await settle();
		activate?.({
			hub: "qa-hub",
			sessionId: "approve-me",
			answer: {
				choice: "approve",
				attentionId: "attention-7",
				terminalEpoch: "epoch-approve-me",
				shown: "An agent is waiting for your approval.",
			},
		});
		await settle();
		expect(biometric.authenticate).not.toHaveBeenCalled();
		expect(native.hubAgentApprovalAnswer).not.toHaveBeenCalled();
		expect(root.textContent).not.toContain(t("notifications.push.answer.gone"));
		expect(native.attachHubSession).toHaveBeenCalledTimes(1);
	});

	it("answers nothing for an alert whose approval was replaced, or that another computer raised, and says so", async () => {
		dispose = startApp(root);
		await settle();
		const reads = native.hubOpen.mock.calls.length;
		for (const [hub, answer] of [
			["qa-hub", { choice: "approve", attentionId: "attention-6", terminalEpoch: "epoch-approve-me", shown: "Bash: cargo test -p dure" }],
			["qa-hub", { choice: "deny", attentionId: "attention-6", terminalEpoch: "epoch-approve-me", shown: "Bash: cargo test -p dure" }],
			["qa-hub", { choice: "deny", attentionId: "attention-7", terminalEpoch: "epoch-earlier", shown: "Bash: cargo test -p dure" }],
			// The very approval, but the alert came from another computer.
			["other-hub", { choice: "deny", attentionId: "attention-7", terminalEpoch: "epoch-approve-me", shown: "Bash: cargo test -p dure" }],
		] as const) {
			activate?.({ hub, sessionId: "approve-me", answer });
			await settle();
		}
		// Each press read the list once more before giving up, from the Hubs
		// only: the phone's direct census ran once, at startup.
		expect(native.hubOpen.mock.calls.length).toBe(reads + 4);
		expect(native.takeSessionCensus).toHaveBeenCalledTimes(1);
		expect(biometric.authenticate).not.toHaveBeenCalled();
		expect(native.hubAgentApprovalAnswer).not.toHaveBeenCalled();
		expect(root.textContent).toContain(t("notifications.push.answer.gone"));
		expect(card()).not.toBeNull();
	});

	it("keeps the card with the reason when the computer refuses the answer", async () => {
		native.hubAgentApprovalAnswer.mockResolvedValue({ state: "refused", code: "attention_changed" });
		dispose = startApp(root);
		await settle();

		press(t("home.needsYou.deny"));
		await settle();
		expect(native.hubAgentApprovalAnswer).toHaveBeenCalledWith(
			"qa-hub",
			expect.anything(),
			"epoch-approve-me",
			"attention-7",
			"deny",
			undefined,
		);
		expect(card()?.querySelector(".needs-you__problem")?.textContent).toBe(
			t("chat.approval.changed"),
		);
	});

	describe("the long conversation choice", () => {
		beforeEach(() => {
			native.hubOpen.mockResolvedValue(probe([session("approve-me", "input", {
				question_answer: true,
				presentation: { terminalDialog: true, resumeChoice: "resume-7", rememberResume: true },
			})]));
		});

		const remember = () => card()!.querySelector<HTMLInputElement>('input[type="checkbox"]')!;

		it.each([
			["summary", false, "Resume from summary"],
			["full", false, "Resume full session as-is"],
			["summary", true, "Always resume from summary"],
			["full", true, "Always resume full session as-is"],
		] as const)("sends %s (remember %s) past Face ID for this terminal and attention", async (choice, always, option) => {
			native.hubAgentQuestionAnswer.mockResolvedValue({ state: "written_to_pty" });
			dispose = startApp(root);
			await settle();
			expect([...card()!.querySelectorAll("button")].map((button) => button.textContent)).toEqual([
				t("home.resumeChoice.summary"), t("home.resumeChoice.full"), t("home.resumeChoice.terminal"),
			]);
			expect(remember().checked).toBe(false);
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			if (always) remember().labels![0].click();
			expect(remember().checked).toBe(always);
			expect(biometric.authenticate).not.toHaveBeenCalled();
			expect(native.hubAgentQuestionAnswer).not.toHaveBeenCalled();
			press(t(`home.resumeChoice.${choice}`));
			await settle();
			expect(biometric.authenticate).toHaveBeenCalledOnce();
			expect(native.hubAgentQuestionAnswer.mock.calls).toEqual([[
				"qa-hub",
				{ boxId: "this-laptop", workspaceId: "qa", sessionId: "approve-me" },
				"epoch-approve-me", "resume-7", "Resume this long conversation?", option,
			]]);
			expect(native.attachHubSession).not.toHaveBeenCalled();
			expect(card()).toBeNull();
		});

		it("sends no saved choice if the owner cancels", async () => {
			biometric.authenticate.mockRejectedValue("userCancel");
			dispose = startApp(root);
			await settle();
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			remember().click();
			press(t("home.resumeChoice.full"));
			await settle();
			expect(biometric.authenticate).toHaveBeenCalledOnce();
			expect(native.hubAgentQuestionAnswer).not.toHaveBeenCalled();
			expect(native.attachHubSession).not.toHaveBeenCalled();
		});

		it("leaves only the terminal when an answer was not confirmed", async () => {
			native.hubAgentQuestionAnswer.mockResolvedValue({ state: "unknown" });
			dispose = startApp(root);
			await settle();
			press(t("home.resumeChoice.full"));
			await settle();
			expect(card()?.querySelector(".needs-you__problem")?.textContent).toBe(t("chat.approval.unconfirmed"));
			expect(remember()).toBeNull();
			expect([...card()!.querySelectorAll("button")].map((button) => button.textContent)).toEqual([
				t("home.resumeChoice.terminal"),
			]);
			expect(native.hubAgentQuestionAnswer).toHaveBeenCalledOnce();
		});

		it("keeps a refused phone on the card and says how to allow answers", async () => {
			native.hubAgentQuestionAnswer.mockResolvedValue({ state: "refused", code: "phone_not_allowed" });
			dispose = startApp(root);
			await settle();
			press(t("home.resumeChoice.summary"));
			await settle();
			expect(native.attachHubSession).not.toHaveBeenCalled();
			expect(card()?.querySelector(".needs-you__problem")?.textContent).toBe(t("answer.phoneNotAllowed"));
		});

		it("opens the terminal without a second answer when the menu or cursor moved", async () => {
			native.hubAgentQuestionAnswer.mockResolvedValue({ state: "refused", code: "attention_changed" });
			native.attachHubSession.mockReturnValueOnce(new Promise(() => {}));
			dispose = startApp(root);
			await settle();
			press(t("home.resumeChoice.summary"));
			await settle();
			expect(native.hubAgentQuestionAnswer).toHaveBeenCalledOnce();
			expect(native.attachHubSession).toHaveBeenCalledOnce();
		});
	});

	describe("a terminal agent's question (#2011)", () => {
		const asking = (id: string) => session(id, "input", { question_answer: true, presentation: { question } });
		beforeEach(() => {
			native.hubOpen.mockResolvedValue(probe([asking("approve-me")]));
			native.hubAgentQuestionAnswer.mockResolvedValue({ state: "written_to_pty", record_id: "r" });
		});

		it("shows the whole question, answers past Face ID with the option's label, then the card leaves", async () => {
			dispose = startApp(root);
			await settle();
			expect(card()?.querySelector(".needs-you__header")?.textContent).toBe("Database");
			expect(card()?.querySelector(".needs-you__ask")?.textContent).toBe("Which database should it use?");
			expect([...card()!.querySelectorAll(".needs-you__option")].map((option) => option.textContent)).toEqual([
				"SQLiteOne file",
				"Postgres",
			]);

			press("Postgres");
			await settle();
			expect(biometric.authenticate).toHaveBeenCalledTimes(1);
			expect(native.hubAgentQuestionAnswer.mock.calls).toEqual([
				[
					"qa-hub",
					{ boxId: "this-laptop", workspaceId: "qa", sessionId: "approve-me" },
					"epoch-approve-me",
					"attention-8",
					"Which database should it use?",
					"Postgres",
				],
			]);
			expect(native.hubAgentApprovalAnswer).not.toHaveBeenCalled();
			expect(card()).toBeNull();
		});

		it("sends one answer while it is on its way, and none when the sheet is cancelled", async () => {
			native.hubAgentQuestionAnswer.mockReturnValue(new Promise(() => {}));
			biometric.authenticate.mockRejectedValueOnce("userCancel");
			dispose = startApp(root);
			await settle();
			press("Postgres");
			await settle();
			expect(native.hubAgentQuestionAnswer).not.toHaveBeenCalled();

			press("Postgres");
			await settle();
			const options = [...card()!.querySelectorAll<HTMLButtonElement>(".needs-you__option")];
			expect(options.every((option) => option.disabled)).toBe(true);
			for (const option of options) option.click();
			await settle();
			expect(native.hubAgentQuestionAnswer).toHaveBeenCalledTimes(1);
		});

		it("asks for Face ID for each of two agents whose questions count to the same id", async () => {
			native.hubOpen.mockResolvedValue(probe([asking("approve-me"), asking("ask-too")]));
			dispose = startApp(root);
			await settle();
			press("Postgres");
			await settle();
			const other = root.querySelector('[data-needs-you="ask-too"]')!;
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			buttonIn(other, "Postgres").click();
			await settle();
			expect(biometric.authenticate).toHaveBeenCalledTimes(2);
			expect(native.hubAgentQuestionAnswer.mock.calls.map((call) => call[1].sessionId)).toEqual(["approve-me", "ask-too"]);
		});

		it("keeps the card with the reason when the computer refuses the answer", async () => {
			native.hubAgentQuestionAnswer.mockResolvedValue({ state: "refused", code: "attention_changed" });
			dispose = startApp(root);
			await settle();
			press("Postgres");
			await settle();
			expect(card()?.querySelector(".needs-you__problem")?.textContent).toBe(t("chat.approval.changed"));
			expect(buttonIn(card()!, "Postgres").disabled).toBe(false);
		});
	});

	describe("chat-owned agent requests on Home (#2471)", () => {
		const chatSession = (id: string, displayState: "blocked" | "input", patch: Partial<HubProbeSession> = {}) =>
			session(id, displayState, {
				session_class: "chat_owned",
				agent_chat: true,
				approval_answer: false,
				...patch,
			});
		const chatTimeline = (pending: unknown[]) => ({
			outcome: "timeline",
			timeline: {
				provider_id: "claude",
				items: [],
				older: null,
				history_complete: true,
				latest: 1,
				turn: null,
				live_text: null,
				pending,
				queued: [],
			},
		});
		const chatCard = (id: string) => root.querySelector(`[data-needs-you="${id}"]`);
		const pressIn = (id: string, label: string) => {
			const el = chatCard(id);
			if (!el) throw new Error(`Missing card ${id}`);
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			buttonIn(el, label).click();
		};

		const pressChat = (sessionId: string, allow = true) => activate?.({
			hub: "qa-hub", sessionId, chatAnswer: {
				approval: { interactionSessionId: "chat-1", requestId: "req-1" },
				choice: allow ? "approve" : "deny",
				category: allow ? "dure.chat.request.whole" : "dure.chat.request",
				shown: allow ? "ls" : "generic",
			},
		});

		it.each(["gone", "failed"] as const)("opens the agent before checking a Chat press and stays there when it is %s", async (why) => {
			native.hubOpen.mockResolvedValue(probe([chatSession("chat-approve", "blocked")]));
			native.hubAgentChatTimeline.mockResolvedValue(chatTimeline([]));
			let finish!: () => void;
			native.prepareChatAlert.mockImplementationOnce(() => new Promise((resolve, reject) => {
				finish = () => why === "gone" ? resolve(null) : reject("offline");
			}));
			dispose = startApp(root);
			await settle();
			pressChat("chat-approve");
			await settle();
			expect(root.querySelector(".chat")).not.toBeNull();
			expect(native.prepareChatAlert).toHaveBeenCalledOnce();
			finish();
			await settle();
			expect(root.querySelector(".chat")).not.toBeNull();
			expect(root.textContent).toContain(t(`notifications.push.answer.${why}`));
			expect(biometric.authenticate).not.toHaveBeenCalled();
			expect(native.hubAgentChatAction).not.toHaveBeenCalled();
		});

		it.each([false, true])("does not answer when the Chat alert's computer is gone or the box changed (%s)", async (changed) => {
			native.hubOpen.mockResolvedValue(probe(changed ? [chatSession("absent", "blocked", { box_id: "other" })] : []));
			native.hubAgentChatTimeline.mockResolvedValue(chatTimeline([]));
			dispose = startApp(root);
			await settle();
			native.prepareChatAlert.mockResolvedValue({
				boxId: "this-laptop", agentId: "absent", kind: "answer", requestId: "req-1", actionId: "alert-1",
				expectedInteractionSessionId: "chat-1", answer: { kind: "permission", allow: false },
			});
			pressChat("absent", false);
			await settle();
			expect(native.hubAgentChatAction).not.toHaveBeenCalled();
			expect(biometric.authenticate).not.toHaveBeenCalled();
			expect(root.textContent).toContain(t("notifications.push.answer.gone"));
		});
		it.each([
			[true, true], [true, false], [false, true], [false, false],
		])("answers the Chat alert only after Face ID (allow %s, passed %s)", async (allow, passed) => {
			native.hubOpen.mockResolvedValue(probe([chatSession("chat-approve", "blocked")]));
			native.hubAgentChatTimeline.mockResolvedValue(chatTimeline([
				{ request_id: "req-1", kind: "permission", summary: "ls", whole: true },
			]));
			native.hubAgentChatAction.mockResolvedValue({ state: "done" });
			if (!passed) biometric.authenticate.mockRejectedValueOnce("userCancel");
			dispose = startApp(root);
			await settle();
			const action = {
				kind: "answer", requestId: "req-1", actionId: "press-1", expectedInteractionSessionId: "chat-1",
				answer: { kind: "permission", allow, ...(allow && { shown: { scope: "once" } }) },
			} as const;
			const target = { boxId: "this-laptop", agentId: "chat-approve" };
			native.prepareChatAlert.mockResolvedValue({ ...target, ...action });
			pressChat(target.agentId, allow);
			await settle();
			expect(biometric.authenticate).toHaveBeenCalledTimes(1);
			expect(native.hubAgentChatAction.mock.calls).toEqual(passed ? [["qa-hub", target, action]] : []);
			expect(native.hubAgentApprovalAnswer).not.toHaveBeenCalled();
		});

		it("shows a whole permission request, answers past Face ID, and leaves once it lands", async () => {
			native.hubOpen.mockResolvedValue(probe([chatSession("chat-approve", "blocked")]));
			native.hubAgentChatTimeline.mockResolvedValue(
				chatTimeline([
					{
						request_id: "req-1",
						kind: "permission",
						tool_name: "Bash",
						summary: "pnpm test",
						whole: true,
					},
				]),
			);
			native.hubAgentChatAction.mockResolvedValue({ state: "done" });

			dispose = startApp(root);
			await settle();

			const el = chatCard("chat-approve")!;
			expect(el.textContent).toContain(t("agentChat.permission.named", { tool: "Bash" }));
			expect(el.querySelector(".needs-you__summary")?.textContent).toBe("pnpm test");
			expect([...el.querySelectorAll("button")].map((b) => b.textContent)).toEqual([
				t("home.needsYou.open"),
				t("agentChat.permission.deny"),
				t("agentChat.permission.allow"),
			]);

			pressIn("chat-approve", t("agentChat.permission.allow"));
			await settle();

			expect(biometric.authenticate).toHaveBeenCalledTimes(1);
			expect(native.hubAgentChatAction).toHaveBeenCalledWith(
				"qa-hub",
				{ boxId: "this-laptop", agentId: "chat-approve" },
				expect.objectContaining({
					kind: "answer",
					requestId: "req-1",
					answer: { kind: "permission", allow: true, shown: { scope: "once" } },
				}),
			);
			expect(chatCard("chat-approve")).toBeNull();
			native.hubOpen.mockResolvedValue(probe([chatSession("chat-approve", "blocked", { presentation: { displayState: "working" as never } })]));
			await vi.advanceTimersByTimeAsync(2_000);
			expect(root.querySelector(".work-approval")).toBeNull();
		});

		it("offers Allow for this turn where that is what the computer grants", async () => {
			native.hubOpen.mockResolvedValue(probe([chatSession("chat-turn", "blocked")]));
			native.hubAgentChatTimeline.mockResolvedValue(
				chatTimeline([
					{ request_id: "req-t", kind: "permission", tool_name: "Bash", summary: "pnpm test", whole: true, allow_scope: "turn" },
				]),
			);
			native.hubAgentChatAction.mockResolvedValue({ state: "done" });
			dispose = startApp(root);
			await settle();
			pressIn("chat-turn", t("agentChat.permission.allowForTurn"));
			await settle();
			expect(biometric.authenticate).toHaveBeenCalledTimes(1);
			expect(native.hubAgentChatAction.mock.calls[0][2]).toMatchObject({
				answer: { kind: "permission", allow: true, shown: { scope: "turn" } },
			});
		});

		it("hides Allow on a non-whole permission request and sends nothing when Face ID is cancelled", async () => {
			biometric.authenticate.mockRejectedValueOnce("userCancel");
			native.hubOpen.mockResolvedValue(probe([chatSession("chat-partial", "blocked")]));
			native.hubAgentChatTimeline.mockResolvedValue(
				chatTimeline([
					{
						request_id: "req-2",
						kind: "permission",
						tool_name: "Bash",
						summary: "rm -rf /tmp/build",
						whole: false,
					},
				]),
			);

			dispose = startApp(root);
			await settle();

			const el = chatCard("chat-partial")!;
			expect(el.textContent).toContain(t("agentChat.permission.hint"));
			expect([...el.querySelectorAll("button")].map((b) => b.textContent)).toEqual([
				t("home.needsYou.open"),
				t("agentChat.permission.deny"),
			]);

			pressIn("chat-partial", t("agentChat.permission.deny"));
			await settle();
			expect(native.hubAgentChatAction).not.toHaveBeenCalled();
			expect(root.querySelector(".toast--destructive")?.textContent).toBe(t("approval.biometricCancelled"));
			expect(chatCard("chat-partial")).not.toBeNull();
		});

		it("answers for all lines on Home only after opening the folded change", async () => {
			native.hubOpen.mockResolvedValue(probe([chatSession("edit", "blocked")]));
			native.hubAgentChatTimeline.mockResolvedValue(chatTimeline([{
				request_id: "edit", kind: "permission", whole_with_files: true,
				files: [{ path: "/notes", change: "add", outside_workspace: true, diff: "+note\n".repeat(13) }],
			}]));
			native.hubAgentChatAction.mockResolvedValue({ state: "done" });
			dispose = startApp(root);
			await settle();
			expect(chatCard("edit")?.querySelectorAll(".diff__row")).toHaveLength(12);
			expect(chatCard("edit")?.textContent).not.toContain(t("agentChat.permission.allow"));
			pressIn("edit", "Show all changes");
			buttonIn(chatCard("edit")!, t("agentChat.permission.allow")).click();
			expect(biometric.authenticate).not.toHaveBeenCalled();
			expect(native.hubAgentChatAction).not.toHaveBeenCalled();
			pressIn("edit", t("agentChat.permission.allow"));
			await settle();
			expect(native.hubAgentChatAction.mock.calls[0][2]).toMatchObject({
				answer: { shown: { scope: "once", files: true, diffs: true } },
			});
		});

		it("shows outside files and sends shown.files when whole_with_files holds", async () => {
			native.hubOpen.mockResolvedValue(probe([chatSession("chat-files", "blocked")]));
			native.hubAgentChatTimeline.mockResolvedValue(
				chatTimeline([
					{
						request_id: "req-files",
						kind: "permission",
						summary: "[]",
						whole_with_files: true,
						files: [{ path: "/Users/you/notes/today.md", change: "add", outside_workspace: true }],
					},
				]),
			);
			native.hubAgentChatAction.mockResolvedValue({ state: "done" });

			dispose = startApp(root);
			await settle();

			const el = chatCard("chat-files")!;
			expect(el.textContent).toContain(t("agentChat.permission.files"));
			expect(el.textContent).toContain("/Users/you/notes/today.md");
			pressIn("chat-files", t("agentChat.permission.allow"));
			await settle();

			expect(native.hubAgentChatAction).toHaveBeenCalledWith(
				"qa-hub",
				{ boxId: "this-laptop", agentId: "chat-files" },
				expect.objectContaining({
					requestId: "req-files",
					answer: { kind: "permission", allow: true, shown: { scope: "once", files: true } },
				}),
			);
		});

		it("answers a single-choice question in place without Face ID, and keeps other shapes as rows that open chat", async () => {
			native.hubOpen.mockResolvedValue(
				probe([chatSession("chat-q1", "input"), chatSession("chat-multi", "input")]),
			);
			native.hubAgentChatTimeline.mockImplementation(async (_hub: string, target: { agentId: string }) =>
				chatTimeline(
					target.agentId === "chat-q1"
						? [
								{
									request_id: "q-1",
									kind: "question",
									questions: [
										{
											id: "db",
											header: "Storage",
											question: "Which database?",
											options: [{ label: "SQLite" }, { label: "Postgres" }],
											multi_select: false,
											allow_other: true,
											is_secret: false,
										},
									],
								},
							]
						: [
								{
									request_id: "q-multi",
									kind: "question",
									questions: [
										{
											id: "checks",
											question: "Which checks?",
											options: [{ label: "Lint" }, { label: "Tests" }],
											multi_select: true,
											allow_other: false,
											is_secret: false,
										},
									],
								},
							],
				),
			);
			native.hubAgentChatAction.mockResolvedValue({ state: "done" });

			dispose = startApp(root);
			await settle();

			const single = chatCard("chat-q1")!;
			expect(single.querySelector(".work-approval__tag")?.textContent).toBe(t("agents.status.awaitingInput"));
			expect(single.querySelector(".needs-you__header")?.textContent).toBe("Storage");
			expect(single.querySelector(".needs-you__ask")?.textContent).toBe("Which database?");
			expect([...single.querySelectorAll("button")].map((b) => b.textContent)).toEqual([
				"SQLite",
				"Postgres",
				t("home.needsYou.open"),
			]);

			// Multi-select question stays a normal waiting row that opens the chat.
			expect(chatCard("chat-multi")).toBeNull();
			expect(root.querySelector('[data-session-id="chat-multi"]')?.textContent).toContain(t("home.needsYou.input"));

			pressIn("chat-q1", "Postgres");
			await settle();

			expect(biometric.authenticate).not.toHaveBeenCalled();
			expect(native.hubAgentChatAction).toHaveBeenCalledWith(
				"qa-hub",
				{ boxId: "this-laptop", agentId: "chat-q1" },
				expect.objectContaining({
					kind: "answer",
					requestId: "q-1",
					answer: { kind: "question", answers: { db: "Postgres" } },
				}),
			);
			expect(chatCard("chat-q1")).toBeNull();
		});

		it("keeps the card with the refusal reason in both en and ko when the computer refuses", async () => {
			saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko", approvalBiometric: false });
			native.hubOpen.mockResolvedValue(probe([chatSession("chat-refused", "blocked")]));
			native.hubAgentChatTimeline.mockResolvedValue(
				chatTimeline([
					{
						request_id: "req-r",
						kind: "permission",
						tool_name: "Bash",
						summary: "npm publish",
						whole: true,
					},
				]),
			);
			native.hubAgentChatAction.mockResolvedValue({
				state: "refused",
				code: "rejected",
				reason: "answer_on_computer",
			});

			try {
				dispose = startApp(root);
				await settle();

				pressIn("chat-refused", t("agentChat.permission.allow"));
				await settle();

				const card = chatCard("chat-refused")!;
				const problem = card.querySelector(".needs-you__problem");
				expect(problem?.getAttribute("role")).toBe("alert");
				expect(problem?.textContent).toBe(t("agentChat.refused.answerOnComputer"));
				// Allow is dropped after answer_on_computer; Open and Deny stay (#3560).
				expect([...card.querySelectorAll("button")].map((button) => button.textContent)).toEqual([
					t("home.needsYou.open"),
					t("agentChat.permission.deny"),
				]);
			} finally {
				saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
			}
		});

		it("shows option descriptions whole on the Needs you question card without hover (#3560)", async () => {
			native.hubOpen.mockResolvedValue(probe([chatSession("chat-qdesc", "input")]));
			native.hubAgentChatTimeline.mockResolvedValue(
				chatTimeline([
					{
						request_id: "q-desc",
						kind: "question",
						questions: [
							{
								id: "strategy",
								question: "How should we migrate?",
								options: [
									{ label: "In place", description: "Update existing rows without downtime." },
									{ label: "Backfill", description: "Write into a shadow table, then swap." },
								],
								multi_select: false,
								allow_other: false,
								is_secret: false,
							},
						],
					},
				]),
			);
			native.hubAgentChatAction.mockResolvedValue({ state: "done" });

			dispose = startApp(root);
			await settle();

			const card = chatCard("chat-qdesc")!;
			expect(card.querySelector(".needs-you__options")?.classList.contains("needs-you__options--described")).toBe(true);
			const optionButtons = [...card.querySelectorAll<HTMLButtonElement>(".needs-you__option")];
			expect(optionButtons).toHaveLength(2);
			expect(optionButtons.map((button) => button.title)).toEqual(["", ""]);
			expect(optionButtons.map((button) => button.querySelector(".needs-you__option-label")?.textContent)).toEqual([
				"In place",
				"Backfill",
			]);
			expect(
				optionButtons.map((button) => button.querySelector(".needs-you__option-description")?.textContent),
			).toEqual(["Update existing rows without downtime.", "Write into a shadow table, then swap."]);

			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			optionButtons[1].click();
			await settle();
			expect(native.hubAgentChatAction).toHaveBeenCalledWith(
				"qa-hub",
				{ boxId: "this-laptop", agentId: "chat-qdesc" },
				expect.objectContaining({
					requestId: "q-desc",
					answer: { kind: "question", answers: { strategy: "Backfill" } },
				}),
			);
		});
	});

	describe("tapping a Needs you card and styling Open as a button (#3573)", () => {
		it("expands a change on Work without opening the chat", () => {
			const hub = { hubId: "qa-hub", hubLabel: "QA", reachable: true, sessions: [
				session("edit", "blocked", { session_class: "chat_owned", agent_chat: true, approval_answer: false }),
			] };
			const input = { census: [], hubs: [hub], layout: { desktop_order: [], placements: {} } };
			const key = homeRows(input).rows[0]!.row.key;
			const { list } = projectWork({ ...input, chatPending: { [key]: [{
				request_id: "edit", kind: "permission", whole_with_files: true,
				files: [{ path: "a", change: "add", diff: "+one\n".repeat(13) }],
			}] } });
			const open = vi.fn();
			document.body.replaceChildren(...renderWorkList({ list, now, approvalAnswers: {} }, { open, answerChat: vi.fn() }));
			expect(document.querySelectorAll(".diff__row")).toHaveLength(12);
			buttonIn(document.body, t("agentChat.files.showAll", { count: 13 })).click();
			expect(document.querySelectorAll(".diff__row")).toHaveLength(13);
			expect(open).not.toHaveBeenCalled();
			document.body.replaceChildren(...renderWorkList({ list, now, approvalAnswers: {} }, { open, answerChat: vi.fn() }));
			expect(document.querySelectorAll(".diff__row")).toHaveLength(13);
		});

		it("opens the agent when tapping anywhere on an approval, chat permission, or chat question card without answering", () => {
			vi.useFakeTimers();
			const chatPerm = session("chat-p", "blocked", {
				session_class: "chat_owned",
				agent_chat: true,
				approval_answer: false,
			});
			const chatQ = session("chat-q", "input", {
				session_class: "chat_owned",
				agent_chat: true,
				approval_answer: false,
			});
			const termApproval = session("term-a", "blocked", { presentation: { approval } });
			const termElsewhere = session("term-e", "blocked", {
				presentation: { approval: answeredElsewhere[0] },
			});
			const open = vi.fn<WaitActions["open"]>();
			const openTerminal = vi.fn<NonNullable<WaitActions["openTerminal"]>>();
			const answerApproval = vi.fn<NonNullable<WaitActions["answerApproval"]>>();
			const answerChat = vi.fn<NonNullable<WaitActions["answerChat"]>>();

			const sessions = [termApproval, termElsewhere, chatPerm, chatQ];
			const hub = { hubId: "qa-hub", hubLabel: "QA Mac", reachable: true, sessions };
			const keyOf = (id: string) =>
				homeRows({ census: [], hubs: [hub], layout: { desktop_order: [], placements: {} } }).rows.find(
					(entry) => entry.row.sessionId === id,
				)!.row.key;

			const list = projectWork({
				census: [],
				hubs: [hub],
				layout: { desktop_order: [], placements: {} },
				chatPending: {
					[keyOf("chat-p")]: [
						{ request_id: "req-p", kind: "permission", tool_name: "Bash", summary: "pnpm test", whole: true },
					],
					[keyOf("chat-q")]: [
						{
							request_id: "req-q",
							kind: "question",
							questions: [
								{
									id: "db",
									question: "Which database?",
									options: [{ label: "SQLite" }, { label: "Postgres" }],
									multi_select: false,
									allow_other: false,
									is_secret: false,
								},
							],
						},
					],
				},
			}).list;
			placeWaits(
				workItems(list).flatMap((item) => (item.card ? [item.card] : [])),
				{ keys: { cards: [], answers: {} }, folders: { cards: [], answers: {} } },
			);
			document.body.replaceChildren(
				...renderWorkList(
					{ list, now, approvalAnswers: {} },
					{ open, openTerminal, answerApproval, answerChat },
				),
			);

			// Tapping card surface opens the agent (never answers).
			document.querySelector<HTMLElement>('[data-needs-you="term-a"] .needs-you__ask')!.click();
			document.querySelector<HTMLElement>('[data-needs-you="chat-p"] .needs-you__summary')!.click();
			document.querySelector<HTMLElement>('[data-needs-you="chat-q"] .work-approval__head')!.click();
			expect(open.mock.calls.map(([source]) => source.session.session_id)).toEqual(["term-a", "chat-p", "chat-q"]);
			expect(answerApproval).not.toHaveBeenCalled();
			expect(answerChat).not.toHaveBeenCalled();

			// A terminal-only approval card opens the terminal when tapped.
			document.querySelector<HTMLElement>('[data-needs-you="term-e"] .needs-you__elsewhere')!.click();
			expect(openTerminal.mock.calls.map(([source]) => source.session.session_id)).toEqual(["term-e"]);

			// Tapping a disabled answer button during NEW_CARD_HOLD_MS neither answers nor opens.
			open.mockClear();
			const disabledAllow = buttonIn(
				document.querySelector('[data-needs-you="term-a"]')!,
				t("home.needsYou.approve"),
			);
			expect(disabledAllow.disabled).toBe(true);
			disabledAllow.dispatchEvent(new MouseEvent("click", { bubbles: true }));
			expect(open).not.toHaveBeenCalled();
			expect(answerApproval).not.toHaveBeenCalled();

			// Tapping Open fires open once (never double-fires through the card handler).
			const openBtn = buttonIn(document.querySelector('[data-needs-you="chat-p"]')!, t("home.needsYou.open"));
			expect(openBtn.classList.contains("needs-you__action")).toBe(true);
			openBtn.click();
			expect(open).toHaveBeenCalledTimes(1);

			// Pressing an answer button after the hold fires only the answer, never open.
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			open.mockClear();
			buttonIn(document.querySelector('[data-needs-you="chat-q"]')!, "Postgres").click();
			expect(answerChat).toHaveBeenCalledTimes(1);
			expect(open).not.toHaveBeenCalled();
		});
	});
});
