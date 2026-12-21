import { afterEach, beforeEach, describe, expect, it, type Mock, vi } from "vitest";
import { AGENT_CHAT_PAGE } from "./agentChat";
import type {
	AgentChatTimelineAnswer,
	ConversationCursor,
	ConversationTranscriptAnswer,
	HubProbe,
	HubProbeSession,
} from "./ipc";

const native = vi.hoisted(() => ({
	hubList: vi.fn(),
	hubLayouts: vi.fn(),
	listServers: vi.fn(),
	takeSessionCensus: vi.fn(),
	hubOpen: vi.fn(),
	hubConversationTranscript: vi.fn(),
	attachHubSession: vi.fn(),
	hubAgentChatTimeline: vi.fn(),
	// Outside the app shell no native command answers (`sharedReadMarks.ts`
	// calls one directly).
	invoke: vi.fn(async (_command: string, _args?: unknown): Promise<unknown> => {
		throw new Error("no native shell");
	}),
}));
vi.mock("./ipc", () => ({ ipc: native }));
vi.mock("@tauri-apps/api/core", () => ({
	invoke: (command: string, args?: unknown) => native.invoke(command, args),
}));

import { startApp } from "./app";
import { renderHomeScreen, type CensusModel } from "./censusView";
import { answerLine, createFinalResponseReader } from "./finalResponses";
import {
	FINISHED_CANDIDATE_LIMIT,
	type FinishedCard,
	homeRows,
	RECENTLY_FINISHED_LIMIT,
	RECENTLY_FINISHED_WINDOW_MS,
	readMarkKey,
	recentlyFinished,
} from "./homeProjection";
import { t } from "./i18n";

const now = 1_700_000_000_000;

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
		provider_id: "codex",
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
		...patch,
		presentation: {
			displayState: displayState as never,
			activityAt: now - 60_000,
			projectName: "Dure",
			kind: "agent",
			provider: "codex",
			...patch.presentation,
		},
	};
}

/** A chat-owned agent's row, as `chat_session_row` (`mobile/src-tauri`) makes
 * it: no Hmux session, so no workspace, no epoch and no transcript. */
function chatSession(
	id: string,
	displayState: string,
	patch: Partial<HubProbeSession> = {},
): HubProbeSession {
	return session(id, displayState, {
		session_class: "chat_owned",
		workspace_id: "",
		terminal_epoch: "",
		conversation: false,
		agent_chat: true,
		...patch,
	});
}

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

const finishedOf = (sessions: HubProbeSession[], reachable = true) =>
	recentlyFinished(homeRows(model(sessions, reachable), now).rows, now);
const ids = (cards: readonly FinishedCard[]) => cards.map((card) => card.view.row.sessionId);

const cursor = (turns: number): ConversationCursor => ({
	terminal_epoch: "epoch",
	conversation_id: "conversation",
	turn_completed_count: turns,
	turn_open: false,
	runtime_revision: turns,
});
const transcript = (finalResponse: string | null, turns = 1): ConversationTranscriptAnswer => ({
	outcome: "transcript",
	entries: [],
	final_response: finalResponse,
	history_complete: false,
	cursor: cursor(turns),
});
const chatTimeline = (answer: string | null): AgentChatTimelineAnswer => ({
	outcome: "timeline",
	timeline: {
		provider_id: "claude",
		items: [
			{ kind: "message", sequence: 1, role: "user", text: "Run the checks" },
			{ kind: "tool", sequence: 2, name: "Bash", state: "completed" },
			...(answer === null
				? []
				: [{ kind: "message", sequence: 3, role: "agent", text: answer } as const]),
		],
		history_complete: true,
		latest: 4,
		turn: null,
		pending: [],
		queued: [],
	},
});
const unchanged: ConversationTranscriptAnswer = {
	outcome: "unchanged",
	entries: [],
	history_complete: false,
};

describe("recentlyFinished", () => {
	it("lists idle agents across Spaces, newest first", () => {
		const cards = finishedOf([
			session("oldest", "waiting", { presentation: { activityAt: now - 50_000_000 } }),
			session("working", "working"),
			session("asks", "input"),
			session("blocked", "blocked"),
			session("newest", "waiting", { presentation: { activityAt: now - 1_000 } }),
			session("middle", "waiting", { presentation: { activityAt: now - 30_000 } }),
			session("older", "waiting", { presentation: { activityAt: now - 40_000 } }),
		]);
		expect(ids(cards)).toEqual(["newest", "middle", "older", "oldest"]);
		expect(cards[0].source).toMatchObject({ kind: "hub", hubId: "qa-hub" });
		expect(cards[0].key).toBe(JSON.stringify(["qa-hub", "this-laptop", "qa", "newest"]));
	});

	it("asks no more than a few agents for the cards' answers", () => {
		const many = Array.from({ length: FINISHED_CANDIDATE_LIMIT + 4 }, (_, index) =>
			session(`agent-${index}`, "waiting", { presentation: { activityAt: now - index * 1_000 } }),
		);
		expect(ids(finishedOf(many))).toEqual(
			many.slice(0, FINISHED_CANDIDATE_LIMIT).map((row) => row.session_id),
		);
	});

	it("lists a chat-owned agent beside the terminal ones", () => {
		const cards = finishedOf([
			session("terminal", "waiting", { presentation: { activityAt: now - 30_000 } }),
			chatSession("chat", "waiting", { presentation: { activityAt: now - 1_000 } }),
			chatSession("chat-working", "working"),
			chatSession("chat-asks", "blocked"),
		]);
		expect(ids(cards)).toEqual(["chat", "terminal"]);
	});

	it("leaves out agents whose answer this phone cannot read, or that finished long ago", () => {
		expect(
			finishedOf([
				session("no-chat", "waiting", { conversation: false }),
				session("older-computer", "waiting", { conversation: undefined }),
				session("gone", "waiting", { ready: false }),
				session("stale", "waiting", {
					presentation: { activityAt: now - RECENTLY_FINISHED_WINDOW_MS - 1 },
				}),
				session("never", "waiting", { presentation: { activityAt: undefined } }),
				session("exited", "exited"),
			]),
		).toEqual([]);
		expect(finishedOf([session("offline", "waiting")], false)).toEqual([]);
	});

	it("leaves out a result the person is done with until the agent's next turn", () => {
		const finished = (activityAt: number) =>
			session("done", "waiting", { presentation: { activityAt } });
		const rows = (sessions: HubProbeSession[]) => homeRows(model(sessions), now).rows;
		const key = JSON.stringify(["qa-hub", "this-laptop", "qa", "done"]);
		const seen = new Map([[key, now - 60_000]]);

		expect(ids(recentlyFinished(rows([finished(now - 60_000)]), now, seen))).toEqual([]);
		// An earlier turn the person saw hides nothing of this one.
		expect(ids(recentlyFinished(rows([finished(now - 1_000)]), now, seen))).toEqual(["done"]);
		// Another agent's record is no record of this one.
		expect(
			ids(recentlyFinished(rows([finished(now - 60_000)]), now, new Map([["other", now]]))),
		).toEqual(["done"]);
		// A seen result leaves the next ones listed.
		const four = [
			finished(now - 1_000),
			session("b", "waiting", { presentation: { activityAt: now - 2_000 } }),
			session("c", "waiting", { presentation: { activityAt: now - 3_000 } }),
			session("d", "waiting", { presentation: { activityAt: now - 4_000 } }),
		];
		expect(ids(recentlyFinished(rows(four), now))).toEqual(["done", "b", "c", "d"]);
		expect(ids(recentlyFinished(rows(four), now, new Map([[key, now - 1_000]])))).toEqual([
			"b",
			"c",
			"d",
		]);
	});

	it("leaves out a result read on the computer, by its backend's turns, whatever the clocks say", () => {
		const read = (turns: number, readThrough?: number) =>
			session("done", "waiting", {
				presentation: {
					read: {
						terminalEpoch: "epoch-done",
						turns,
						...(readThrough === undefined ? {} : { readThrough }),
					},
				},
			});
		// Read through the newest finished turn on the computer: no card.
		expect(ids(finishedOf([read(3, 3)]))).toEqual([]);
		// The agent finished a turn since: its card comes back.
		expect(ids(finishedOf([read(4, 3)]))).toEqual(["done"]);
		expect(ids(finishedOf([read(4)]))).toEqual(["done"]);
		// A new Host whose starting result was read: no card.
		expect(ids(finishedOf([read(0, 0)]))).toEqual([]);
		// One nothing was read in says nothing of the result from before it,
		// and neither does an older computer: the phone's own record decides.
		expect(ids(finishedOf([read(0)]))).toEqual(["done"]);
		expect(ids(finishedOf([session("done", "waiting")]))).toEqual(["done"]);
		const key = JSON.stringify(["qa-hub", "this-laptop", "qa", "done"]);
		const rows = homeRows(model([read(4, 3)]), now).rows;
		expect(ids(recentlyFinished(rows, now, new Map([[key, now]])))).toEqual([]);
	});

	it("goes by the mark alone where the computer takes marks, raised by what this phone sent", () => {
		const marked = (turns: number, readThrough?: number) =>
			session("done", "waiting", {
				mark_read: true,
				presentation: {
					agentId: "agent-done",
					read: {
						terminalEpoch: "epoch-done",
						turns,
						...(readThrough === undefined ? {} : { readThrough }),
					},
				},
			});
		const rows = (row: HubProbeSession) => homeRows(model([row]), now).rows;
		const key = JSON.stringify(["qa-hub", "this-laptop", "qa", "done"]);
		const seenNow = new Map([[key, now]]);
		const sent = (count: string, readThrough: number) =>
			new Map([[readMarkKey("qa-hub", "agent-done", count), readThrough]]);

		// A turn nobody read is a card, whatever this phone's clock recorded.
		expect(ids(recentlyFinished(rows(marked(4, 3)), now, seenNow))).toEqual(["done"]);
		// Read here: the mark this phone sent counts before the next catalog.
		expect(
			ids(recentlyFinished(rows(marked(4, 3)), now, new Map(), sent("epoch-done", 4))),
		).toEqual([]);
		expect(
			ids(recentlyFinished(rows(marked(4, 3)), now, new Map(), sent("epoch-before", 9))),
		).toEqual(["done"]);
		expect(
			ids(recentlyFinished(rows(marked(4)), now, new Map(), sent("epoch-done", 4))),
		).toEqual([]);
		// Nobody marked this count: the phone's own record decides.
		expect(ids(recentlyFinished(rows(marked(4)), now, seenNow))).toEqual([]);
		expect(ids(recentlyFinished(rows(marked(4)), now))).toEqual(["done"]);
	});
});

describe("answerLine", () => {
	it("is the answer's first line as plain text", () => {
		expect(answerLine("Done. All 12 tests pass.\nSecond line.")).toBe("Done. All 12 tests pass.");
		expect(answerLine("\n\n## Summary\n\nFixed it.")).toBe("Summary");
		expect(answerLine("**Merged** PR `#42`.")).toBe("Merged PR #42.");
		expect(answerLine("- first item\n- second")).toBe("first item");
		expect(answerLine("```\n\n```\n\n```sh\npnpm test\n```")).toBe("pnpm test");
		expect(answerLine("   spaced    out   ")).toBe("spaced out");
		expect(answerLine("  \n ")).toBeUndefined();
		expect([...(answerLine("가".repeat(400)) ?? "")]).toHaveLength(280);
	});
});

describe("the final response reader", () => {
	const card = (id: string, activityAt = now - 60_000, epoch = `epoch-${id}`) =>
		finishedOf([
			session(id, "waiting", { terminal_epoch: epoch, presentation: { activityAt } }),
		])[0];
	async function settle(): Promise<void> {
		for (let tick = 0; tick < 10; tick += 1) await Promise.resolve();
	}
	const target = (id: string) => ({ boxId: "this-laptop", workspaceId: "qa", sessionId: id });
	/** A computer that answers for transcripts with `read`, and for chats with `timeline`. */
	const computer = (read: Mock, timeline: Mock = vi.fn()) => ({
		hubConversationTranscript: read,
		hubAgentChatTimeline: timeline,
	});

	it("reads once per finished turn, with the last cursor, and says when a line changes", async () => {
		const read = vi.fn().mockResolvedValue(transcript("All green.\nDetails…"));
		const changed = vi.fn();
		const reader = createFinalResponseReader({ computer: computer(read), changed });
		const first = card("a");

		reader.observe([first]);
		expect(read).toHaveBeenCalledWith("qa-hub", target("a"), undefined, 0);
		await settle();
		expect(reader.lines()).toEqual({ [first.key]: "All green." });
		expect(changed).toHaveBeenCalledTimes(1);

		// The same row again: nothing moved, nothing is asked.
		reader.observe([card("a")]);
		await settle();
		expect(read).toHaveBeenCalledTimes(1);

		// It moved: asked with the cursor, and an unchanged turn keeps its line.
		read.mockResolvedValueOnce(unchanged);
		reader.observe([card("a", now - 1_000)]);
		await settle();
		expect(read).toHaveBeenLastCalledWith("qa-hub", target("a"), cursor(1), 0);
		expect(reader.lines()).toEqual({ [first.key]: "All green." });
		expect(changed).toHaveBeenCalledTimes(1);

		// A replaced process is asked again too, and a new answer replaces the line.
		read.mockResolvedValueOnce(transcript("Second turn done.", 2));
		reader.observe([card("a", now - 1_000, "epoch-new")]);
		await settle();
		expect(reader.lines()).toEqual({ [first.key]: "Second turn done." });
		expect(changed).toHaveBeenCalledTimes(2);
	});

	/** A full Host's own hub and a computer bring one agent's card by turns
	 * (#2247): one key, so the answer stays, and each is read on its own. */
	it("keeps the answer when another computer brings the card, and reads that one from the start", async () => {
		const read = vi.fn().mockResolvedValueOnce(transcript("All green."));
		const reader = createFinalResponseReader({ computer: computer(read), changed: () => {} });
		const first = card("a");
		const from = (hubId: string, activityAt: number): FinishedCard => {
			const other = card("a", activityAt);
			return { ...other, key: first.key, source: { ...other.source, hubId } };
		};
		reader.observe([first]);
		await settle();
		let answered: (answer: unknown) => void = () => {};
		read.mockReturnValueOnce(new Promise((resolve) => { answered = resolve; }));
		reader.observe([from("host-hub", now - 1_000)]);
		expect(reader.lines()).toEqual({ [first.key]: "All green." });
		expect(read).toHaveBeenLastCalledWith("host-hub", target("a"), undefined, 0);

		// The first computer again, while the other still answers: where that
		// one was read to is not where this one goes on from.
		reader.observe([from("qa-hub", now - 500)]);
		answered(transcript("All green.", 7));
		await settle();
		expect(read).toHaveBeenLastCalledWith("qa-hub", target("a"), undefined, 0);
	});

	it("shows nothing for a turn without an answer or a refused read", async () => {
		const read = vi.fn().mockResolvedValueOnce(transcript("Done."));
		const reader = createFinalResponseReader({ computer: computer(read), changed: () => {} });
		reader.observe([card("a")]);
		await settle();
		expect(Object.keys(reader.lines())).toHaveLength(1);

		read.mockResolvedValueOnce(transcript(null, 2));
		reader.observe([card("a", now - 2_000)]);
		await settle();
		expect(reader.lines()).toEqual({});

		read.mockResolvedValueOnce({ outcome: "refused", entries: [], history_complete: false, code: "transcript_unavailable" });
		reader.observe([card("a", now - 1_000)]);
		await settle();
		expect(reader.lines()).toEqual({});
		// A refusal drops the cursor: the next read asks from the start.
		read.mockResolvedValueOnce(transcript("Back."));
		reader.observe([card("a", now - 500)]);
		await settle();
		expect(read).toHaveBeenLastCalledWith("qa-hub", target("a"), undefined, 0);
	});

	it("reads a chat-owned agent's answer from its timeline, once per finished turn", async () => {
		const read = vi.fn();
		const timeline = vi.fn();
		const reader = createFinalResponseReader({ computer: computer(read, timeline), changed: () => {} });
		const chat = (activityAt: number) =>
			finishedOf([chatSession("a", "waiting", { presentation: { activityAt } })])[0];
		const first = chat(now - 60_000);

		timeline.mockResolvedValueOnce(chatTimeline("**Shipped** the fix.\nDetails…"));
		reader.observe([first]);
		expect(timeline).toHaveBeenCalledWith(
			"qa-hub",
			{ boxId: "this-laptop", agentId: "a" },
			undefined,
			AGENT_CHAT_PAGE,
		);
		await settle();
		expect(reader.lines()).toEqual({ [first.key]: "Shipped the fix." });
		reader.observe([chat(now - 60_000)]);
		await settle();
		expect(timeline).toHaveBeenCalledTimes(1);

		// An answer this phone can't read changes nothing.
		timeline.mockResolvedValueOnce({ outcome: "unknown" });
		reader.observe([chat(now - 30_000)]);
		await settle();
		expect(reader.lines()).toEqual({ [first.key]: "Shipped the fix." });

		// A turn that only ran tools has no answer, and neither has a refused read.
		timeline.mockResolvedValueOnce(chatTimeline(null));
		reader.observe([chat(now - 20_000)]);
		await settle();
		expect(reader.lines()).toEqual({});
		timeline.mockResolvedValueOnce(chatTimeline("Back."));
		reader.observe([chat(now - 10_000)]);
		await settle();
		expect(reader.lines()).toEqual({ [first.key]: "Back." });
		timeline.mockResolvedValueOnce({ outcome: "refused", code: "agent_not_found" });
		reader.observe([chat(now - 1_000)]);
		await settle();
		expect(reader.lines()).toEqual({});
		expect(read).not.toHaveBeenCalled();
	});

	it("asks again at the next look when the computer could not read an answer just then", async () => {
		const read = vi.fn().mockResolvedValueOnce({ outcome: "refused", code: "unavailable" });
		const timeline = vi.fn().mockResolvedValueOnce({ outcome: "refused", code: "unavailable" });
		const reader = createFinalResponseReader({ computer: computer(read, timeline), changed: () => {} });
		const cards = finishedOf([session("terminal", "waiting"), chatSession("chat", "waiting")]);
		reader.observe(cards);
		await settle();
		expect(reader.lines()).toEqual({});
		// Nothing moved, but neither read was an answer.
		read.mockResolvedValueOnce(transcript("All green."));
		timeline.mockResolvedValueOnce(chatTimeline("Shipped."));
		reader.observe(cards);
		await settle();
		expect(Object.values(reader.lines()).sort()).toEqual(["All green.", "Shipped."]);
		reader.observe(cards);
		await settle();
		expect([read.mock.calls.length, timeline.mock.calls.length]).toEqual([2, 2]);
	});

	it("gives the place of an agent that left no answer to the next one", async () => {
		expect(RECENTLY_FINISHED_LIMIT).toBe(3);
		const at = (seconds: number) => ({ presentation: { activityAt: now - seconds * 1_000 } });
		const read = vi.fn(async (_hub: string, { sessionId }: { sessionId: string }) =>
			transcript(`${sessionId} is done.`),
		);
		const timeline = vi.fn().mockResolvedValue(chatTimeline(null));
		const reader = createFinalResponseReader({ computer: computer(read, timeline), changed: () => {} });
		// Three canceled chats are newer than every answered agent.
		const cards = finishedOf([
			chatSession("x", "waiting", at(1)),
			chatSession("y", "waiting", at(2)),
			chatSession("z", "waiting", at(3)),
			session("a", "waiting", at(4)),
			session("b", "waiting", at(5)),
			session("c", "waiting", at(6)),
			session("d", "waiting", at(7)),
		]);
		reader.observe(cards);
		// The first three places only: the rest wait to hear what those hold.
		expect([timeline.mock.calls.length, read.mock.calls.length]).toEqual([3, 0]);
		for (let round = 0; round < 4; round += 1) await settle();
		expect(Object.values(reader.lines())).toEqual(["a is done.", "b is done.", "c is done."]);
		// The places are filled: the fourth answer is never asked for.
		reader.observe(cards);
		await settle();
		expect([timeline.mock.calls.length, read.mock.calls.length]).toEqual([3, 3]);
	});

	it("forgets an agent home stops listing, so its next turn never shows the old answer", async () => {
		const read = vi.fn().mockResolvedValue(transcript("Old answer."));
		const reader = createFinalResponseReader({ computer: computer(read), changed: () => {} });
		const listed = card("a");
		reader.observe([listed]);
		await settle();

		// Working again: no longer listed.
		reader.observe([]);
		expect(reader.lines()).toEqual({});
		// Finished again with the same activity time: read afresh, shown only once it lands.
		let land: (answer: ConversationTranscriptAnswer) => void = () => {};
		read.mockReturnValueOnce(new Promise((resolve) => { land = resolve; }));
		reader.observe([card("a")]);
		expect(read).toHaveBeenLastCalledWith("qa-hub", target("a"), undefined, 0);
		expect(reader.lines()).toEqual({});
		land(transcript("New answer.", 2));
		await settle();
		expect(reader.lines()).toEqual({ [listed.key]: "New answer." });
	});

	it("asks once more after a read the row moved under, and again after a lost one", async () => {
		let land: (answer: ConversationTranscriptAnswer) => void = () => {};
		const read = vi.fn().mockReturnValueOnce(new Promise((resolve) => { land = resolve; }));
		const reader = createFinalResponseReader({ computer: computer(read), changed: () => {} });
		reader.observe([card("a")]);
		reader.observe([card("a", now - 1_000)]);
		reader.observe([card("a", now - 500)]);
		expect(read).toHaveBeenCalledTimes(1);
		read.mockResolvedValueOnce(transcript("Latest.", 2));
		land(transcript("Earlier.", 1));
		await settle();
		expect(read).toHaveBeenCalledTimes(2);
		expect(read).toHaveBeenLastCalledWith("qa-hub", target("a"), cursor(1), 0);
		expect(Object.values(reader.lines())).toEqual(["Latest."]);

		read.mockRejectedValueOnce(new Error("conversation_no_answer"));
		reader.observe([card("a", now - 100)]);
		await settle();
		expect(Object.values(reader.lines())).toEqual(["Latest."]);
		read.mockResolvedValueOnce(transcript("Retried.", 3));
		reader.observe([card("a", now - 100)]);
		await settle();
		expect(read).toHaveBeenCalledTimes(4);
		expect(Object.values(reader.lines())).toEqual(["Retried."]);
	});
});

describe("the Recently finished section on home", () => {
	// Home draws against the clock; the fixtures finished a minute before `now`.
	beforeEach(() => vi.useFakeTimers({ now }));
	afterEach(() => vi.useRealTimers());
	function draw(sessions: HubProbeSession[], answers: Record<string, string>) {
		const open = vi.fn();
		const readFinished = vi.fn();
		document.body.replaceChildren(
			renderHomeScreen(
				{ ...model(sessions), finishedAnswers: answers },
				{
					open,
					readFinished,
					selectDesktop: () => {},
					pair: () => {},
					settings: () => {},
					refresh: () => {},
					hold: () => {},
				},
			),
		);
		return { open, readFinished };
	}
	const keyOf = (id: string) => JSON.stringify(["qa-hub", "this-laptop", "qa", id]);
	const section = () => document.querySelector(".finished");

	it("asks for the listed agents' answers and shows only the ones that have one", () => {
		const { readFinished } = draw(
			[session("done", "waiting"), session("quiet", "waiting"), session("working", "working")],
			{ [keyOf("done")]: "Shipped the fix." },
		);
		expect(readFinished).toHaveBeenCalledTimes(1);
		expect(ids(readFinished.mock.calls[0][0])).toEqual(["done", "quiet"]);
		expect(section()?.querySelector(".group-heading")?.textContent).toBe(
			`${t("home.finished.title")}1`,
		);
		const cards = document.querySelectorAll(".finished__card");
		expect(cards).toHaveLength(1);
		expect(cards[0].querySelector(".home-card__agent")?.textContent).toBe("Agent done");
		expect(cards[0].querySelector(".home-card__project")?.textContent).toBe("Dure");
		expect(cards[0].querySelector(".finished__answer")?.textContent).toBe("Shipped the fix.");
		expect(cards[0].querySelector(".finished__when")?.textContent).not.toBe("");
	});

	it("shows the newest three that have an answer", () => {
		const at = (seconds: number) => ({ presentation: { activityAt: now - seconds * 1_000 } });
		draw(
			["a", "quiet", "b", "c", "d"].map((id, index) => session(id, "waiting", at(index + 1))),
			Object.fromEntries(["a", "b", "c", "d"].map((id) => [keyOf(id), `${id} is done.`])),
		);
		const shown = [...document.querySelectorAll<HTMLElement>(".finished__card")];
		expect(shown.map((card) => card.dataset.finished)).toEqual(["a", "b", "c"]);
	});

	it("is absent without an answer, and the list below keeps every row", () => {
		draw([session("done", "waiting"), session("working", "working")], {});
		expect(section()).toBeNull();
		// Both are of one project, the tab home opens on.
		expect(document.querySelectorAll(".session-row")).toHaveLength(2);
	});

	it("sits under Needs you and above the list, and opens the agent", () => {
		const { open } = draw(
			[session("done", "waiting"), session("ask", "input")],
			{ [keyOf("done")]: "Shipped." },
		);
		const body = document.querySelector(".home__body")!;
		const order = [...body.children].map((child) => child.className.split(" ").pop());
		expect(order.indexOf("needs-you")).toBeLessThan(order.indexOf("finished"));
		expect(order.indexOf("finished")).toBeLessThan(order.indexOf("home__list"));
		document.querySelector<HTMLButtonElement>(".finished__open")!.click();
		expect(open).toHaveBeenCalledWith(expect.objectContaining({ kind: "hub", hubId: "qa-hub" }));
		expect(open.mock.calls[0][0].session.session_id).toBe("done");
	});
});

describe("dismissing a result on home", () => {
	beforeEach(() => vi.useFakeTimers({ now }));
	afterEach(() => vi.useRealTimers());
	const keyOf = (id: string) => JSON.stringify(["qa-hub", "this-laptop", "qa", id]);
	function draw(ids: string[], dismissFinished?: (card: FinishedCard) => void) {
		const open = vi.fn();
		document.body.replaceChildren(
			renderHomeScreen(
				{
					...model(ids.map((id) => session(id, "waiting"))),
					finishedAnswers: Object.fromEntries(ids.map((id) => [keyOf(id), `${id} shipped.`])),
				},
				{
					open,
					dismissFinished,
					selectDesktop: () => {},
					pair: () => {},
					settings: () => {},
					refresh: () => {},
					hold: () => {},
				},
			),
		);
		return { open };
	}
	const closeOf = (id: string) =>
		document.querySelector<HTMLButtonElement>(`[data-finished="${id}"] .finished__dismiss`);

	it("puts a named close button after the time, which leaves the card, then dismisses it", async () => {
		const dismiss = vi.fn();
		const { open } = draw(["a", "b"], dismiss);
		const close = closeOf("a")!;
		expect(close.getAttribute("aria-label")).toBe(t("home.finished.dismiss", { agent: "Agent a" }));
		expect(close.type).toBe("button");
		// Beside the card's open button, never inside it.
		expect(close.closest(".finished__open")).toBeNull();
		close.click();
		const card = document.querySelector<HTMLElement>('[data-finished="a"]')!;
		expect(card.hasAttribute("data-leaving")).toBe(true);
		expect(dismiss).not.toHaveBeenCalled();
		// A second press while it leaves does nothing more.
		close.click();
		await vi.advanceTimersByTimeAsync(60);
		// Slid out: its height closes, with the gap to the card below.
		expect(card.hasAttribute("data-collapsing")).toBe(true);
		expect(card.style.height).toBe("0px");
		await vi.advanceTimersByTimeAsync(60);
		expect(dismiss).toHaveBeenCalledTimes(1);
		expect(dismiss.mock.calls[0][0].key).toBe(keyOf("a"));
		expect(open).not.toHaveBeenCalled();
	});

	it("takes the section with the last card", async () => {
		const dismiss = vi.fn();
		draw(["a"], dismiss);
		closeOf("a")!.click();
		await vi.advanceTimersByTimeAsync(60);
		expect(document.querySelector(".finished")?.hasAttribute("data-collapsing")).toBe(true);
		await vi.advanceTimersByTimeAsync(60);
		expect(dismiss).toHaveBeenCalledTimes(1);
	});

	it("draws no close button where nothing dismisses", () => {
		draw(["a"]);
		expect(document.querySelector('[data-finished="a"]')).not.toBeNull();
		expect(closeOf("a")).toBeNull();
	});
});

describe("Recently finished in the app", () => {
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
	async function settle(): Promise<void> {
		for (let i = 0; i < 5; i += 1) {
			await vi.dynamicImportSettled();
			for (let tick = 0; tick < 20; tick += 1) await Promise.resolve();
		}
	}
	let root: HTMLElement;
	let dispose: (() => void) | undefined;
	const finishedAt = Date.now() - 60_000;
	const done = () => session("done", "waiting", { presentation: { activityAt: finishedAt } });
	const card = () => root.querySelector('[data-finished="done"]');

	beforeEach(() => {
		vi.useFakeTimers({ now: Date.now() });
		vi.clearAllMocks();
		localStorage.clear();
		Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
		native.hubList.mockResolvedValue([hub]);
		native.hubLayouts.mockResolvedValue({});
		native.listServers.mockResolvedValue({ version: 3, servers: [] });
		native.takeSessionCensus.mockResolvedValue([]);
		native.hubOpen.mockResolvedValue(probe([done()]));
		native.hubConversationTranscript.mockResolvedValue(
			transcript("## Result\n\nAll 48 checks passed."),
		);
		native.hubAgentChatTimeline.mockResolvedValue(chatTimeline("All 48 checks passed."));
		root = document.createElement("div");
		document.body.replaceChildren(root);
	});
	afterEach(() => {
		dispose?.();
		dispose = undefined;
		root.remove();
		vi.useRealTimers();
	});

	it("reads the answer only, shows its first line, and asks again only when the agent moves", async () => {
		dispose = startApp(root);
		await settle();
		expect(native.hubConversationTranscript).toHaveBeenCalledWith(
			"qa-hub",
			{ boxId: "this-laptop", workspaceId: "qa", sessionId: "done" },
			undefined,
			0,
		);
		expect(card()?.querySelector(".finished__answer")?.textContent).toBe("Result");

		// The 2 s catalog reads that find it unmoved ask nothing more.
		await vi.advanceTimersByTimeAsync(4_100);
		expect(native.hubOpen.mock.calls.length).toBeGreaterThan(1);
		expect(native.hubConversationTranscript).toHaveBeenCalledTimes(1);

		// Working on a new prompt: the card leaves at once.
		native.hubOpen.mockResolvedValue(probe([session("done", "working")]));
		await vi.advanceTimersByTimeAsync(2_100);
		expect(card()).toBeNull();
		expect(root.querySelector('[data-session-id="done"]')).not.toBeNull();
	});

	it("leaves out a result once the person opened its agent here, until its next turn", async () => {
		// A chat-owned agent opens on its chat at once, with no terminal to attach.
		const chatAgent = (activityAt: number) =>
			chatSession("done", "waiting", { presentation: { activityAt } });
		native.hubOpen.mockResolvedValue(probe([chatAgent(finishedAt)]));
		dispose = startApp(root);
		await settle();
		expect(card()?.querySelector(".finished__answer")?.textContent).toBe("All 48 checks passed.");
		expect(native.hubConversationTranscript).not.toHaveBeenCalled();
		root.querySelector<HTMLButtonElement>('[data-finished="done"] .finished__open')!.click();
		await settle();
		const back = root.querySelector<HTMLButtonElement>(`button[aria-label="${t("뒤로")}"]`);
		expect(back).not.toBeNull();
		// Seen while it is open: the list beside a wide window's chat drops it too.
		expect(card()).toBeNull();
		// While the person reads it, the agent takes another prompt and finishes
		// it. The phone reads no catalog with the agent's screen up.
		const openedAt = Date.now();
		native.hubOpen.mockResolvedValue(probe([chatAgent(openedAt + 5_000)]));
		const reads = native.hubOpen.mock.calls.length;
		await vi.advanceTimersByTimeAsync(10_000);
		await settle();
		expect(native.hubOpen.mock.calls.length).toBe(reads);
		back!.click();
		await settle();
		expect(root.querySelector(`button[aria-label="${t("뒤로")}"]`)).toBeNull();
		// Home reads the catalog again and finds the result watched arrive.
		await vi.advanceTimersByTimeAsync(2_100);
		await settle();
		expect(native.hubOpen.mock.calls.length).toBeGreaterThan(reads);
		expect(card()).toBeNull();
		expect(root.querySelector('[data-session-id="done"]')).not.toBeNull();

		// Its next finished turn is a result again.
		native.hubOpen.mockResolvedValue(probe([chatAgent(Date.now())]));
		await vi.advanceTimersByTimeAsync(2_100);
		await settle();
		expect(card()).not.toBeNull();
	});

	/** The phone is paired with a full Host and with a computer that lists the
	 * Host's agents too (#2247): one row and one card, whichever answers, and
	 * what the person saw by the one is seen by the other. */
	it("keeps a Host's agent one row and one card as its hub goes away and comes back", async () => {
		const account = { user: "dev", host_key_fingerprints: ["SHA256:key"] };
		native.hubList.mockResolvedValue([hub, { ...hub, id: "host-hub", box_label: "Build box", account }]);
		const chat = (patch: Partial<HubProbeSession>) =>
			chatSession("done", "waiting", { presentation: { activityAt: finishedAt }, ...patch });
		let away = false;
		native.hubOpen.mockImplementation(async (id: string) => {
			if (id === "qa-hub")
				return {
					...probe([chat({ runs_on: "ssh:build" })]),
					// Away, the computer can't read the box either: the phone adds what
					// it last said of it (Rust `HubProbe::teach`).
					boxes: [{ ...account, box_id: "ssh:build" }],
				};
			if (away) throw { code: "connect_failed", message: "away" };
			return { ...probe([chat({})]), id: "host-hub", layout: null };
		});
		const asked = () => native.hubAgentChatTimeline.mock.calls.map(([id]) => id);
		const rows = () => root.querySelectorAll('[data-session-id="done"]').length;
		dispose = startApp(root);
		await settle();
		expect([rows(), root.querySelectorAll(".finished__card").length]).toEqual([1, 1]);
		expect(asked()).toHaveLength(1);

		away = true;
		await vi.advanceTimersByTimeAsync(2_100);
		await settle();
		// The computer's row stands in, with the answer already read.
		expect([rows(), root.querySelectorAll(".finished__card").length]).toEqual([1, 1]);
		expect(card()?.querySelector(".finished__answer")?.textContent).toBe("All 48 checks passed.");
		root.querySelector<HTMLButtonElement>('[data-finished="done"] .finished__open')!.click();
		await settle();
		expect(card()).toBeNull();

		away = false;
		root.querySelector<HTMLButtonElement>(`button[aria-label="${t("뒤로")}"]`)!.click();
		await vi.advanceTimersByTimeAsync(4_100);
		await settle();
		expect(rows()).toBe(1);
		expect(card()).toBeNull();
	});

	/** The moment a full Host's own hub is for: the computer is off and the
	 * phone starts the app again. The Host's agent stands where the person
	 * pinned it on that computer. */
	it("keeps a Host's agent pinned over a launch with the computer off", async () => {
		const account = { user: "dev", host_key_fingerprints: ["SHA256:key"] };
		native.hubList.mockResolvedValue([hub, { ...hub, id: "host-hub", box_label: "Build box", account }]);
		const row = (name: string, patch: Partial<HubProbeSession>, pinned?: true) =>
			session("done", "working", { session_name: name, ...patch, presentation: { pinned, ...(pinned ? { titleGiven: true } : {}) } });
		let off = false;
		native.hubOpen.mockImplementation(async (id: string) => {
			if (id === "host-hub") return { ...probe([row("Started as", {})]), id, layout: null };
			if (off) throw { code: "connect_failed", message: "off" };
			return { ...probe([row("Renamed here", { box_id: "ssh:build" }, true)]), boxes: [{ ...account, box_id: "ssh:build" }] };
		});
		const listed = () => ({
			names: [...root.querySelectorAll('[data-session-id="done"] .session-row__title')].map(
				(title) => title.textContent,
			),
			pinned: [...root.querySelectorAll(".list__heading")].some((heading) =>
				heading.textContent?.includes(t("spaces.pane.pinned")),
			),
		});
		dispose = startApp(root);
		await settle();
		expect(listed()).toEqual({ names: ["Renamed here"], pinned: true });

		dispose();
		off = true;
		dispose = startApp(root);
		await settle();
		// No title is written to the phone: until the computer answers, the
		// name is the one the Host knows.
		expect(listed()).toEqual({ names: ["Started as"], pinned: true });
	});

	it("on a computer that takes marks, a result watched landing stays read and reaches the computer", async () => {
		const chatAgent = (turns: number, readThrough: number, activityAt: number) =>
			chatSession("done", "waiting", {
				mark_read: true,
				presentation: {
					activityAt,
					read: { terminalEpoch: "chat-done:timeline-1", turns, readThrough },
				},
			});
		native.invoke.mockImplementation(async (command: string, args?: unknown) => {
			if (command !== "hub_mark_agent_read") throw new Error("no native shell");
			const { input } = args as { input: { readThrough: number } };
			return { applied: true, readThrough: input.readThrough, code: null };
		});
		const marked = (readThrough: number) =>
			expect(native.invoke).toHaveBeenCalledWith("hub_mark_agent_read", {
				id: "qa-hub",
				input: { agentId: "done", terminalEpoch: "chat-done:timeline-1", readThrough },
			});
		native.hubOpen.mockResolvedValue(probe([chatAgent(1, 0, finishedAt)]));
		dispose = startApp(root);
		await settle();
		root.querySelector<HTMLButtonElement>('[data-finished="done"] .finished__open')!.click();
		await settle();
		marked(1);
		// The agent finishes another turn while the person watches it; the
		// phone reads no catalog with the agent's screen up.
		const openedAt = Date.now();
		native.hubOpen.mockResolvedValue(probe([chatAgent(2, 1, openedAt + 5_000)]));
		await vi.advanceTimersByTimeAsync(10_000);
		await settle();
		root.querySelector<HTMLButtonElement>(`button[aria-label="${t("뒤로")}"]`)!.click();
		await settle();
		// Home reads the catalog: the turn they watched land is read, here and
		// on the computer, though its mark still says one.
		await vi.advanceTimersByTimeAsync(2_100);
		await settle();
		expect(root.querySelector('[data-session-id="done"]')).not.toBeNull();
		expect(card()).toBeNull();
		marked(2);
	});

	it("on a computer that takes marks, a dismissed result leaves at once and stays read by its mark", async () => {
		const marked = (turns: number, readThrough: number, activityAt = finishedAt) =>
			session("done", "waiting", {
				mark_read: true,
				presentation: {
					activityAt,
					agentId: "agent-done",
					read: { terminalEpoch: "epoch-done", turns, readThrough },
				},
			});
		native.invoke.mockImplementation(async (command: string, args?: unknown) => {
			if (command !== "hub_mark_agent_read") throw new Error("no native shell");
			const { input } = args as { input: { readThrough: number } };
			return { applied: true, readThrough: input.readThrough, code: null };
		});
		native.hubOpen.mockResolvedValue(probe([marked(2, 1)]));
		dispose = startApp(root);
		await settle();
		expect(card()).not.toBeNull();
		root.querySelector<HTMLButtonElement>('[data-finished="done"] .finished__dismiss')!.click();
		await vi.advanceTimersByTimeAsync(200);
		expect(card()).toBeNull();
		expect(native.invoke).toHaveBeenCalledWith("hub_mark_agent_read", {
			id: "qa-hub",
			input: { agentId: "agent-done", terminalEpoch: "epoch-done", readThrough: 2 },
		});

		// A catalog read before the computer took the mark still carries the
		// old one: the card stays away.
		await vi.advanceTimersByTimeAsync(2_100);
		await settle();
		expect(root.querySelector('[data-session-id="done"]')).not.toBeNull();
		expect(card()).toBeNull();

		// The agent's next turn is a result again, until it is read anywhere.
		native.hubOpen.mockResolvedValue(probe([marked(3, 2, Date.now())]));
		await vi.advanceTimersByTimeAsync(2_100);
		await settle();
		expect(card()).not.toBeNull();
		native.hubOpen.mockResolvedValue(probe([marked(3, 3, Date.now())]));
		await vi.advanceTimersByTimeAsync(2_100);
		await settle();
		expect(card()).toBeNull();
	});

	it("keeps a chat agent's result dismissed with the app open away once its hub serves the row", async () => {
		// With the app open, the screen serves the row, dated by the turn's last
		// row (#1246 S4 PR 5).
		native.hubOpen.mockResolvedValue(
			probe([
				chatSession("done", "waiting", {
					presentation: { activityAt: finishedAt, detail: "Run the tests again" },
				}),
			]),
		);
		dispose = startApp(root);
		await settle();
		root.querySelector<HTMLButtonElement>('[data-finished="done"] .finished__dismiss')!.click();
		await vi.advanceTimersByTimeAsync(200);
		expect(card()).toBeNull();

		// The app quits, and the hub serves the row itself: its state, and the
		// same time, as the shared table's finished chat turn has it.
		const fromHub = (activityAt: number) =>
			chatSession("done", "waiting", { presentation: { activityAt } });
		native.hubOpen.mockResolvedValue(probe([fromHub(finishedAt)]));
		await vi.advanceTimersByTimeAsync(2_100);
		await settle();
		expect(root.querySelector('[data-session-id="done"]')).not.toBeNull();
		expect(card()).toBeNull();

		// Its next finished turn is a result again.
		native.hubOpen.mockResolvedValue(probe([fromHub(Date.now())]));
		await vi.advanceTimersByTimeAsync(2_100);
		await settle();
		expect(card()).not.toBeNull();
	});

	it("keeps a terminal agent's result dismissed with the app open away once its hub serves the screen's time", async () => {
		// With the app open, the screen serves the row and dates the turn.
		native.hubOpen.mockResolvedValue(
			probe([
				session("done", "waiting", {
					presentation: { activityAt: finishedAt, detail: "Run the tests again" },
				}),
			]),
		);
		dispose = startApp(root);
		await settle();
		root.querySelector<HTMLButtonElement>('[data-finished="done"] .finished__dismiss')!.click();
		await vi.advanceTimersByTimeAsync(200);
		expect(card()).toBeNull();

		// The app quits: the hub serves the row with the time the screen last
		// published, and dates nothing again until the agent's next turn
		// (#1246 S4, Q4).
		const fromHub = (activityAt: number) =>
			session("done", "waiting", { presentation: { activityAt } });
		native.hubOpen.mockResolvedValue(probe([fromHub(finishedAt)]));
		await vi.advanceTimersByTimeAsync(2_100);
		await settle();
		expect(root.querySelector('[data-session-id="done"]')).not.toBeNull();
		expect(card()).toBeNull();

		native.hubOpen.mockResolvedValue(probe([fromHub(Date.now())]));
		await vi.advanceTimersByTimeAsync(2_100);
		await settle();
		expect(card()).not.toBeNull();
	});

	it("keeps a dismissed result away across launches, until the agent's next turn", async () => {
		dispose = startApp(root);
		await settle();
		root.querySelector<HTMLButtonElement>('[data-finished="done"] .finished__dismiss')!.click();
		await vi.advanceTimersByTimeAsync(200);
		expect(card()).toBeNull();
		expect(root.querySelector(".finished")).toBeNull();
		expect(root.querySelector('[data-session-id="done"]')).not.toBeNull();

		dispose();
		dispose = startApp(root);
		await settle();
		expect(root.querySelector('[data-session-id="done"]')).not.toBeNull();
		expect(card()).toBeNull();

		native.hubOpen.mockResolvedValue(
			probe([session("done", "waiting", { presentation: { activityAt: Date.now() } })]),
		);
		await vi.advanceTimersByTimeAsync(2_100);
		await settle();
		expect(card()).not.toBeNull();
	});
});
