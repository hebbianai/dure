import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PendingApproval } from "@/lib/agents/approvalRequest";
import type { PendingQuestion } from "@/lib/agents/questionRequest";
import { type RecentSource, recentKey } from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { type AgentChatLastFailure, lastTurnFailure } from "./agentChat";
import type { HubSessions } from "./allSessions";
import type { CensusModel } from "./censusView";
import type { ApprovalAnswer } from "./chat";
import { t } from "./i18n";
import type { HubProbeSession } from "./ipc";
import type { ModelOfferPress } from "./modelOfferPresses";
import { NEW_CARD_HOLD_MS } from "./requestPress";
import type { FaultChoices, FaultChoiceState } from "./faultChoices";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";
import { askingTalk, renderTalkAsk, talkAsk, talkAskCard } from "./talkAsk";
import { createTalkAskArea } from "./talkAskArea";
import { projectWork, type WorkList, workItems } from "./workList";
import { needsYouKey, placeWaits, renderApprovalRow, type WaitActions } from "./workWaits";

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

/** Agent `id` of the QA Mac, in `displayState`. */
function agent(id: string, displayState: string, patch: Partial<HubProbeSession> = {}): HubProbeSession {
	return {
		session_id: `session-${id}`,
		session_name: `Agent ${id}`,
		workspace_id: "qa",
		session_class: "standalone",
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
		approval_answer: true,
		...patch,
		presentation: {
			displayState: displayState as never,
			activityAt: now - 60_000,
			projectName: "Dure",
			kind: "agent",
			provider: "claude",
			agentId: `agent-${id}`,
			...patch.presentation,
		},
	};
}

/** What agent `id` said to the person. */
function talk(id: string): TeamRecentConversation {
	return {
		conversation: `cnv-${id}`,
		kind: "dm",
		with: [{ principal: `prn-${id}`, kind: "agent", agentId: `agent-${id}`, name: `Talk ${id}` }],
		newest: { seq: 4, atMs: now - 30_000, author: `prn-${id}`, text: "Here is the plan", files: 0 },
		unread: 0,
		lastReadSeq: 4,
	} as TeamRecentConversation;
}

function listOf(
	sessions: HubProbeSession[],
	talks: string[],
	chatPending?: CensusModel["chatPending"],
	chatFailures?: CensusModel["chatFailures"],
): WorkList {
	const hub: HubSessions = { hubId: "qa-hub", hubLabel: "QA Mac", reachable: true, sessions };
	const said: RecentSource = { id: "qa-hub", label: "QA Mac", reachable: true, readAtMs: now, rows: talks.map(talk) };
	const model: CensusModel = {
		census: [],
		hubs: [hub],
		failures: [],
		busy: false,
		emptyMessage: "",
		layout: { desktop_order: [], placements: {} },
		said: [said],
		...(chatPending ? { chatPending } : {}),
		...(chatFailures ? { chatFailures } : {}),
	};
	return projectWork(model).list;
}

const talkKey = (id: string) => recentKey("qa-hub", `cnv-${id}`);
const rowKey = (list: WorkList, id: string) => {
	const view = workItems(list).find((item) => item.view?.row.sessionId === `session-${id}`)?.view;
	if (!view) throw new Error(`no row for ${id}`);
	return view.row.key;
};

const everyWait = () =>
	listOf(
		[
			agent("approves", "blocked", { presentation: { approval } }),
			agent("asks", "input"),
			agent("errs", "error"),
			agent("works", "working"),
			agent("alone", "blocked", { presentation: { approval } }),
		],
		["approves", "asks", "errs", "works"],
	);

describe("what a conversation shows its agent asks (#3113)", () => {
	it("is the agent's approval or question, or its failed turn, and no other wait", () => {
		const list = everyWait();
		expect(talkAsk(list, talkKey("approves"))?.status.kind).toBe("approval");
		expect(talkAsk(list, talkKey("asks"))?.status.kind).toBe("input");
		expect(talkAsk(list, talkKey("errs"))?.status.kind).toBe("error");
		expect(talkAsk(list, talkKey("works"))).toBeUndefined();
		expect(talkAsk(list, talkKey("nobody"))).toBeUndefined();
	});

	it("is the card the Work list's row carries, so one answer serves both", () => {
		const list = everyWait();
		const row = workItems(list).find((item) => item.talk?.key === talkKey("approves"));
		expect(talkAsk(list, talkKey("approves"))).toBe(row?.card);
	});
});

describe("an agent that goes on by itself after a passing fault (#4529)", () => {
	beforeEach(() => vi.useFakeTimers({ now }));
	afterEach(() => vi.useRealTimers());

	it("never shows its buttons beside those of another model (#4621)", () => {
		const both = {
			recoveryFault: { cause: "connection_lost", attemptId: "attempt-both" },
			goOnWithModel: { group: "Claude and GPT models", stop: "turn-4", model: "gemini-4-neon", name: "Gemini 4 Neon" },
		};
		const buttons = (state: string) =>
			[...(card(state, both, { of: () => undefined, choose: vi.fn() })?.querySelectorAll("button") ?? [])].map((each) => each.textContent);
		expect(buttons("waiting")).toEqual([t("agents.recovery.goOnNow"), t("agents.recovery.leaveStopped")]);
		expect(buttons("error")).toEqual([t("agents.chat.recovery.goOnWithModel", { model: "Gemini 4 Neon" })]);
	});

	const card = (displayState: string, presentation: object, faultChoices?: FaultChoices, listedAs?: (hub: HubSessions) => HubSessions[], run: () => void = vi.fn()) => {
		const hub: HubSessions = {
			hubId: "qa-hub",
			hubLabel: "QA Mac",
			reachable: true,
			sessions: [agent("cut", displayState, { presentation: presentation as HubProbeSession["presentation"] })],
		};
		const said: RecentSource = { id: "qa-hub", label: "QA Mac", reachable: true, readAtMs: now, rows: [talk("cut")] };
		return talkAskCard(
			{
				listing: () => ({ census: [], hubs: listedAs?.(hub) ?? [hub], layout: { desktop_order: [], placements: {} }, said: [said] }),
				answers: () => ({}),
				open: vi.fn(),
				answer: vi.fn(),
				faultChoices: () => faultChoices,
				modelOffer: ({ view }) => view.goOnWithModel && { moving: false, run },
			},
			{ key: talkKey("cut") },
		);
	};

	it("offers the model to an agent that goes on by itself after its limit's reset, with one time (#4621)", () => {
		const goOnWithModel = { group: "Claude and GPT models", stop: "turn-5", model: "gemini-4-neon", name: "Gemini 4 Neon" };
		const waits = { continuesAtMs: now + 3_600_000, limitResetsAtMs: now + 3_480_000 };
		const read = (presentation: object, state = "waiting") => {
			const node = card(state, presentation);
			return {
				node,
				says: [...(node?.querySelectorAll("[role=status] p") ?? [])].map((line) => line.textContent),
				buttons: [...(node?.querySelectorAll("button") ?? [])],
			};
		};
		const offered = read({ ...waits, goOnWithModel });
		// Quiet: it doesn't stand still for the person.
		expect(offered.node?.classList).toContain("talk-ask--goes-on");
		expect(offered.node?.classList).not.toContain("talk-ask--limit");
		expect(offered.says).toEqual([
			t("agents.chat.turnFailure.groupLimit", { model: goOnWithModel.group }),
			t("agents.chat.recovery.continuesAt", { time: clockTimeLabel(waits.continuesAtMs, "en", now) }),
		]);
		expect(offered.buttons.map((each) => each.textContent)).toEqual([t("agents.chat.recovery.goOnWithModel", { model: goOnWithModel.name })]);
		// A card that just came takes no press yet, nor does one with another offer.
		expect(offered.buttons[0]?.disabled).toBe(true);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		expect(offered.buttons[0]?.disabled).toBe(false);
		expect(read({ ...waits, goOnWithModel }).buttons[0]?.disabled).toBe(false);
		const run = vi.fn();
		const drawn = (stop: string) => card("waiting", { ...waits, goOnWithModel: { ...goOnWithModel, stop } }, undefined, undefined, run)?.querySelector("button");
		const click = () => new MouseEvent("click", { detail: 1 });
		drawn("turn-5")?.dispatchEvent(new Event("pointerdown"));
		const next = drawn("turn-6");
		expect(next?.disabled).toBe(true);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		// The press began on the offer before.
		next?.dispatchEvent(click());
		expect(run).not.toHaveBeenCalled();
		next?.dispatchEvent(new Event("pointerdown"));
		next?.dispatchEvent(click());
		expect(run).toHaveBeenCalledOnce();

		const modelChangeWaits = { group: goOnWithModel.group, name: goOnWithModel.name, after: "work", told: true };
		expect(read({ ...waits, modelChangeWaits }).says[2]).toContain(t("agents.chat.recovery.goOnWithModelThenTold"));
		// Without a model it needs nobody, and one that waits for no reset has no card.
		expect(read(waits).node).toBeUndefined();
		expect(read({ goOnWithModel }).node).toBeUndefined();
		expect(read({ ...waits, goOnWithModel }, "working").node).toBeUndefined();
	});

	it("says that an agent with another model wasn't told to go on, and nothing beside another card (#4621)", () => {
		const goOnUntold = true;
		const words = t("talk.goOnUntold");
		const line = card("waiting", { goOnUntold });
		expect(line?.querySelector("[role=status]")?.textContent).toBe(words);
		expect(line?.querySelector("button")).toBeNull();
		expect(card("waiting", {})).toBeUndefined();
		expect(card("error", { goOnUntold })?.textContent).not.toContain(words);
		expect(card("waiting", { goOnUntold, recoveryFault: { cause: "overloaded" } })?.textContent).not.toContain(words);
	});

	it("says why it was cut off and when it goes on, and asks nothing", () => {
		const line = card("waiting", { recoveryFault: { cause: "overloaded" }, continuesAtMs: now + 60_000 });
		expect(line?.textContent).toMatch(/^The provider was overloaded\. Continues at .+\.$/);
		expect(line?.querySelector("button")).toBeNull();
		expect(line?.classList.contains("talk-ask--failed")).toBe(false);
	});

	it("says that it waits for the provider without a time, or once that has passed", () => {
		const words = "The connection was lost. Waiting to reach the provider.";
		const recoveryFault = { cause: "connection_lost" };
		expect(card("waiting", { recoveryFault })?.textContent).toBe(words);
		expect(card("waiting", { recoveryFault, continuesAtMs: now - 1 })?.textContent).toBe(words);
	});

	it("offers the two choices only where the computer names the wait", () => {
		const choose = vi.fn(async () => {});
		const buttons = (recoveryFault: object, state?: FaultChoiceState) => {
			const line = card("waiting", { recoveryFault }, { of: () => state, choose });
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			return { line, all: [...(line?.querySelectorAll("button") ?? [])] };
		};
		expect(buttons({ cause: "overloaded" }).all).toEqual([]);

		const wait = { cause: "overloaded", attemptId: "attempt-1" };
		// One that just came takes no press yet.
		const fresh = card("waiting", { recoveryFault: wait }, { of: () => undefined, choose })?.querySelector("button");
		expect(fresh?.disabled).toBe(true);
		fresh?.click();
		const { all } = buttons(wait);
		expect(all.map((button) => button.textContent)).toEqual(["Go on now", "Leave it stopped"]);
		for (const button of all) button.click();
		expect(choose.mock.calls).toEqual([
			["qa-hub", "attempt-1", true],
			["qa-hub", "attempt-1", false],
		]);
		const off = (state: FaultChoiceState) => buttons(wait, state).all.map((button) => button.disabled);
		expect(off("sending")).toEqual([true, true]);
		expect(off("goes_on")).toEqual([true, false]);
		expect(off("over")).toEqual([true, true]);
		for (const [state, says] of [
			["unavailable", "The computer could not do this now. Try again."],
			["not_reached", "The computer could not be reached. Try again."],
		] as const) {
			expect(off(state)).toEqual([false, false]);
			expect(buttons(wait, state).line?.querySelector("[role=alert]")?.textContent).toBe(says);
		}
		// The next wait is drawn anew, though it reads the same: its buttons are its own.
		expect(buttons({ ...wait, attemptId: "attempt-2" }).line?.outerHTML).not.toBe(buttons(wait).line?.outerHTML);
	});

	it("offers no choice at a computer that didn't name the wait", () => {
		const recoveryFault = { cause: "overloaded", attemptId: "attempt-1" };
		// The computer that leads the row says nothing of the agent, another does.
		const line = card("waiting", { recoveryFault }, { of: () => undefined, choose: vi.fn(async () => {}) }, (hub) => [
			{ ...hub, sessions: hub.sessions.map((session) => ({ ...session, presentation: undefined })) },
			{ ...hub, hubId: "other-hub", hubLabel: "Other" },
		]);
		expect(line?.textContent).toContain("The provider was overloaded.");
		expect(line?.querySelector("button")).toBeNull();
	});

	it("leaves out a cause that it doesn't know, and any line once the agent works", () => {
		for (const recoveryFault of [{}, { cause: "a_newer_one" }]) {
			expect(card("waiting", { recoveryFault })?.textContent).toBe("Waiting to reach the provider.");
		}
		expect(card("working", { recoveryFault: {} })).toBeUndefined();
		expect(card("waiting", {})).toBeUndefined();
	});
});

describe("the conversation an alert opens on (#3113)", () => {
	it("is the agent's conversation while the agent asks there", () => {
		const list = everyWait();
		expect(askingTalk(list, rowKey(list, "approves"))?.key).toBe(talkKey("approves"));
		expect(askingTalk(list, rowKey(list, "asks"))?.key).toBe(talkKey("asks"));
	});

	it("is the conversation of a terminal agent at its limit, whose card offers the switch (#4708)", () => {
		const errs = (limitResetsAtMs: number, patch: Partial<HubProbeSession> = {}) =>
			listOf([agent("errs", "error", { ...patch, presentation: { limitResetsAtMs } })], ["errs"]);
		const ahead = Date.now() + 3_600_000;
		const limited = errs(ahead);
		// One whose computer says the limit, but knows no reset, too (#4724).
		const noReset = listOf([agent("errs", "error", { presentation: { atLimit: true } })], ["errs"]);
		for (const list of [limited, noReset]) {
			expect(askingTalk(list, rowKey(list, "errs"))?.key).toBe(talkKey("errs"));
		}
		// It exited since, while its row still says the limit: its own screen says that.
		const failure = { code: "provider_exited", terminal_epoch: "epoch-errs", occurred_unix_ms: String(now) };
		const exited = listOf([agent("errs", "error", { ready: false, failure, presentation: { atLimit: true } })], ["errs"]);
		expect(askingTalk(exited, rowKey(exited, "errs"))).toBeUndefined();
		// The limit is over, or the agent's screen is its chat already.
		for (const list of [errs(Date.now() - 1), errs(ahead, { agent_chat: true, session_class: "chat_owned" })]) {
			expect(askingTalk(list, rowKey(list, "errs"))).toBeUndefined();
		}
	});

	it("is none for an agent with no conversation, or one that asks nothing there", () => {
		const list = everyWait();
		expect(askingTalk(list, rowKey(list, "alone"))).toBeUndefined();
		expect(askingTalk(list, rowKey(list, "errs"))).toBeUndefined();
		expect(askingTalk(list, rowKey(list, "works"))).toBeUndefined();
		expect(askingTalk(list, "no such row")).toBeUndefined();
	});
});

describe("the card above the box (#3113)", () => {
	beforeEach(() => vi.useFakeTimers());
	afterEach(() => vi.useRealTimers());

	/** Lists `card` as home does, which starts its hold on the test's clock. */
	const place = (card: Parameters<typeof needsYouKey>[0]) =>
		placeWaits([card], { keys: { cards: [], answers: {} }, folders: { cards: [], answers: {} } });
	const actions = () => ({
		open: vi.fn<WaitActions["open"]>(),
		openTerminal: vi.fn<NonNullable<WaitActions["openTerminal"]>>(),
		answerApproval: vi.fn<NonNullable<WaitActions["answerApproval"]>>(),
	});
	const buttons = (node: HTMLElement | undefined) =>
		[...(node?.querySelectorAll("button") ?? [])].map((button) => button.textContent);

	it("answers an approval the computer takes from the phone, as its row does", () => {
		const list = listOf([agent("approves", "blocked", { presentation: { approval } })], ["approves"]);
		const card = talkAsk(list, talkKey("approves"))!;
		const act = actions();
		const node = renderTalkAsk(card, {}, act);
		expect(node?.textContent).toContain(t("agents.status.approvalRequired"));
		expect(node?.textContent).toContain(t("chat.approval.title", { tool: "Bash" }));
		expect(node?.textContent).toContain("cargo test -p dure");
		expect(buttons(node)).toEqual([t("chat.openTerminal"), t("home.needsYou.deny"), t("home.needsYou.approve")]);
		expect(node?.dataset.request).toBe(needsYouKey(card));
		node?.querySelector("button")?.click();
		expect(act.openTerminal).toHaveBeenCalledWith(card.view.row.source);
		expect(act.open).not.toHaveBeenCalled();
	});

	it("keeps the Work row's Open, which says nothing new there (#3113 review)", () => {
		const list = listOf([agent("approves", "blocked", { presentation: { approval } })], ["approves"]);
		const card = talkAsk(list, talkKey("approves"))!;
		const row = renderApprovalRow(card, {}, actions(), document.createElement("div"));
		expect(buttons(row)).toEqual([t("home.needsYou.open"), t("home.needsYou.deny"), t("home.needsYou.approve")]);
	});

	it("opens an agent its chat owns as its row does: it has no terminal", () => {
		const list = listOf([agent("asks", "input", { agent_chat: true })], ["asks"]);
		const card = talkAsk(list, talkKey("asks"))!;
		const act = actions();
		const node = renderTalkAsk(card, {}, act);
		expect(buttons(node)).toEqual([t("home.needsYou.open")]);
		node?.querySelector("button")?.click();
		expect(act.open).toHaveBeenCalledWith(card.view.row.source);
		expect(act.openTerminal).not.toHaveBeenCalled();
	});

	it("leads an approval the phone can't answer to the terminal, with no Allow", () => {
		const unparsed = listOf([agent("approves", "blocked", { approval_answer: false })], ["approves"]);
		const node = renderTalkAsk(talkAsk(unparsed, talkKey("approves"))!, {}, actions());
		expect(node?.textContent).toContain(t("chat.approval.inTerminal"));
		expect(buttons(node)).toEqual([t("chat.openTerminal")]);
	});

	it("goes once the computer took this phone's answer, and stays while it is on its way", () => {
		const list = listOf([agent("approves", "blocked", { presentation: { approval } })], ["approves"]);
		const card = talkAsk(list, talkKey("approves"))!;
		const key = needsYouKey(card);
		const answer = (state: "sending" | "sent") => ({ [key]: { attentionId: approval.attentionId, state } });
		expect(renderTalkAsk(card, answer("sending"), actions())).toBeDefined();
		expect(renderTalkAsk(card, answer("sent"), actions())).toBeUndefined();
	});

	it("says what a question waits for, as its row does, and opens the terminal it is answered in", () => {
		const list = listOf([agent("asks", "input")], ["asks"]);
		const card = talkAsk(list, talkKey("asks"))!;
		const act = actions();
		const node = renderTalkAsk(card, {}, act);
		expect(node?.textContent).toContain(t("home.needsYou.input"));
		expect(buttons(node)).toEqual([t("chat.openTerminal")]);
		node?.querySelector("button")?.click();
		expect(act.openTerminal).toHaveBeenCalledWith(card.view.row.source);
		expect(act.answerApproval).not.toHaveBeenCalled();

		// Tapping the card outside its button also opens the terminal (#3573).
		act.openTerminal.mockClear();
		node?.querySelector<HTMLElement>(".needs-you__ask")?.click();
		expect(act.openTerminal).toHaveBeenCalledTimes(1);
		expect(act.openTerminal).toHaveBeenCalledWith(card.view.row.source);
	});

	it("keeps the saved choice through sending and a refusal, including on retry", () => {
		const attentionId = "resume-7";
		const list = listOf([agent("resume", "input", {
			question_answer: true,
			presentation: { terminalDialog: true, resumeChoice: attentionId, rememberResume: true },
		})], ["resume"]);
		const card = talkAsk(list, talkKey("resume"))!;
		const act = { ...actions(), answerQuestion: vi.fn<NonNullable<WaitActions["answerQuestion"]>>() };
		place(card);
		const answers: Record<string, ApprovalAnswer> = {};
		const area = createTalkAskArea({
			card: () => renderTalkAsk(card, answers, act),
			aboutChanged: vi.fn(),
			resized: vi.fn(),
		});
		// A detached checkbox receives a click but no change event.
		document.body.append(area.root);
		const check = () => area.root.querySelector("input")!;
		const full = () => area.root.querySelectorAll("button")[1];
		area.paint();
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		expect(check().checked).toBe(false);
		check().click();
		full().click();
		expect(act.answerQuestion).toHaveBeenCalledWith(card, "Always resume full session as-is");

		answers[needsYouKey(card)] = { attentionId, state: "sending" };
		area.paint();
		expect(check().disabled).toBe(true);
		expect(check().checked).toBe(true);
		expect(full().disabled).toBe(true);

		answers[needsYouKey(card)] = { attentionId, state: "failed", problem: "answer.phoneNotAllowed" };
		area.paint();
		expect(check().disabled).toBe(false);
		expect(check().checked).toBe(true);
		full().click();
		expect(act.answerQuestion).toHaveBeenNthCalledWith(2, card, "Always resume full session as-is");
		area.root.remove();
	});

	it("answers a terminal agent's one-choice question above the box, and leads to its terminal (#2011)", () => {
		const question: PendingQuestion = {
			attentionId: "attention-8",
			request: {
				questions: [
					{
						question: "Which environment?",
						options: [{ label: "Staging" }, { label: "Production" }],
						otherAnswer: true,
					},
				],
				dialogName: "Which environment?",
			},
		};
		const list = listOf([agent("asks", "input", { question_answer: true, presentation: { question } })], ["asks"]);
		const card = talkAsk(list, talkKey("asks"))!;
		const act = { ...actions(), answerQuestion: vi.fn<NonNullable<WaitActions["answerQuestion"]>>() };
		place(card);
		const node = renderTalkAsk(card, {}, act)!;
		expect(buttons(node)).toEqual(["Staging", "Production", t("chat.openTerminal")]);
		// The terminal stands apart, under what it is for, and is no answer.
		expect(node.querySelector(".needs-you__actions")?.textContent).toBe(
			t("chat.question.wordsInTerminal") + t("chat.openTerminal"),
		);
		const production = node.querySelectorAll("button")[1];
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		expect(production.disabled).toBe(false);
		production.click();
		expect(act.answerQuestion).toHaveBeenCalledWith(card, "Production");
		const sent = { [needsYouKey(card)]: { attentionId: question.attentionId, state: "sent" as const } };
		expect(renderTalkAsk(card, sent, act)).toBeUndefined();
	});

	it("renders a chat-owned agent's approval and single-choice question inline above the box (#2471)", () => {
		const chatApproval = agent("chat-a", "blocked", { agent_chat: true, approval_answer: false });
		const chatQuestion = agent("chat-q", "input", { agent_chat: true, approval_answer: false });
		const keyOf = (id: string) => rowKey(listOf([agent(id, "blocked", { agent_chat: true })], [id]), id);
		const list = listOf(
			[chatApproval, chatQuestion],
			["chat-a", "chat-q"],
			{
				[keyOf("chat-a")]: [
					{ request_id: "req-a", kind: "permission", tool_name: "Bash", summary: "pnpm build", whole: true },
				],
				[keyOf("chat-q")]: [
					{
						request_id: "req-q",
						kind: "question",
						questions: [
							{
								id: "env",
								question: "Which environment?",
								options: [{ label: "Staging" }, { label: "Production" }],
								multi_select: false,
								allow_other: false,
								is_secret: false,
							},
						],
					},
				],
			},
		);
		const act = { ...actions(), answerChat: vi.fn<NonNullable<WaitActions["answerChat"]>>() };

		const approvalCard = talkAsk(list, talkKey("chat-a"))!;
		const approvalNode = renderTalkAsk(approvalCard, {}, act);
		expect(approvalNode?.textContent).toContain("pnpm build");
		expect(buttons(approvalNode)).toEqual([
			t("home.needsYou.open"),
			t("agentChat.permission.deny"),
			t("agentChat.permission.allow"),
		]);
		expect(
			renderTalkAsk(approvalCard, {}, act, {
				[needsYouKey(approvalCard)]: { requestId: "req-a", state: "sent" },
			}),
		).toBeUndefined();

		// Its answer goes the way the Work list's does, past the same owner check.
		place(approvalCard);
		const pressed = document.createElement("div");
		pressed.append(renderTalkAsk(approvalCard, {}, act)!);
		const deny = [...pressed.querySelectorAll("button")].find((node) => node.textContent === t("agentChat.permission.deny"))!;
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		expect(deny.disabled).toBe(false);
		deny.click();
		expect(act.answerChat).toHaveBeenCalledWith(approvalCard, "req-a", { kind: "permission", allow: false });

		const questionCard = talkAsk(list, talkKey("chat-q"))!;
		const questionNode = renderTalkAsk(questionCard, {}, act);
		expect(questionNode?.textContent).toContain("Which environment?");
		expect(buttons(questionNode)).toEqual(["Staging", "Production", t("home.needsYou.open")]);
		expect(
			renderTalkAsk(questionCard, {}, act, {
				[needsYouKey(questionCard)]: { requestId: "req-q", state: "sent" },
			}),
		).toBeUndefined();
	});
});

describe("a failed turn in the conversation (#4290)", () => {
	const open = vi.fn();
	const openTerminal = vi.fn();
	const retryTurn = vi.fn();
	const lost: AgentChatLastFailure = {
		sequence: 3,
		copy: "agents.chat.turnFailure.connectionLost",
		detail: "socket hang up",
		recoveries: [{ kind: "retry", text: "Fix the build" }],
	};
	const chatAgent = (patch: Partial<HubProbeSession["presentation"]> = {}) =>
		agent("errs", "error", { agent_chat: true, session_class: "chat_owned", presentation: patch as never });
	const rowOf = (session: HubProbeSession) => workItems(listOf([session], ["errs"]))[0]?.view?.row.key ?? "";
	/** The card of the conversation with `session`, after `failure` was read. */
	function draw(session: HubProbeSession, failure?: AgentChatLastFailure | "running" | null, chatAnswers = {}) {
		const list = listOf([session], ["errs"], undefined, failure === undefined ? undefined : { [rowOf(session)]: failure });
		const card = talkAsk(list, talkKey("errs"));
		const node = card && renderTalkAsk(card, {}, { open, openTerminal, retryTurn }, chatAnswers);
		return { card, node, says: node?.querySelector("[role=status]")?.textContent, button: node?.querySelector("button") };
	}

	it.each([
		["context_window_exceeded", "authentication_failed", false],
		["authentication_failed", undefined, true],
	] as const)("uses the timeline's %s recovery ahead of the catalog's %s", (reason, listed, canSwitch) => {
		const failure = lastTurnFailure({
			provider_id: "claude", history_complete: true, latest: 1, pending: [], queued: [],
			items: [{ kind: "status", sequence: 1, state: "turn_failed", reason }],
			latest_failure: { sequence: 1 },
		});
		const { card } = draw(chatAgent({ turnFailure: listed ? { reason: listed } : undefined }), failure);
		if (!card) throw new Error("no card");
		const change = vi.fn();
		const node = renderTalkAsk(card, {}, { open, switchAccount: () => change });
		const buttons = [...(node?.querySelectorAll("button") ?? [])];
		expect(buttons.map((button) => button.textContent)).toEqual([
			...(canSwitch ? [t("account.action")] : []), t("talk.openChat"),
		]);
		buttons.find((button) => button.textContent === t("account.action"))?.click();
		expect(change).toHaveBeenCalledTimes(canSwitch ? 1 : 0);
	});

	it("shows no failure card while the timeline says a turn is running", () => {
		const { card, node } = draw(chatAgent({ turnFailure: { reason: "authentication_failed" } }), "running");
		expect(card).toBeUndefined();
		expect(node).toBeUndefined();
	});

	it("lets a known limit reset lead over a terminal Host provider_error (#4724)", () => {
		const resetsAt = Date.now() + 60 * 60_000;
		const terminal = agent("errs", "error", {
			presentation: { turnFailure: { reason: "provider_error" }, limitResetsAtMs: resetsAt } as never,
		});
		const { card, says } = draw(terminal);
		expect(card).toBeDefined();
		expect(says).toContain(t("agents.chat.turnFailure.usageLimit"));
		expect(says).not.toContain(t("agents.chat.turnFailure.providerError"));
	});

	it("says why, and sends the message again where its chat offers that", () => {
		const { node, says, button } = draw(chatAgent(), lost);
		// The provider's own words are its chat's to show.
		expect(says).toBe(t("agents.chat.turnFailure.connectionLost"));
		expect(node?.querySelectorAll("button")).toHaveLength(1);
		expect(button?.textContent).toBe(t("chat.retry"));
	});

	it.each([
		["a reason only the computer can act on", { ...lost, copy: "agents.chat.turnFailure.authenticationFailed", recoveries: [] },
			"agents.chat.turnFailure.authenticationFailed"],
		["a reason nobody knows", { ...lost, copy: "agents.chat.turnFailure.providerError", recoveries: [] },
			"agents.chat.turnFailure.providerError"],
		["a timeline that says no failure", null, "agents.chat.lifecycle.turn_failed"],
	])("opens its chat for %s", (_name, failure, copy) => {
		const { says, button } = draw(chatAgent(), failure);
		expect(says).toBe(t(copy));
		expect(button?.textContent).toBe(t("talk.openChat"));
		open.mockClear();
		button?.click();
		expect(open).toHaveBeenCalledTimes(1);
	});

	it("switches the account of an agent a limit stopped, where a computer offers that", () => {
		const limit: AgentChatLastFailure = { ...lost, copy: "agents.chat.turnFailure.usageLimit", detail: null, atLimit: true, recoveries: [] };
		const { card } = draw(chatAgent(), limit);
		if (!card) throw new Error("no card");
		const run = vi.fn();
		const labels = (switchAccount?: () => (() => void) | undefined) => {
			const node = renderTalkAsk(card, {}, { open, openTerminal, retryTurn, switchAccount });
			expect(node?.classList).toContain("talk-ask--limit");
			return [...(node?.querySelectorAll("button") ?? [])];
		};
		const buttons = labels(() => run);
		expect(buttons.map((each) => each.textContent)).toEqual([t("account.action"), t("talk.openChat")]);
		open.mockClear();
		buttons[0]?.click();
		expect(run).toHaveBeenCalledOnce();
		expect(open).not.toHaveBeenCalled();
		// An older computer, or one that is away, offers no switch.
		expect(labels(() => undefined).map((each) => each.textContent)).toEqual([t("talk.openChat")]);
	});

	it.each([
		["en", "Resets "],
		["ko", "에 초기화"],
	] as const)("says when the limit resets, only while that is ahead (%s, #4588)", (language, words) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		try {
			const limit: AgentChatLastFailure = { ...lost, copy: "agents.chat.turnFailure.usageLimit", detail: null, atLimit: true, recoveries: [] };
			const lines = (resetsAtMs?: number, failure = limit) => {
				const patch = resetsAtMs === undefined ? {} : { limitResetsAtMs: resetsAtMs };
				const { node } = draw(chatAgent(patch), failure);
				return [...(node?.querySelectorAll("[role=status] p") ?? [])].map((line) => line.textContent);
			};
			const says = t(limit.copy);
			const resetsAtMs = Date.now() + 26 * 3_600_000;
			const resets = lines(resetsAtMs);
			expect(resets).toEqual([says, t("agents.chat.turnFailure.resets", { time: dayAndClockIn(language, resetsAtMs, Date.now()) })]);
			expect(resets[1]).toContain(words);
			// An older computer, no reading, or a time that passed.
			expect(lines()).toEqual([says]);
			expect(lines(Date.now() - 1)).toEqual([says]);
			// Any other failure has no limit that resets.
			expect(lines(resetsAtMs, lost)).toEqual([t(lost.copy)]);
		} finally {
			saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
		}
	});

	it.each(["chat", "terminal"])("goes on with the model its computer offers a %s agent, before another account (#4621)", (kind) => {
		const offer = { group: "Claude and GPT models", stop: "turn-4", model: "gemini-4-neon", name: "Gemini 4 Neon" };
		const patch = { limitResetsAtMs: Date.now() + 3_600_000, goOnWithModel: offer };
		const limit: AgentChatLastFailure = { ...lost, copy: "agents.chat.turnFailure.usageLimit", detail: null, atLimit: true, recoveries: [] };
		const { card } = kind === "chat"
			? draw(chatAgent(patch), limit)
			: draw(agent("errs", "error", { presentation: patch as never }));
		if (!card) throw new Error("no card");
		const run = vi.fn();
		// A card drawn new takes no press for a moment.
		vi.useFakeTimers();
		placeWaits([card], { keys: { cards: [], answers: {} }, folders: { cards: [], answers: {} } });
		const drawn = (press?: Partial<ModelOfferPress>) => {
			const node = renderTalkAsk(card, {}, { open, openTerminal, switchAccount: () => () => {}, modelOffer: () => press && { moving: false, run, ...press } });
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			return {
				node,
				says: [...(node?.querySelectorAll("[role=status] p") ?? [])].map((line) => line.textContent),
				buttons: [...(node?.querySelectorAll("button") ?? [])],
			};
		};
		const offered = drawn({});
		expect(offered.node?.classList).toContain("talk-ask--limit");
		expect(offered.says[0]).toBe(t("agents.chat.turnFailure.groupLimit", { model: offer.group }));
		expect(offered.says[1]).toContain("Resets ");
		expect(offered.buttons.map((each) => each.textContent)).toEqual([t("agents.chat.recovery.goOnWithModel", { model: offer.name }), t("account.action")]);
		offered.buttons[0]?.click();
		expect(run).toHaveBeenCalledOnce();

		const moving = drawn({ moving: true }).buttons;
		expect(moving.map((each) => [each.textContent, each.disabled])).toEqual([
			[t("agents.chat.recovery.goOnWithModelMoving", { model: offer.name }), true],
			[t("account.action"), true],
		]);
		expect(drawn({ problem: "It didn't change" }).node?.querySelector("[role=alert]")?.textContent).toBe("It didn't change");
		// No computer takes the press: the card is as it was without the offer.
		expect(drawn().buttons.pop()?.textContent).toBe(t(kind === "chat" ? "talk.openChat" : "chat.openTerminal"));
		vi.useRealTimers();
	});

	it.each([
		["work", true, "AfterWork", "ThenTold"],
		["input", true, "AfterInput", "ThenToldIfCleared"],
		["input", false, "AfterInput", "ThenTell"],
		["a_later_word", false, "AfterRest", "ThenTell"],
	])("says what a change of model waits for, %s, and who tells the agent then, told %s (#4621)", (after, told, until, then) => {
		const waits = { group: "Claude and GPT models", name: "Gemini 4 Neon", after, ...(told && { told }) };
		const { card } = draw(agent("errs", "error", { presentation: { limitResetsAtMs: Date.now() + 3_600_000, modelChangeWaits: waits } as never }));
		if (!card) throw new Error("no card");
		const switchAccount = vi.fn();
		const node = renderTalkAsk(card, {}, { open, openTerminal, switchAccount: () => switchAccount, modelOffer: () => undefined });
		const says = [...(node?.querySelectorAll("[role=status] p") ?? [])].map((line) => line.textContent);
		expect(says[0]).toBe(t("agents.chat.turnFailure.groupLimit", { model: waits.group }));
		expect(says[1]).toContain("Resets ");
		expect(says[2]).toBe(`${t(`agents.chat.recovery.goOnWithModel${until}`, { model: waits.name })} ${t(`agents.chat.recovery.goOnWithModel${then}`)}`);
		const buttons = [...(node?.querySelectorAll("button") ?? [])];
		expect(buttons.map((each) => each.textContent)).toEqual([t("account.action"), t("chat.openTerminal")]);
		// Nothing is asked of the person, so neither stands out.
		expect(node?.querySelector(".needs-you__action--primary")).toBeNull();
	});

	it("adds Dure's own words on a cloud's failure", () => {
		const detail = { key: "work.cloud.signIn", vars: { name: "Codex Cloud", provider: "Codex", version: "1" } };
		const { says } = draw(chatAgent(), { ...lost, copy: "agents.chat.turnFailure.providerError", detail, recoveries: [] });
		expect(says).toContain(t("agents.chat.turnFailure.providerError"));
		expect(says).toContain(t(detail.key, detail.vars));
	});

	it("names the failure before the timeline arrives and clears it once the message went again", () => {
		expect(draw(chatAgent()).says).toBe(t("agents.chat.lifecycle.turn_failed"));
		const { card } = draw(chatAgent(), lost);
		if (!card) throw new Error("no card");
		const key = needsYouKey(card);
		expect(draw(chatAgent(), lost, { [key]: { requestId: key, state: "sent" } }).node).toBeUndefined();
		const failed = (problem: string) =>
			draw(chatAgent(), lost, { [key]: { requestId: key, state: "failed", problem: { key: problem, giveBack: true } } });
		const refused = failed("agentChat.notReached");
		expect(refused.node?.querySelector("[role=alert]")?.textContent).toBe(t("agentChat.notReached"));
		expect(refused.button?.textContent).toBe(t("chat.retry"));
		// It may have gone, so a second one is the person's to decide there.
		expect(failed("agentChat.uncertain").button?.textContent).toBe(t("talk.openChat"));
	});

	it("says what to do about a message nobody confirmed, not in a failure's colour (#4817)", () => {
		const unsure: AgentChatLastFailure = { ...lost, copy: "work.conversations.deliveryUnconfirmed", detail: null, unconfirmed: true, recoveries: [] };
		const { node, says } = draw(chatAgent(), unsure);
		expect(says).toBe(t("ipc.agentConversation.deliveryUnconfirmed"));
		expect(node?.classList).toContain("talk-ask--unconfirmed");
		expect(node?.classList).not.toContain("talk-ask--failed");
	});

	it("stays for an agent that rests after it", () => {
		expect(draw(chatAgent({ restingSinceMs: now - 1000 } as never), lost).says).toBe(t(lost.copy));
	});

	it("says the limit a terminal agent stands at, and offers the switch before its terminal (#4708)", () => {
		const resetsAtMs = Date.now() + 26 * 3_600_000;
		const at = (limitResetsAtMs?: number) =>
			talkAsk(
				listOf([agent("errs", "error", { presentation: { ...(limitResetsAtMs === undefined ? {} : { limitResetsAtMs }) } })], ["errs"]),
				talkKey("errs"),
			)!;
		const run = vi.fn();
		const drawn = (card: ReturnType<typeof at>, switchAccount?: WaitActions["switchAccount"]) => {
			const node = renderTalkAsk(card, {}, { open, openTerminal, switchAccount })!;
			return {
				limit: node.classList.contains("talk-ask--limit"),
				lines: [...node.querySelectorAll("[role=status] p")].map((line) => line.textContent),
				buttons: [...node.querySelectorAll("button")],
			};
		};
		const words = ({ buttons }: ReturnType<typeof drawn>) => buttons.map((button) => button.textContent);
		const limited = at(resetsAtMs);
		const card = drawn(limited, () => run);
		expect(card.limit).toBe(true);
		expect(card.lines).toEqual([
			t("agents.chat.turnFailure.usageLimit"),
			t("agents.chat.turnFailure.resets", { time: dayAndClockIn("en", resetsAtMs, Date.now()) }),
		]);
		expect(words(card)).toEqual([t("account.action"), t("chat.openTerminal")]);
		openTerminal.mockClear();
		card.buttons[0].click();
		expect(run).toHaveBeenCalledOnce();
		expect(openTerminal).not.toHaveBeenCalled();
		card.buttons[1].click();
		expect(openTerminal).toHaveBeenCalledWith(limited.view.row.source);
		// A computer that can't switch this agent now: no button that is refused.
		expect(words(drawn(limited, () => undefined))).toEqual([t("chat.openTerminal")]);
		// No reset, or one that passed: the failed turn's card, as before.
		for (const plain of [at(), at(Date.now() - 1)]) {
			const failed = drawn(plain, () => run);
			expect(failed.limit).toBe(false);
			expect(failed.lines).toEqual([t("agents.chat.lifecycle.turn_failed")]);
			expect(words(failed)).toEqual([t("chat.openTerminal")]);
		}
	});

	it("keeps the dialog of a terminal agent as an older computer sends it (#4708)", () => {
		const list = listOf([agent("asks", "input", { presentation: { terminalDialog: true } })], ["asks"]);
		const node = renderTalkAsk(talkAsk(list, talkKey("asks"))!, {}, { open, openTerminal, switchAccount: () => () => {} });
		expect(node?.classList).not.toContain("talk-ask--limit");
		expect(node?.querySelector(".needs-you__ask")?.textContent).toBe(t("home.needsYou.dialog"));
		expect([...(node?.querySelectorAll("button") ?? [])].map((each) => each.textContent)).toEqual([t("chat.openTerminal")]);
	});

	it("leads to a terminal agent's terminal, whose computer sends no reason", () => {
		const { node, says, button } = draw(agent("errs", "error"));
		expect(node?.classList).toContain("talk-ask--failed");
		expect(says).toBe(t("agents.chat.lifecycle.turn_failed"));
		expect(button?.textContent).toBe(t("chat.openTerminal"));
	});

	it("shows a terminal agent stopped at a usage limit in the person-wait accent (#4724)", () => {
		const future = Date.now() + 2 * 3_600_000;
		const withTime = agent("errs", "error", { presentation: { atLimit: true, limitResetsAtMs: future } as never });
		const withoutTime = agent("errs", "error", { presentation: { atLimit: true } as never });
		const drawWithSwitch = (session: HubProbeSession) => {
			const list = listOf([session], ["errs"]);
			const card = talkAsk(list, talkKey("errs"));
			const run = vi.fn();
			const node = card && renderTalkAsk(card, {}, { open, openTerminal, retryTurn, switchAccount: () => run });
			return {
				node,
				lines: [...(node?.querySelectorAll("[role=status] p") ?? [])].map((line) => line.textContent),
				buttons: [...(node?.querySelectorAll("button") ?? [])].map((button) => button.textContent),
			};
		};
		const plain = drawWithSwitch(withoutTime);
		expect(plain.node?.classList).toContain("talk-ask--limit");
		expect(plain.lines).toEqual([t("agents.status.limitReached")]);
		expect(plain.buttons).toEqual([t("account.action"), t("chat.openTerminal")]);

		const timed = drawWithSwitch(withTime);
		expect(timed.node?.classList).toContain("talk-ask--limit");
		expect(timed.lines).toEqual([
			t("agents.chat.turnFailure.usageLimit"),
			t("agents.chat.turnFailure.resets", { time: dayAndClockIn("en", future, Date.now()) }),
		]);
		expect(timed.buttons).toEqual([t("account.action"), t("chat.openTerminal")]);
	});
});
