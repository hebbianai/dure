import { describe, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({ hubAgentChatAction: vi.fn() }));
vi.mock("./ipc", () => ({ ipc: native }));

import { AGENT_CHAT_PAGE } from "./agentChat";
import type { AgentChatPending } from "./agentChatPendingWire";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { allowRefusals } from "./allowRefusals";
import { createApprovalGate } from "./approvalGate";
import { createHomeChatRequests, type HomeChatRequestsPort } from "./homeChatRequests";
import { homeRows, openRequests } from "./homeProjection";
import type { AgentChatActionAnswer, AgentChatTimelineAnswer, HubProbeSession } from "./ipc";
import { needsYouKey, waitShown } from "./workWaits";

const now = 1_700_000_000_000;

/** The requests, with `act` the command its answers reach the computer by. */
function requestsWith({ act, ...port }: HomeChatRequestsPort & { act: typeof native.hubAgentChatAction }) {
	native.hubAgentChatAction = act;
	return createHomeChatRequests(port);
}

function session(id: string, displayState: string, patch: Partial<HubProbeSession> = {}): HubProbeSession {
	return {
		session_id: id,
		session_name: `Agent ${id}`,
		workspace_id: "qa",
		session_class: "chat_owned",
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
		agent_chat: true,
		approval_answer: false,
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

function cardsFor(
	sessions: HubProbeSession[],
	chatPending?: Readonly<Record<string, readonly AgentChatPending[]>>,
	chatFailures?: ReturnType<ReturnType<typeof createHomeChatRequests>["failures"]>,
) {
	const rows = homeRows({
		census: [],
		hubs: [{ hubId: "qa-hub", hubLabel: "QA Mac", reachable: true, sessions }],
		layout: { desktop_order: [], placements: {} },
	}).rows;
	return openRequests(rows, chatPending, chatFailures);
}

const timeline = (pending: AgentChatPending[]): AgentChatTimelineAnswer => ({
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
	} as AgentChatTimeline,
});

const permission: AgentChatPending = {
	request_id: "req-1",
	kind: "permission",
	tool_name: "Bash",
	summary: "cargo test -p dure",
	whole: true,
};

const question: AgentChatPending = {
	request_id: "q-1",
	kind: "question",
	questions: [
		{
			id: "db",
			question: "Which database?",
			options: [{ label: "SQLite" }, { label: "Postgres" }],
			multi_select: false,
			allow_other: true,
			is_secret: false,
		},
	],
};

const flush = async () => {
	for (let i = 0; i < 6; i += 1) await Promise.resolve();
};

describe("createHomeChatRequests", () => {
	it("reads timelines only for chat-owned agents that wait or are in error and forgets them once they move on", async () => {
		const read = vi.fn(async () => timeline([permission]));
		const changed = vi.fn();
		const requests = requestsWith({
			read,
			act: vi.fn(async (): Promise<AgentChatActionAnswer> => ({ state: "done" })),
			approvalGate: () => createApprovalGate({ enabled: () => false, confirm: async () => "passed", refused: () => {} }),
			changed,
			readAgain: vi.fn(),
			actionId: () => "act-1",
		});

		const sessions = [
			session("chat-approval", "blocked"),
			session("chat-question", "input"),
			session("chat-error", "error"),
			session("chat-idle", "waiting"),
			session("term-approval", "blocked", { agent_chat: false, session_class: "managed", approval_answer: true }),
		];
		requests.observe(cardsFor(sessions));
		await flush();

		expect(read).toHaveBeenCalledTimes(3);
		const asked = (read.mock.calls as unknown as Parameters<HomeChatRequestsPort["read"]>[]);
		expect([...asked].sort(([, a], [, b]) => a.agentId.localeCompare(b.agentId))).toEqual([
			["qa-hub", { boxId: "this-laptop", agentId: "chat-approval" }, undefined, 1, false],
			["qa-hub", { boxId: "this-laptop", agentId: "chat-error" }, undefined, AGENT_CHAT_PAGE, false],
			["qa-hub", { boxId: "this-laptop", agentId: "chat-question" }, undefined, 1, false],
		]);
		expect(changed).toHaveBeenCalledTimes(3);
		expect(Object.keys(requests.pending())).toHaveLength(2);
		// This one's timeline holds no failed turn.
		expect(Object.values(requests.failures())).toEqual([null]);

		// Unchanged catalog snapshot does not re-read.
		requests.observe(cardsFor(sessions));
		await flush();
		expect(read).toHaveBeenCalledTimes(3);

		// Activity moving triggers a fresh read.
		requests.observe(
			cardsFor([session("chat-approval", "blocked", { presentation: { activityAt: now + 1000 } })]),
		);
		await flush();
		expect(read).toHaveBeenCalledTimes(4);
		expect(Object.keys(requests.pending())).toHaveLength(1);

		// Leaving Needs you forgets the entry so a future wait reads fresh.
		requests.observe(cardsFor([session("chat-approval", "working")]));
		expect(requests.pending()).toEqual({});
		requests.dispose();
	});

	it("answers a permission past the approval gate without flashing back before the catalog updates", async () => {
		let currentPending: AgentChatPending[] = [permission];
		const read = vi.fn(async () => timeline(currentPending));
		const act = vi.fn(async (): Promise<AgentChatActionAnswer> => {
			currentPending = [];
			return { state: "done" };
		});
		const confirm = vi.fn(async () => "passed" as const);
		const readAgain = vi.fn();
		const requests = requestsWith({
			read,
			act,
			approvalGate: () => createApprovalGate({ enabled: () => true, confirm, refused: () => {} }),
			changed: vi.fn(),
			readAgain,
			actionId: () => "act-1",
		});

		const sessions = [session("chat-1", "blocked")];
		requests.observe(cardsFor(sessions));
		await flush();

		const [card] = cardsFor(sessions, requests.pending());
		expect(card.chatRequest?.kind).toBe("permission");
		const key = needsYouKey(card);

		const landed = await requests.answer(card, "req-1", {
			kind: "permission",
			allow: true,
			shown: { scope: "once" },
		});
		await flush();

		expect(landed).toBe(true);
		expect(confirm).toHaveBeenCalledTimes(1);
		expect(act).toHaveBeenCalledWith("qa-hub", { boxId: "this-laptop", agentId: "chat-1" }, {
			kind: "answer",
			actionId: "act-1",
			requestId: "req-1",
			answer: { kind: "permission", allow: true, shown: { scope: "once" } },
		});
		expect(requests.answers()[key]).toEqual({ requestId: "req-1", state: "sent" });
		expect(readAgain).toHaveBeenCalledTimes(1);
		// Re-read returned empty pending while catalog hasn't refreshed yet: entry stays so card stays hidden.
		expect(Object.keys(requests.pending())).toHaveLength(1);
		requests.dispose();
	});

	it("surfaces a queued second pending request once the first lands", async () => {
		const second: AgentChatPending = { ...permission, request_id: "req-2", summary: "git status" };
		let currentPending: AgentChatPending[] = [permission, second];
		const requests = requestsWith({
			read: vi.fn(async () => timeline(currentPending)),
			act: vi.fn(async (): Promise<AgentChatActionAnswer> => {
				currentPending = [second];
				return { state: "done" };
			}),
			approvalGate: () => createApprovalGate({ enabled: () => false, confirm: async () => "passed", refused: () => {} }),
			changed: vi.fn(),
			readAgain: vi.fn(),
			actionId: () => "act-1",
		});

		const sessions = [session("chat-1", "blocked")];
		requests.observe(cardsFor(sessions));
		await flush();

		const [firstCard] = cardsFor(sessions, requests.pending());
		await requests.answer(firstCard, "req-1", { kind: "permission", allow: true, shown: { scope: "once" } });
		await flush();

		const [nextCard] = cardsFor(sessions, requests.pending());
		expect(nextCard.chatRequest?.pending.request_id).toBe("req-2");
		requests.dispose();
	});

	it("reads again after a refusal: the card keeps its reason, and another request takes its place", async () => {
		const second: AgentChatPending = { ...permission, request_id: "req-2", summary: "git status" };
		let currentPending: AgentChatPending[] = [permission];
		const read = vi.fn(async () => timeline(currentPending));
		const requests = requestsWith({
			read,
			act: vi.fn(async (): Promise<AgentChatActionAnswer> => ({ state: "refused", code: "request_not_found" })),
			approvalGate: () => createApprovalGate({ enabled: () => false, confirm: async () => "passed", refused: () => {} }),
			changed: vi.fn(),
			readAgain: vi.fn(),
			actionId: () => "act-1",
		});
		const sessions = [session("chat-1", "blocked")];
		requests.observe(cardsFor(sessions));
		await flush();
		const [card] = cardsFor(sessions, requests.pending());
		const refused = { requestId: "req-1", state: "failed", problem: { key: "agentChat.refused.requestNotFound" } };

		// Nothing waits any more, and the catalog still lists the wait.
		currentPending = [];
		expect(await requests.answer(card, "req-1", { kind: "permission", allow: false })).toBe(false);
		await flush();
		expect(read).toHaveBeenCalledTimes(2);
		expect(requests.answers()[needsYouKey(card)]).toMatchObject(refused);
		expect(cardsFor(sessions, requests.pending())[0].chatRequest?.pending.request_id).toBe("req-1");

		currentPending = [second];
		await requests.answer(card, "req-1", { kind: "permission", allow: false });
		await flush();
		const [next] = cardsFor(sessions, requests.pending());
		expect(next.chatRequest?.pending.request_id).toBe("req-2");
		expect(requests.answers()[needsYouKey(next)]).toBeUndefined();
		requests.dispose();
	});

	it("refuses to send allow: true for a non-whole permission and skips the biometric gate for questions", async () => {
		const partial: AgentChatPending = { ...permission, request_id: "req-partial", whole: false };
		const read = vi.fn(async (_hub, target: { agentId: string }) =>
			timeline(target.agentId === "chat-p" ? [partial] : [question]),
		);
		const act = vi.fn(async (): Promise<AgentChatActionAnswer> => ({ state: "done" }));
		const confirm = vi.fn(async () => "passed" as const);
		const requests = requestsWith({
			read,
			act,
			approvalGate: () => createApprovalGate({ enabled: () => true, confirm, refused: () => {} }),
			changed: vi.fn(),
			readAgain: vi.fn(),
			actionId: () => "act-1",
		});

		const sessions = [session("chat-p", "blocked"), session("chat-q", "input")];
		requests.observe(cardsFor(sessions));
		await flush();

		const cards = cardsFor(sessions, requests.pending());
		const partialCard = cards.find((c) => c.view.row.sessionId === "chat-p")!;
		const questionCard = cards.find((c) => c.view.row.sessionId === "chat-q")!;

		expect(
			await requests.answer(partialCard, "req-partial", {
				kind: "permission",
				allow: true,
				shown: { scope: "once" },
			}),
		).toBe(false);
		expect(act).not.toHaveBeenCalled();

		expect(
			await requests.answer(questionCard, "q-1", { kind: "question", answers: { db: "Postgres" } }),
		).toBe(true);
		expect(confirm).not.toHaveBeenCalled();
		expect(act).toHaveBeenCalledTimes(1);
		requests.dispose();
	});

	it("keeps the refusal of Allow, sends no further Allow, and still sends Deny (#3560)", async () => {
		const read = vi.fn(async () => timeline([{ ...permission, request_id: "req-refused" }]));
		const act = vi.fn(
			async (): Promise<AgentChatActionAnswer> => ({
				state: "refused",
				code: "rejected",
				reason: "answer_on_computer",
			}),
		);
		let gateOutcome: "passed" | "cancelled" = "passed";
		const requests = requestsWith({
			read,
			act,
			approvalGate: () =>
				createApprovalGate({
					enabled: () => true,
					confirm: async () => gateOutcome,
					refused: () => {},
				}),
			changed: vi.fn(),
			readAgain: vi.fn(),
			actionId: () => "act-1",
		});

		const sessions = [session("chat-1", "blocked")];
		requests.observe(cardsFor(sessions));
		await flush();
		const [card] = cardsFor(sessions, requests.pending());
		const key = needsYouKey(card);

		expect(await requests.answer(card, "req-refused", { kind: "permission", allow: true, shown: { scope: "once" } })).toBe(
			false,
		);
		await flush();
		expect(requests.answers()[key]).toMatchObject({
			requestId: "req-refused",
			state: "failed",
			problem: { key: "agentChat.refused.answerOnComputer" },
		});

		const refusals = allowRefusals({ hubId: "qa-hub", agentId: "chat-1", terminalEpoch: "epoch-chat-1" });
		expect(refusals.of("req-refused")?.key).toBe("agentChat.refused.answerOnComputer");

		// A second Allow attempt for the same request is blocked locally.
		expect(await requests.answer(card, "req-refused", { kind: "permission", allow: true, shown: { scope: "once" } })).toBe(
			false,
		);
		expect(act).toHaveBeenCalledTimes(1);

		// Cancelling the approval sheet on Deny keeps the refusal.
		gateOutcome = "cancelled";
		expect(await requests.answer(card, "req-refused", { kind: "permission", allow: false })).toBe(false);
		expect(refusals.of("req-refused")).toBeDefined();

		// Deny still goes through when confirmed.
		gateOutcome = "passed";
		act.mockResolvedValueOnce({ state: "done" });
		expect(await requests.answer(card, "req-refused", { kind: "permission", allow: false })).toBe(true);
		expect(act).toHaveBeenCalledTimes(2);
		requests.dispose();
	});
});

/** The timeline of a conversation whose last turn lost its provider. */
const failedTimeline = (sequence = 3): AgentChatTimelineAnswer => {
	const answer = timeline([]);
	const prompt = { sequence: sequence - 2, client_message_id: `prompt-${sequence}` };
	return {
		...answer,
		timeline: {
			...(answer.timeline as AgentChatTimeline),
			items: [
				{ kind: "message", role: "user", text: "Fix the build", ...prompt },
				{ kind: "turn_failure_cause", error: "server_error", ...prompt, sequence: sequence - 1 },
				{ kind: "status", state: "turn_failed", reason: "provider_error", ...prompt, sequence },
			],
			latest_failure: { sequence, user_input: "Fix the build" },
		},
	};
};

describe("what an agent in error stopped on (#4290)", () => {
	const failedSessions = [session("chat-1", "error")];
	function requestsOver(
		read: HomeChatRequestsPort["read"],
		act = vi.fn(async (): Promise<AgentChatActionAnswer> => ({ state: "done" })),
		actionId = () => "act-1",
	) {
		const port = { changed: vi.fn(), readAgain: vi.fn() };
		const approvalGate = () => createApprovalGate({ enabled: () => false, confirm: async () => "passed", refused: () => {} });
		const requests = requestsWith({ read, act, approvalGate, ...port, actionId });
		const card = () => cardsFor(failedSessions, requests.pending(), requests.failures())[0];
		return { requests, act, card, ...port };
	}

	it("is read once from the page its own chat reads, and is on its card", async () => {
		const read = vi.fn(async () => failedTimeline());
		const { requests, card, changed } = requestsOver(read);
		requests.observe(cardsFor(failedSessions));
		expect(card().failure).toBeUndefined();
		await flush();
		requests.observe([card()]);
		await flush();
		expect(read).toHaveBeenCalledTimes(1);
		expect(read).toHaveBeenCalledWith("qa-hub", { boxId: "this-laptop", agentId: "chat-1" }, undefined, AGENT_CHAT_PAGE, false);
		expect(changed).toHaveBeenCalledTimes(1);
		expect(card().failure).toMatchObject({ sequence: 3, copy: "agents.chat.turnFailure.connectionLost" });
		// It works again: nothing of the failure is left.
		requests.observe(cardsFor([session("chat-1", "working")]));
		expect(requests.failures()).toEqual({});
	});

	it("is null where the computer can't say, and is asked for again", async () => {
		const read = vi.fn<HomeChatRequestsPort["read"]>().mockRejectedValueOnce(new Error("closed"));
		read.mockResolvedValue(failedTimeline());
		const { requests, card } = requestsOver(read);
		requests.observe(cardsFor(failedSessions));
		await flush();
		expect(card().failure).toBeNull();
		requests.observe([card()]);
		await flush();
		expect(card().failure).toMatchObject({ sequence: 3 });
	});

	it("sends the failed message once more, once", async () => {
		const read = vi.fn(async () => failedTimeline());
		const { requests, act, card, readAgain } = requestsOver(read);
		requests.observe(cardsFor(failedSessions));
		await flush();
		const failed = card();
		expect(await Promise.all([requests.retry(failed), requests.retry(failed)])).toEqual([true, false]);
		expect(read).toHaveBeenLastCalledWith("qa-hub", { boxId: "this-laptop", agentId: "chat-1" }, undefined, AGENT_CHAT_PAGE, false);
		expect(act).toHaveBeenCalledTimes(1);
		expect(act).toHaveBeenCalledWith("qa-hub", { boxId: "this-laptop", agentId: "chat-1" }, {
			kind: "send",
			actionId: "act-1",
			text: "Fix the build",
		});
		expect(readAgain).toHaveBeenCalledTimes(1);
		expect(waitShown(failed, {}, requests.answers())).toBe(false);
	});

	it("sends nothing over a turn that runs since, and shows its next failure", async () => {
		const answer = failedTimeline();
		const read = vi.fn<HomeChatRequestsPort["read"]>().mockResolvedValueOnce(answer);
		const working = { ...answer, timeline: { ...(answer.timeline as AgentChatTimeline), turn: { turn_id: "turn-2" } } };
		read.mockResolvedValue(working);
		const { requests, act, card, readAgain } = requestsOver(read);
		requests.observe(cardsFor(failedSessions));
		await flush();
		const failed = card();
		expect(await requests.retry(failed)).toBe(false);
		expect(act).not.toHaveBeenCalled();
		expect(readAgain).toHaveBeenCalledTimes(1);
		expect(waitShown(failed, {}, requests.answers())).toBe(false);
		// The listing still says error: nothing is claimed of a turn that runs.
		requests.observe(cardsFor(failedSessions));
		await flush();
		expect(card().failure).toBeUndefined();
		expect(card().turnRunning).toBe(true);
		expect(waitShown(card(), {}, requests.answers())).toBe(false);
		read.mockResolvedValue(failedTimeline(9));
		requests.observe(cardsFor([session("chat-1", "error", { presentation: { activityAt: now + 1000 } })]));
		await flush();
		expect(card().failure).toMatchObject({ sequence: 9 });
		expect(waitShown(card(), {}, requests.answers())).toBe(true);
	});

	it("sends nothing while the computer can't say whether a turn runs since", async () => {
		const read = vi.fn<HomeChatRequestsPort["read"]>().mockResolvedValueOnce(failedTimeline());
		read.mockResolvedValueOnce({ outcome: "refused", code: "unavailable" });
		read.mockResolvedValue(failedTimeline());
		const { requests, act, card } = requestsOver(read);
		requests.observe(cardsFor(failedSessions));
		await flush();
		expect(await requests.retry(card())).toBe(false);
		expect(act).not.toHaveBeenCalled();
		expect(waitShown(card(), {}, requests.answers())).toBe(true);
		expect(requests.answers()[needsYouKey(card())]?.problem?.key).toBe("agentChat.notReached");
		expect(await requests.retry(card())).toBe(true);
		expect(act).toHaveBeenCalledTimes(1);
	});

	it("names no old failure where the message sent again waits", async () => {
		const answer = failedTimeline();
		const read = vi.fn<HomeChatRequestsPort["read"]>(async () => answer);
		const { requests, card } = requestsOver(read);
		requests.observe(cardsFor(failedSessions));
		await flush();
		expect(await requests.retry(card())).toBe(true);
		read.mockResolvedValue({ ...answer, timeline: { ...(answer.timeline as AgentChatTimeline), queued: [{ preview: "Fix the build" }] } });
		requests.observe(cardsFor(failedSessions));
		await flush();
		expect(card().failure).toBeNull();
		expect(waitShown(card(), {}, requests.answers())).toBe(true);
	});

	it("keeps the card with why a message didn't go, and tries again as the same action", async () => {
		const act = vi.fn<() => Promise<AgentChatActionAnswer>>().mockRejectedValueOnce(new Error("closed"));
		act.mockResolvedValueOnce({ state: "unknown" });
		let made = 0;
		const nextId = () => {
			made += 1;
			return `act-${made}`;
		};
		const { requests, card } = requestsOver(async () => failedTimeline(), act, nextId);
		requests.observe(cardsFor(failedSessions));
		await flush();
		expect(await requests.retry(card())).toBe(false);
		expect(waitShown(card(), {}, requests.answers())).toBe(true);
		expect(requests.answers()[needsYouKey(card())]?.problem?.key).toBe("agentChat.notReached");
		await requests.retry(card());
		const ids = act.mock.calls.map((call) => (call as unknown[])[2]);
		expect(ids).toEqual([expect.objectContaining({ actionId: "act-1" }), expect.objectContaining({ actionId: "act-1" })]);
		// Its computer can't say whether it went: not from here once more.
		expect(requests.answers()[needsYouKey(card())]?.problem?.key).toBe("agentChat.uncertain");
		expect(await requests.retry(card())).toBe(false);
		expect(act).toHaveBeenCalledTimes(2);
	});
});
