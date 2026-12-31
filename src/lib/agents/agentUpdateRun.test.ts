import { afterEach, describe, expect, it, vi } from "vitest";
import type {
	AgentUpdateCandidate,
	AgentUpdateRowState,
} from "@/lib/agents/agentUpdate";
import {
	type AgentUpdateAsk,
	finishUpText,
	notRestartedText,
	startAgainText,
} from "@/lib/agents/agentUpdateAsk";
import {
	AGENT_UPDATE_ASK_MS,
	AGENT_UPDATE_CHECK_MS,
	AGENT_UPDATE_RETRY_MAX_MS,
	AGENT_UPDATE_RETRY_MS,
	type AgentUpdateDependencies,
	addAgentUpdate,
	agentUpdateRowInHand,
	askAgentsToFinish,
	cancelAgentRestart,
	getAgentUpdateRun,
	goOnWithoutAgent,
	hideAgentUpdateProgress,
	isAgentUpdateRunning,
	openAgentUpdate,
	resetAgentUpdateRunForTest,
	restartAgentOverBackgroundWork,
	startAgentAgain,
	startAgentUpdate,
	startAutomaticAgentUpdate,
	updateAgentNow,
} from "@/lib/agents/agentUpdateRun";

const READY: AgentUpdateRowState = { kind: "ready", scheduled: false };
const WORKING: AgentUpdateRowState = {
	kind: "waiting",
	reason: "agent_working",
	message: "",
};

const NOT_STARTED: AgentUpdateRowState = {
	kind: "start_failed",
	cause: "start",
};

const candidate = (agentId: string) => ({
	agentId,
	sessionId: `session-${agentId}`,
	name: agentId,
	profileId: "local",
	fromVersion: "0.2.142",
	toVersion: "0.2.150",
});

const nextAnswer = (queue: AgentUpdateRowState[] | undefined) =>
	queue && queue.length > 1
		? queue.shift()!
		: (queue?.[0] ?? ({ kind: "updated" } as const));

/** Backend answers per agent, in order; the last one repeats. `checks` are
 * what a look at an agent reads as. */
function fakeBackend(
	answers: Record<string, AgentUpdateRowState[]>,
	checks: Record<string, AgentUpdateRowState[]> = {},
) {
	const hosts: Record<
		string,
		{
			session?: string;
			revision?: string;
			reported?: boolean;
			resting: AgentUpdateRowState;
		}
	> = {};
	const asks: Record<string, AgentUpdateAsk> = {};
	const messages: (string | undefined)[][] = [];
	/** Agents that take no message now, and why. */
	const refusing = new Map<string, "unsent_text" | "not_sent">();
	let wakeHosts: (() => void) | undefined;
	let wakeTick: (() => void) | undefined;
	let now = 1_000;
	let inFlight = 0;
	const calls: string[] = [];
	const deps: AgentUpdateDependencies = {
		update: vi.fn(async ({ agentId }: AgentUpdateCandidate) => {
			inFlight += 1;
			expect(inFlight).toBe(1);
			calls.push(agentId);
			await Promise.resolve();
			inFlight -= 1;
			return nextAnswer(answers[agentId]);
		}),
		check: vi.fn(async (agentId: string) => {
			calls.push(`check ${agentId}`);
			return nextAnswer(checks[agentId]);
		}),
		startAgain: vi.fn(
			async (): Promise<AgentUpdateRowState> => ({ kind: "updated" }),
		),
		host: (agentId) => ({
			session: `session-${agentId}`,
			reported: true,
			...(hosts[agentId] ?? { revision: "1", resting: READY }),
		}),
		asks: () => ({ ...asks }),
		setAsk: (agentId, ask) => {
			if (ask) asks[agentId] = ask;
			else delete asks[agentId];
		},
		message: async (agentId, session, text) => {
			const refusal = refusing.get(agentId);
			if (refusal) return refusal;
			messages.push([agentId, session, text]);
			return "sent";
		},
		restartAnswered: vi.fn(),
		focused: () => new Set(["focused"]),
		watchHosts: (wake) => {
			wakeHosts = wake;
			return () => {
				wakeHosts = undefined;
			};
		},
		tick: (wake) => {
			wakeTick = wake;
			return () => {
				wakeTick = undefined;
			};
		},
		now: () => now,
	};
	return {
		deps,
		calls,
		hosts,
		asks,
		messages,
		refusing,
		advance: (ms: number) => {
			now += ms;
		},
		hostReport: () => wakeHosts?.(),
		watching: () => wakeHosts !== undefined,
		tick: () => wakeTick?.(),
		ticking: () => wakeTick !== undefined,
	};
}

const settled = () => new Promise((resolve) => setTimeout(resolve, 0));
const states = () =>
	Object.fromEntries(
		getAgentUpdateRun().rows.map((row) => [row.agentId, row.state.kind]),
	);

const held = (agentId: string) => agentUpdateRowInHand(agentId);

afterEach(resetAgentUpdateRunForTest);

describe("the Update agents run", () => {
	it("takes one agent at a time, the focused one last", async () => {
		const backend = fakeBackend({});
		startAgentUpdate(["focused", "a", "b"].map(candidate), backend.deps);
		await settled();

		expect(backend.calls).toEqual(["a", "b", "focused"]);
		expect(states()).toEqual({
			focused: "updated",
			a: "updated",
			b: "updated",
		});
		expect(isAgentUpdateRunning()).toBe(false);
	});

	it("asks a held-back agent again once its Host reads as resting, or after a minute", async () => {
		const backend = fakeBackend({ a: [WORKING, WORKING, { kind: "updated" }] });
		backend.hosts.a = { revision: "1", resting: WORKING };
		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();
		expect(backend.calls).toEqual(["a", "b"]);
		expect(states()).toEqual({ a: "waiting", b: "updated" });
		expect(backend.watching()).toBe(true);

		// A report that still reads as working asks nothing.
		backend.hosts.a = { revision: "2", resting: WORKING };
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "b"]);

		// Resting: asked again, and refused again.
		backend.hosts.a = { revision: "3", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "b", "a"]);

		// Nothing new from the Host: not again before a minute has passed.
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "b", "a"]);
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "b", "a", "a"]);
		expect(states()).toEqual({ a: "updated", b: "updated" });
		expect(backend.watching()).toBe(false);
	});

	it("takes an agent its pane hands over, asks for it in its turn, and asks again once it rests", async () => {
		const backend = fakeBackend({ a: [WORKING, { kind: "updated" }] });
		backend.hosts.a = { revision: "1", resting: WORKING };
		// The row starts from what the Host reads as.
		expect(addAgentUpdate(candidate("a"), backend.deps)).toEqual(WORKING);
		await settled();
		// The run is the one sender: it asks at once, and the backend says why
		// not yet.
		expect(backend.calls).toEqual(["a"]);
		expect(states()).toEqual({ a: "waiting" });
		expect(held("a")?.state).toEqual(WORKING);
		expect(backend.watching()).toBe(true);

		backend.hosts.a = { revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "a"]);
		expect(states()).toEqual({ a: "updated" });
		expect(held("a")).toBeUndefined();
		expect(isAgentUpdateRunning()).toBe(false);
	});

	it("adds an agent its pane hands over to a run that is going, and leaves one it has to it", async () => {
		const backend = fakeBackend({
			a: [WORKING, { kind: "updated" }],
			b: [WORKING, { kind: "updated" }],
		});
		backend.hosts.b = { revision: "1", resting: WORKING };
		startAgentUpdate([candidate("b")], backend.deps);
		await settled();
		expect(states()).toEqual({ b: "waiting" });

		backend.hosts.a = { revision: "1", resting: WORKING };
		expect(addAgentUpdate(candidate("a"), backend.deps)).toEqual(WORKING);
		// The run already has b in hand: its row and its wait stay the run's.
		expect(addAgentUpdate(candidate("b"), backend.deps)).toEqual(WORKING);
		await settled();
		expect(backend.calls).toEqual(["b", "a"]);
		expect(states()).toEqual({ b: "waiting", a: "waiting" });

		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["b", "a", "b", "a"]);
		expect(states()).toEqual({ b: "updated", a: "updated" });
	});

	it("takes a finished row back when its pane hands the agent over again", async () => {
		const backend = fakeBackend({
			a: [{ kind: "refused", message: "offline" }, { kind: "updated" }],
		});
		addAgentUpdate(candidate("a"), backend.deps);
		await settled();
		expect(states()).toEqual({ a: "refused" });
		expect(isAgentUpdateRunning()).toBe(false);

		expect(addAgentUpdate(candidate("a"), backend.deps)).toEqual(READY);
		await settled();
		expect(backend.calls).toEqual(["a", "a"]);
		expect(states()).toEqual({ a: "updated" });
	});

	it("asks an agent held at its usage limit again only after its Host moves on", async () => {
		const LIMIT: AgentUpdateRowState = {
			kind: "waiting",
			reason: "agent_provider_limit",
			message: "",
		};
		const backend = fakeBackend({ a: [LIMIT, { kind: "updated" }] });
		startAgentUpdate([candidate("a")], backend.deps);
		await settled();
		expect(states()).toEqual({ a: "waiting" });

		// The limit resets, but the Host still holds the turn that hit it.
		backend.advance(AGENT_UPDATE_RETRY_MS * 5);
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a"]);

		// Its next turn ended.
		backend.hosts.a = { revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "a"]);
		expect(states()).toEqual({ a: "updated" });
	});

	it("backs off repeated unnamed refusals up to the cap and starts fresh when the Host moves on", async () => {
		const UNNAMED: AgentUpdateRowState = {
			kind: "waiting",
			reason: null,
			message: "The session changed.",
		};
		const backend = fakeBackend({
			a: [
				UNNAMED,
				UNNAMED,
				UNNAMED,
				UNNAMED,
				UNNAMED,
				UNNAMED,
				UNNAMED,
				UNNAMED,
				UNNAMED,
				UNNAMED,
				UNNAMED,
				WORKING,
				UNNAMED,
				{ kind: "updated" },
			],
		});
		backend.hosts.a = { session: "session-a", revision: "1", resting: READY };
		startAgentUpdate([candidate("a")], backend.deps);
		await settled();
		expect(backend.calls).toEqual(["a"]);
		expect(states()).toEqual({ a: "waiting" });

		// Exponential backoff: 1m, 2m, 4m, 8m, 16m, 32m, 64m, 128m, then 4h cap.
		for (const waitMs of [
			AGENT_UPDATE_RETRY_MS,
			AGENT_UPDATE_RETRY_MS * 2,
			AGENT_UPDATE_RETRY_MS * 4,
			AGENT_UPDATE_RETRY_MS * 8,
			AGENT_UPDATE_RETRY_MS * 16,
			AGENT_UPDATE_RETRY_MS * 32,
			AGENT_UPDATE_RETRY_MS * 64,
			AGENT_UPDATE_RETRY_MS * 128,
			AGENT_UPDATE_RETRY_MAX_MS,
		]) {
			const before = backend.calls.length;
			backend.advance(waitMs - 1);
			backend.tick();
			await settled();
			expect(backend.calls).toHaveLength(before);
			backend.advance(1);
			backend.tick();
			await settled();
			expect(backend.calls).toHaveLength(before + 1);
		}

		// A new turn moves the Host revision on, retries immediately, and resets
		// backoff back to 1 minute on another unnamed refusal.
		backend.hosts.a = { session: "session-a", revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.calls).toHaveLength(11);
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.tick();
		await settled();
		expect(backend.calls).toHaveLength(12);

		// A named wait reason intervening resets unnamed refusal backoff, and a
		// session change with the same revision retries immediately.
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.tick();
		await settled();
		expect(backend.calls).toHaveLength(13);
		backend.hosts.a = { session: "session-a2", revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.calls).toHaveLength(14);
		expect(states()).toEqual({ a: "updated" });
	});

	it("stops at an agent that stopped and didn't start, until it starts again", async () => {
		const backend = fakeBackend({ a: [NOT_STARTED] }, { a: [NOT_STARTED] });
		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();

		expect(backend.calls).toEqual(["a"]);
		expect(getAgentUpdateRun().stoppedAt).toBe("a");
		expect(states()).toEqual({ a: "start_failed", b: "ready" });
		expect(isAgentUpdateRunning()).toBe(true);
		expect(backend.watching()).toBe(true);

		startAgentAgain("a");
		expect(states()).toEqual({ a: "updating", b: "ready" });
		await settled();
		expect(backend.deps.startAgain).toHaveBeenCalledWith("a");
		expect(getAgentUpdateRun().stoppedAt).toBeNull();
		expect(backend.calls).toEqual(["a", "b"]);
		expect(states()).toEqual({ a: "updated", b: "updated" });
		expect(backend.watching()).toBe(false);
	});

	it("goes on without the agent it stopped at, which keeps its Start again", async () => {
		const backend = fakeBackend({ a: [NOT_STARTED] }, { a: [NOT_STARTED] });
		vi.mocked(backend.deps.startAgain).mockResolvedValueOnce(NOT_STARTED);
		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();

		goOnWithoutAgent();
		await settled();
		expect(getAgentUpdateRun().stoppedAt).toBeNull();
		expect(states()).toEqual({ a: "start_failed", b: "updated" });
		expect(isAgentUpdateRunning()).toBe(false);

		// Started again later and still not running: listed, but the run
		// doesn't stop at it again.
		startAgentAgain("a");
		await settled();
		expect(backend.deps.startAgain).toHaveBeenCalledWith("a");
		expect(states()).toEqual({ a: "start_failed", b: "updated" });
		expect(getAgentUpdateRun().stoppedAt).toBeNull();
	});

	it("keeps looking at an agent it went on without that Dure can't see yet after Start again", async () => {
		const CHECKING: AgentUpdateRowState = {
			kind: "checking",
			sourceRevision: null,
			message: "",
		};
		const backend = fakeBackend(
			{ a: [NOT_STARTED] },
			{ a: [{ kind: "updated" }] },
		);
		vi.mocked(backend.deps.startAgain).mockResolvedValueOnce(CHECKING);
		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();
		goOnWithoutAgent();
		await settled();
		startAgentAgain("a");
		await settled();
		expect(states()).toEqual({ a: "checking", b: "updated" });
		// Not a stop: the person went on without it.
		expect(getAgentUpdateRun().stoppedAt).toBeNull();
		expect(isAgentUpdateRunning()).toBe(true);
		// Its Host may report nothing new: the run ticks until it is known.
		expect(backend.ticking()).toBe(true);

		backend.advance(AGENT_UPDATE_CHECK_MS);
		backend.tick();
		await settled();
		expect(states()).toEqual({ a: "updated", b: "updated" });
		expect(isAgentUpdateRunning()).toBe(false);
		expect(backend.watching()).toBe(false);
		expect(backend.ticking()).toBe(false);
	});

	it("reads an agent it went on without as updated once its Host shows it started elsewhere", async () => {
		const backend = fakeBackend(
			{ a: [NOT_STARTED] },
			{ a: [{ kind: "updated" }] },
		);
		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();
		goOnWithoutAgent();
		await settled();
		expect(backend.watching()).toBe(true);
		expect(backend.ticking()).toBe(false);

		// A while alone doesn't look at it again.
		backend.advance(AGENT_UPDATE_CHECK_MS * 3);
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "b"]);

		backend.hosts.a = { revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "b", "check a"]);
		expect(states()).toEqual({ a: "updated", b: "updated" });
		expect(backend.watching()).toBe(false);
	});

	it("keeps a red row red when a look can't tell", async () => {
		const backend = fakeBackend(
			{ a: [NOT_STARTED] },
			{ a: [{ kind: "checking", sourceRevision: null, message: "" }] },
		);
		startAgentUpdate([candidate("a")], backend.deps);
		await settled();

		backend.hosts.a = { revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "check a"]);
		expect(getAgentUpdateRun().rows[0]?.state).toEqual(NOT_STARTED);
		expect(getAgentUpdateRun().stoppedAt).toBe("a");
	});

	it("takes Start again at once when it comes during a look", async () => {
		let answer: (state: AgentUpdateRowState) => void = () => {};
		const backend = fakeBackend({ a: [NOT_STARTED] });
		vi.mocked(backend.deps.check).mockImplementationOnce(
			() => new Promise((resolve) => (answer = resolve)),
		);
		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();
		backend.hosts.a = { revision: "2", resting: READY };
		backend.hostReport();
		await settled();

		startAgentAgain("a");
		answer(NOT_STARTED);
		await settled();
		expect(backend.deps.startAgain).toHaveBeenCalledWith("a");
		expect(states()).toEqual({ a: "updated", b: "updated" });
	});

	it("goes on once the agent it stopped at was started elsewhere", async () => {
		const backend = fakeBackend(
			{ a: [NOT_STARTED] },
			{ a: [NOT_STARTED, { kind: "updated" }] },
		);
		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();

		// Nothing new from its Host: not looked at again yet.
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a"]);

		// Its Host moved on, still not running.
		backend.hosts.a = { revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "check a"]);
		expect(getAgentUpdateRun().stoppedAt).toBe("a");

		// Resumed in its pane; seen on the next look, a while later.
		backend.advance(AGENT_UPDATE_CHECK_MS);
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "check a", "check a", "b"]);
		expect(states()).toEqual({ a: "updated", b: "updated" });
	});

	it("waits at an agent not known yet after its restart, and looks again with what it was asked to leave", async () => {
		const CHECKING: AgentUpdateRowState = {
			kind: "checking",
			sourceRevision: 4,
			message: "request timed out",
		};
		const backend = fakeBackend(
			{ a: [CHECKING] },
			{ a: [CHECKING, { kind: "updated" }] },
		);
		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();
		expect(states()).toEqual({ a: "checking", b: "ready" });
		expect(getAgentUpdateRun().stoppedAt).toBe("a");
		expect(isAgentUpdateRunning()).toBe(true);

		backend.advance(AGENT_UPDATE_CHECK_MS);
		backend.hostReport();
		await settled();
		expect(backend.deps.check).toHaveBeenLastCalledWith(
			"a",
			4,
			"request timed out",
		);
		expect(states()).toEqual({ a: "checking", b: "ready" });

		backend.advance(AGENT_UPDATE_CHECK_MS);
		backend.hostReport();
		await settled();
		expect(states()).toEqual({ a: "updated", b: "updated" });
		expect(isAgentUpdateRunning()).toBe(false);
	});

	it("shows a refusal that throws without its text, logs it, and goes on with the rest", async () => {
		const backend = fakeBackend({});
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		vi.mocked(backend.deps.update).mockRejectedValueOnce(
			new Error("backend_unreachable"),
		);
		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();

		expect(getAgentUpdateRun().rows[0]?.state).toEqual({
			kind: "refused",
			message: "",
		});
		expect(warn).toHaveBeenCalledWith(
			"[agent update] no sentence for this answer",
			expect.objectContaining({ agentId: "a", message: "backend_unreachable" }),
		);
		warn.mockRestore();
		expect(states()).toEqual({ a: "refused", b: "updated" });
	});

	it("keeps a finished run's rows listed when another starts", async () => {
		const backend = fakeBackend({});
		startAgentUpdate([candidate("a")], backend.deps);
		await settled();
		startAgentUpdate([candidate("b")], backend.deps);
		await settled();

		expect(states()).toEqual({ a: "updated", b: "updated" });
		expect(backend.calls).toEqual(["a", "b"]);
	});

	it("takes other agents beside a going run's, and keeps the ones it has", async () => {
		// One pane's agent must not keep Update agents from the others.
		const backend = fakeBackend({ a: [WORKING] });
		backend.hosts.a = { revision: "1", resting: WORKING };
		addAgentUpdate(candidate("a"), backend.deps);
		await settled();
		expect(backend.calls).toEqual(["a"]);

		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();
		// a keeps its row and its wait; b is asked at once.
		expect(backend.calls).toEqual(["a", "b"]);
		expect(states()).toEqual({ a: "waiting", b: "updated" });
		expect(getAgentUpdateRun().cardAnswered).toBe(true);
	});

	it("leaves the agent it stopped at as it is when its pane hands it over again", async () => {
		const backend = fakeBackend({ a: [NOT_STARTED] }, { a: [NOT_STARTED] });
		addAgentUpdate(candidate("a"), backend.deps);
		await settled();
		expect(getAgentUpdateRun().stoppedAt).toBe("a");

		// Its Host may still read as ready: the row stays, and so does the stop,
		// so Start again and Go on without it still apply.
		expect(addAgentUpdate(candidate("a"), backend.deps)).toEqual(NOT_STARTED);
		await settled();
		expect(backend.calls).toEqual(["a"]);
		expect(states()).toEqual({ a: "start_failed" });
		expect(getAgentUpdateRun().stoppedAt).toBe("a");
		expect(held("a")?.state).toEqual(NOT_STARTED);
		// A pane hand-off doesn't answer the card for the other agents.
		expect(getAgentUpdateRun().cardAnswered).toBe(false);
	});

	it("asks nothing of an agent handed over while it stops at another", async () => {
		const backend = fakeBackend({ a: [NOT_STARTED] }, { a: [NOT_STARTED] });
		addAgentUpdate(candidate("a"), backend.deps);
		await settled();
		expect(addAgentUpdate(candidate("b"), backend.deps)).toEqual(READY);
		await settled();
		expect(backend.calls).toEqual(["a"]);
		expect(held("b")?.state).toEqual(READY);

		goOnWithoutAgent();
		await settled();
		expect(backend.calls).toEqual(["a", "b"]);
		expect(states()).toEqual({ a: "start_failed", b: "updated" });
	});
});

describe("Update agents after each update", () => {
	afterEach(() => resetAgentUpdateRunForTest());

	const SCHEDULED: AgentUpdateRowState = {
		kind: "waiting",
		reason: "scheduled_tasks",
		message: "",
	};
	const holdsAsked = (backend: ReturnType<typeof fakeBackend>) =>
		vi
			.mocked(backend.deps.update)
			.mock.calls.map(([asked]) => [
				asked.agentId,
				asked.scheduledWorkHolds === true,
			]);

	it("takes each agent once per session, each restart waiting for its scheduled tasks", async () => {
		const backend = fakeBackend({});
		startAutomaticAgentUpdate(
			[candidate("a"), candidate("b")],
			backend.deps,
			true,
		);
		await settled();

		expect(states()).toEqual({ a: "updated", b: "updated" });
		expect(holdsAsked(backend)).toEqual([
			["a", true],
			["b", true],
		]);
		expect(getAgentUpdateRun().automatic).toBe(true);
		expect(getAgentUpdateRun().cardAnswered).toBe(false);

		// A row that ended is not taken again; a new release is.
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		expect(backend.calls).toEqual(["a", "b"]);
		startAutomaticAgentUpdate(
			[{ ...candidate("a"), toVersion: "0.2.151" }],
			backend.deps,
			true,
		);
		await settled();
		expect(backend.calls).toEqual(["a", "b", "a"]);
	});

	it("leaves an agent a person or its pane handed over as it was asked", async () => {
		const backend = fakeBackend({ a: [WORKING] });
		startAgentUpdate([candidate("a")], backend.deps);
		await settled();
		startAutomaticAgentUpdate(
			[candidate("a"), candidate("b")],
			backend.deps,
			true,
		);
		await settled();

		expect(holdsAsked(backend)).toEqual([
			["a", false],
			["b", true],
		]);
	});

	it("takes an agent it left back without holds when the person asks", async () => {
		const backend = fakeBackend({
			a: [{ kind: "refused", message: "no" }, { kind: "updated" }],
		});
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		expect(states()).toEqual({ a: "refused" });

		startAgentUpdate([candidate("a")], backend.deps);
		await settled();
		expect(holdsAsked(backend)).toEqual([
			["a", true],
			["a", false],
		]);
		expect(states()).toEqual({ a: "updated" });
	});

	it("waits at scheduled tasks until the agent rests again, not on a timer", async () => {
		const backend = fakeBackend({ a: [SCHEDULED, { kind: "updated" }] });
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		expect(states()).toEqual({ a: "waiting" });

		backend.advance(AGENT_UPDATE_RETRY_MS * 5);
		backend.tick();
		await settled();
		expect(backend.calls).toEqual(["a"]);

		// A turn ended, as when a scheduled task ran.
		backend.hosts.a = { revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(holdsAsked(backend)).toEqual([
			["a", true],
			["a", true],
		]);
		expect(states()).toEqual({ a: "updated" });
	});

	it("restarts an agent its scheduled tasks hold when the person says Update now", async () => {
		const backend = fakeBackend({ a: [SCHEDULED, { kind: "updated" }] });
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		// Only a row its scheduled tasks hold takes Update now.
		updateAgentNow("b");

		let row: AgentUpdateRowState | undefined;
		backend.deps.update = vi.fn(async (asked: AgentUpdateCandidate) => {
			row = getAgentUpdateRun().rows[0]?.state;
			backend.calls.push(`${asked.agentId} holds ${asked.scheduledWorkHolds}`);
			return { kind: "updated" } as const;
		});
		updateAgentNow("a");
		expect(getAgentUpdateRun().rows[0]?.state).toEqual({
			kind: "ready",
			scheduled: true,
		});
		await settled();

		expect(row).toEqual({ kind: "updating" });
		expect(backend.calls).toEqual(["a", "a holds false"]);
		expect(states()).toEqual({ a: "updated" });
	});
});

describe("Ask to finish", () => {
	afterEach(() => resetAgentUpdateRunForTest());

	const BACKGROUND: AgentUpdateRowState = {
		kind: "waiting",
		reason: "agent_background_work",
		message: "",
	};
	const ASKED: AgentUpdateRowState = {
		kind: "waiting",
		reason: "asked_to_finish",
		message: "",
	};
	const rowState = (agentId: string) =>
		getAgentUpdateRun().rows.find((row) => row.agentId === agentId)?.state;
	const ask = { sessionId: "session-a", version: "0.2.150" };
	const restartedOn = (session: string, revision = "1") => ({
		session,
		revision,
		resting: READY,
	});
	/** Agent a, held by its background work until the run asks again. */
	const busy = (...then: AgentUpdateRowState[]) => {
		const backend = fakeBackend({ a: [BACKGROUND, ...then] });
		backend.hosts.a = { revision: "1", resting: BACKGROUND };
		return backend;
	};

	it("asks an agent its background work holds once, restarts it once it rests, and tells it to start again", async () => {
		const backend = busy({ kind: "updated" });
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		// The backend was asked first: an agent at rest needs no asking.
		expect(backend.calls).toEqual(["a"]);
		expect(backend.messages).toEqual([
			["a", "session-a", finishUpText(candidate("a"))],
		]);
		expect(rowState("a")).toEqual(ASKED);
		expect(backend.asks).toEqual({ a: ask });

		// Asked for this release already: never again.
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		expect(backend.messages).toHaveLength(1);

		// It ended its work and rests: restarted, and its new Host is starting.
		backend.hosts.a = { revision: "2", resting: READY };
		vi.mocked(backend.deps.update).mockImplementationOnce(async () => {
			backend.hosts.a = { session: "session-a2", resting: READY };
			return { kind: "updated" };
		});
		backend.hostReport();
		await settled();
		// Until it is told, its row says Dure tells it.
		expect(rowState("a")).toEqual({ kind: "updated", untold: true });
		expect(backend.messages).toHaveLength(1);
		expect(backend.watching()).toBe(true);

		// At its prompt: told, and nothing is left to watch for.
		backend.hosts.a = restartedOn("session-a2");
		backend.hostReport();
		await settled();
		expect(backend.messages[1]).toEqual([
			"a",
			"session-a2",
			startAgainText("0.2.150"),
		]);
		expect(backend.asks).toEqual({});
		expect(backend.watching()).toBe(false);
	});

	it("restarts an agent that rests by the time it would be asked", async () => {
		const backend = fakeBackend({});
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		expect(states()).toEqual({ a: "updated" });
		expect(backend.messages).toEqual([]);
		expect(backend.asks).toEqual({});
	});

	it("asks no agent held by anything but its background work", async () => {
		const held = [
			"agent_working",
			"agent_provider_limit",
			"scheduled_beside_unknown",
			"account_switch_pending",
		] as const;
		for (const reason of held) {
			const backend = fakeBackend({
				a: [{ kind: "waiting", reason, message: "" }],
			});
			backend.hosts.a = { revision: "1", resting: BACKGROUND };
			askAgentsToFinish([candidate("a")], backend.deps);
			await settled();
			expect(backend.messages).toEqual([]);
			expect(rowState("a")).toMatchObject({ reason });
			resetAgentUpdateRunForTest();
		}
	});

	it("says that unsent text keeps it from asking, and asks once the prompt is free", async () => {
		const UNSENT: AgentUpdateRowState = {
			kind: "waiting",
			reason: "controller_input_pending",
			message: "",
		};
		// The backend names the background work first, also beside unsent text.
		const backend = busy(BACKGROUND, BACKGROUND);
		backend.refusing.set("a", "unsent_text");
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		expect(backend.calls).toEqual(["a"]);
		expect(backend.asks).toEqual({});
		expect(rowState("a")).toEqual(UNSENT);

		// Still there a minute later.
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.tick();
		await settled();
		expect(backend.calls).toEqual(["a", "a"]);
		expect(rowState("a")).toEqual(UNSENT);

		backend.refusing.clear();
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.tick();
		await settled();
		expect(backend.messages).toHaveLength(1);
		expect(backend.asks).toEqual({ a: ask });
		expect(rowState("a")).toEqual(ASKED);
	});

	it("doesn't count an agent as asked when a turn began or its session moved, and says why it waits now", async () => {
		const moved = busy(WORKING);
		moved.refusing.set("a", "not_sent");
		askAgentsToFinish([candidate("a")], moved.deps);
		await settled();
		expect(moved.asks).toEqual({});
		expect(moved.calls).toEqual(["a", "a"]);
		expect(rowState("a")).toEqual(WORKING);
		resetAgentUpdateRunForTest();

		const working = busy(WORKING);
		working.hosts.a = { revision: "1", resting: WORKING };
		askAgentsToFinish([candidate("a")], working.deps);
		await settled();
		expect(working.messages).toEqual([]);
		expect(working.asks).toEqual({});
		expect(rowState("a")).toEqual(WORKING);
	});

	it("says when the message after the restart was refused, and sends it once the Host reports a change", async () => {
		const backend = busy({ kind: "updated" });
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		backend.refusing.set("a", "unsent_text");
		backend.hosts.a = restartedOn("session-a2");
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.hostReport();
		await settled();
		expect(rowState("a")).toEqual({ kind: "updated", untold: true });
		expect(isAgentUpdateRunning()).toBe(false);

		// Nothing new from its Host: not sent again.
		backend.refusing.clear();
		backend.hostReport();
		await settled();
		expect(backend.messages).toHaveLength(1);

		backend.hosts.a = restartedOn("session-a2", "2");
		backend.hostReport();
		await settled();
		expect(backend.messages).toHaveLength(2);
		expect(rowState("a")).toEqual({ kind: "updated" });
		expect(backend.asks).toEqual({});
	});

	it("tells a restarted agent only once it reported its own start and rests, also after another message went in first", async () => {
		const backend = busy({ kind: "updated" });
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		// Its start report was lost: nothing is typed into the new session.
		backend.hosts.a = { ...restartedOn("session-a2"), reported: false };
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.hostReport();
		await settled();
		expect(rowState("a")).toEqual({ kind: "updated", untold: true });
		expect(backend.messages).toHaveLength(1);
		expect(backend.watching()).toBe(true);

		// A teammate's message went in, and the agent works on it.
		backend.hosts.a = { ...restartedOn("session-a2", "2"), resting: WORKING };
		backend.hostReport();
		await settled();
		expect(backend.messages).toHaveLength(1);

		backend.hosts.a = restartedOn("session-a2", "3");
		backend.hostReport();
		await settled();
		expect(backend.messages[1]).toEqual([
			"a",
			"session-a2",
			startAgainText("0.2.150"),
		]);
		expect(rowState("a")).toEqual({ kind: "updated" });
		expect(backend.asks).toEqual({});
	});

	it("doesn't ask the person to tell an agent that is a Chat by now", async () => {
		const backend = busy({ kind: "updated" });
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		backend.hosts.a = { ...restartedOn("session-a2"), reported: false };
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.hostReport();
		await settled();
		expect(rowState("a")).toEqual({ kind: "updated", untold: true });

		backend.hosts.a = { session: undefined, resting: READY };
		backend.hostReport();
		await settled();
		expect(rowState("a")).toEqual({ kind: "updated" });
		expect(backend.asks).toEqual({});
	});

	it("tells an agent that restarted once more before it was told", async () => {
		const backend = busy({ kind: "updated" });
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		backend.hosts.a = { ...restartedOn("session-a2"), reported: false };
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.hostReport();
		await settled();
		expect(backend.messages).toHaveLength(1);

		backend.hosts.a = restartedOn("session-a3");
		backend.hostReport();
		await settled();
		expect(backend.messages[1]?.slice(0, 2)).toEqual(["a", "session-a3"]);
		expect(rowState("a")).toEqual({ kind: "updated" });
	});

	const REFUSED = { kind: "refused", message: "" } as const;
	const TRYING_AGAIN: AgentUpdateRowState = {
		kind: "waiting",
		reason: "trying_again",
		message: "",
	};
	/** Agent a, asked, ended its work; its restart then ends as `then` says. */
	const endedItsWork = async (...then: AgentUpdateRowState[]) => {
		const backend = busy(...then);
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		// It rests in the session it was asked in, which takes keys although
		// its latest report isn't its own.
		backend.hosts.a = { revision: "2", resting: READY, reported: false };
		backend.hostReport();
		await settled();
		const tryAgain = async () => {
			backend.advance(AGENT_UPDATE_RETRY_MS);
			backend.tick();
			await settled();
		};
		return { backend, tryAgain };
	};

	it("tries the restart of an asked agent again when it is refused for no known reason", async () => {
		const { backend, tryAgain } = await endedItsWork(REFUSED, {
			kind: "updated",
		});
		expect(rowState("a")).toEqual(TRYING_AGAIN);
		expect(isAgentUpdateRunning()).toBe(true);

		await tryAgain();
		expect(rowState("a")).toEqual({ kind: "updated", untold: true });
		expect(backend.messages).toHaveLength(1);
	});

	it("ends the row after three refusals for no known reason, and tells the agent once", async () => {
		const { backend, tryAgain } = await endedItsWork(REFUSED, REFUSED, REFUSED);
		await tryAgain();
		expect(rowState("a")).toEqual(TRYING_AGAIN);
		expect(backend.messages).toHaveLength(1);

		await tryAgain();
		expect(rowState("a")).toEqual(REFUSED);
		expect(backend.messages.slice(1)).toEqual([
			["a", "session-a", notRestartedText()],
		]);
		expect(backend.asks).toEqual({});

		await tryAgain();
		expect(backend.calls).toEqual(["a", "a", "a", "a"]);
		expect(backend.messages).toHaveLength(2);
		expect(isAgentUpdateRunning()).toBe(false);
	});

	it("tells an asked agent that can't be restarted to start its work again, where it runs", async () => {
		const refusal = { kind: "refused", message: "Why not." } as const;
		const { backend } = await endedItsWork(refusal);
		expect(rowState("a")).toEqual(refusal);
		expect(backend.messages[1]).toEqual(["a", "session-a", notRestartedText()]);
		expect(backend.asks).toEqual({});
		expect(isAgentUpdateRunning()).toBe(false);
		expect(backend.watching()).toBe(false);
	});

	it("says Dure tells an asked agent that Start again restarted, until it is told", async () => {
		const backend = fakeBackend(
			{ a: [BACKGROUND, NOT_STARTED] },
			{ a: [NOT_STARTED] },
		);
		backend.hosts.a = { revision: "1", resting: BACKGROUND };
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		backend.hosts.a = { revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(rowState("a")).toEqual(NOT_STARTED);

		backend.hosts.a = { ...restartedOn("session-a2", "3"), reported: false };
		startAgentAgain("a");
		await settled();
		expect(rowState("a")).toEqual({ kind: "updated", untold: true });
		expect(backend.messages).toHaveLength(1);

		backend.hosts.a = restartedOn("session-a2", "4");
		backend.hostReport();
		await settled();
		expect(backend.messages[1]?.slice(0, 2)).toEqual(["a", "session-a2"]);
		expect(rowState("a")).toEqual({ kind: "updated" });
	});

	it("still asks an agent whose first restart was refused", async () => {
		const backend = fakeBackend({
			a: [{ kind: "refused", message: "" }, BACKGROUND],
		});
		backend.hosts.a = { revision: "1", resting: BACKGROUND };
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		expect(backend.messages).toEqual([]);

		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.tick();
		await settled();
		expect(backend.messages).toHaveLength(1);
		expect(rowState("a")).toEqual(ASKED);
	});

	it("asks an agent the run took by itself once it waited 10 minutes for its background work, also over turns in between", async () => {
		const backend = fakeBackend({
			a: [BACKGROUND, WORKING, BACKGROUND, BACKGROUND],
		});
		backend.hosts.a = { revision: "1", resting: BACKGROUND };
		const look = async (ms: number) => {
			backend.advance(ms);
			backend.tick();
			await settled();
		};
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		await look(AGENT_UPDATE_RETRY_MS);
		expect(rowState("a")).toEqual(WORKING);
		await look(AGENT_UPDATE_ASK_MS - AGENT_UPDATE_RETRY_MS - 1);
		expect(rowState("a")).toEqual(BACKGROUND);
		expect(backend.messages).toEqual([]);

		await look(1);
		expect(backend.messages).toEqual([
			["a", "session-a", finishUpText(candidate("a"))],
		]);
		expect(rowState("a")).toEqual(ASKED);
		await look(AGENT_UPDATE_ASK_MS);
		expect(backend.messages).toHaveLength(1);
	});

	it("tries again by itself an agent it is to ask whose restart was refused for no known reason, and asks it", async () => {
		const backend = fakeBackend({ a: [BACKGROUND, REFUSED, BACKGROUND] });
		backend.hosts.a = { revision: "1", resting: BACKGROUND };
		const look = async (ms: number) => {
			backend.advance(ms);
			backend.tick();
			await settled();
		};
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		await look(AGENT_UPDATE_RETRY_MS);
		expect(rowState("a")).toEqual(TRYING_AGAIN);
		await look(AGENT_UPDATE_RETRY_MS);
		expect(rowState("a")).toEqual(BACKGROUND);
		expect(backend.calls).toEqual(["a", "a", "a"]);
		expect(backend.messages).toEqual([]);

		await look(AGENT_UPDATE_ASK_MS - 2 * AGENT_UPDATE_RETRY_MS);
		expect(backend.messages).toEqual([
			["a", "session-a", finishUpText(candidate("a"))],
		]);
		expect(rowState("a")).toEqual(ASKED);
	});

	it("gives an agent it asked by itself three tries after the ask, whatever was refused before", async () => {
		const answers: Record<string, AgentUpdateRowState[]> = {
			a: [BACKGROUND, REFUSED, REFUSED, BACKGROUND],
		};
		const backend = fakeBackend(answers);
		backend.hosts.a = { revision: "1", resting: BACKGROUND };
		const look = async (ms: number) => {
			backend.advance(ms);
			backend.tick();
			await settled();
		};
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		await look(AGENT_UPDATE_RETRY_MS);
		await look(AGENT_UPDATE_RETRY_MS);
		expect(rowState("a")).toEqual(TRYING_AGAIN);
		await look(AGENT_UPDATE_ASK_MS - 2 * AGENT_UPDATE_RETRY_MS);
		expect(rowState("a")).toEqual(ASKED);

		answers.a.splice(0, answers.a.length, REFUSED, { kind: "updated" });
		backend.hosts.a = { revision: "2", resting: READY, reported: false };
		backend.hostReport();
		await settled();
		expect(rowState("a")).toEqual(TRYING_AGAIN);
		expect(backend.messages).toHaveLength(1);
	});

	it("doesn't try again an agent it would ask by itself once the setting is off", async () => {
		const backend = fakeBackend({ a: [BACKGROUND, REFUSED] });
		backend.hosts.a = { revision: "1", resting: BACKGROUND };
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		startAutomaticAgentUpdate([candidate("a")], backend.deps, false);
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.tick();
		await settled();
		expect(rowState("a")).toEqual(REFUSED);
		expect(backend.messages).toEqual([]);
	});

	it("doesn't ask by itself an agent the person handed over", async () => {
		const backend = busy(BACKGROUND);
		startAgentUpdate([candidate("a")], backend.deps);
		await settled();
		backend.advance(AGENT_UPDATE_ASK_MS);
		backend.tick();
		await settled();
		expect(rowState("a")).toEqual(BACKGROUND);
		expect(backend.messages).toEqual([]);
	});

	it("asks an agent by itself once a turn at the due time ends, without 10 more minutes", async () => {
		const backend = busy(WORKING, BACKGROUND);
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		backend.hosts.a = { revision: "2", resting: WORKING };
		backend.advance(AGENT_UPDATE_ASK_MS);
		backend.tick();
		await settled();
		expect(rowState("a")).toEqual(WORKING);
		expect(backend.messages).toEqual([]);

		backend.hosts.a = { revision: "3", resting: BACKGROUND };
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.tick();
		await settled();
		expect(backend.messages).toEqual([
			["a", "session-a", finishUpText(candidate("a"))],
		]);
		expect(rowState("a")).toEqual(ASKED);
	});

	it("doesn't carry an ask time over to an agent taken anew", async () => {
		const backend = busy({ kind: "updated" }, BACKGROUND);
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.tick();
		await settled();
		expect(rowState("a")).toEqual({ kind: "updated" });

		backend.advance(AGENT_UPDATE_ASK_MS);
		startAgentUpdate(
			[{ ...candidate("a"), toVersion: "0.2.151" }],
			backend.deps,
		);
		await settled();
		expect(rowState("a")).toEqual(BACKGROUND);
		expect(backend.messages).toEqual([]);
	});

	it("asks nobody by itself once the setting is turned off, though the person still can", async () => {
		const backend = busy(WORKING, BACKGROUND);
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		// Its ask came due during a turn.
		backend.hosts.a = { revision: "2", resting: WORKING };
		backend.advance(AGENT_UPDATE_ASK_MS);
		backend.tick();
		await settled();
		startAutomaticAgentUpdate([candidate("a")], backend.deps, false);
		backend.hosts.a = { revision: "3", resting: BACKGROUND };
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.tick();
		await settled();
		expect(rowState("a")).toEqual(BACKGROUND);
		expect(backend.messages).toEqual([]);

		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		expect(backend.messages).toHaveLength(1);
		expect(rowState("a")).toEqual(ASKED);
	});

	it("asks by itself again once the setting is back on", async () => {
		const backend = busy();
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		startAutomaticAgentUpdate([candidate("a")], backend.deps, false);
		backend.advance(AGENT_UPDATE_ASK_MS);
		backend.tick();
		await settled();
		expect(backend.messages).toEqual([]);

		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		backend.tick();
		await settled();
		expect(backend.messages).toHaveLength(1);
		expect(rowState("a")).toEqual(ASKED);
	});

	it("doesn't ask by itself an agent the person updates now", async () => {
		const scheduled: AgentUpdateRowState = {
			kind: "waiting",
			reason: "scheduled_tasks",
			message: "",
		};
		const backend = busy(scheduled, BACKGROUND);
		startAutomaticAgentUpdate([candidate("a")], backend.deps, true);
		await settled();
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.tick();
		await settled();
		expect(rowState("a")).toEqual(scheduled);

		updateAgentNow("a");
		await settled();
		backend.advance(AGENT_UPDATE_ASK_MS);
		backend.tick();
		await settled();
		expect(rowState("a")).toEqual(BACKGROUND);
		expect(backend.messages).toEqual([]);
	});

	it("tells a restarted agent although the run stops at another", async () => {
		const backend = fakeBackend(
			{ a: [BACKGROUND], b: [NOT_STARTED] },
			{ b: [NOT_STARTED] },
		);
		backend.hosts.a = { revision: "1", resting: BACKGROUND };
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		startAgentUpdate([candidate("b")], backend.deps);
		await settled();
		expect(getAgentUpdateRun().stoppedAt).toBe("b");

		// Restarted in its pane meanwhile.
		backend.hosts.a = restartedOn("session-a2");
		backend.hostReport();
		await settled();
		expect(backend.messages).toHaveLength(2);
		expect(backend.asks).toEqual({});
	});

	it("goes on after an app restart: takes an asked agent once, asks it nothing, and tells one that restarted meanwhile", async () => {
		const backend = busy({ kind: "updated" });
		backend.asks.a = ask;
		backend.asks.b = { sessionId: "session-b", version: "0.2.150" };
		backend.hosts.b = restartedOn("session-b2");
		startAutomaticAgentUpdate(
			[candidate("a"), candidate("c")],
			backend.deps,
			false,
		);
		await settled();
		expect(backend.calls).toEqual(["a"]);
		expect(rowState("a")).toEqual(ASKED);
		expect(backend.messages).toEqual([
			// Not restarted by this run, which can't say on which release.
			["b", "session-b2", startAgainText()],
		]);
		expect(backend.asks).toEqual({ a: ask });

		// A row that ended isn't taken again in this app session.
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.hostReport();
		await settled();
		expect(states()).toEqual({ a: "updated" });
		startAutomaticAgentUpdate([candidate("a")], backend.deps, false);
		await settled();
		expect(backend.calls).toEqual(["a", "a"]);
	});

	it("takes an asked agent as it was told, its restart waiting for no scheduled tasks, also with the setting on", async () => {
		const backend = busy();
		backend.asks.a = ask;
		startAutomaticAgentUpdate(
			[candidate("a"), candidate("c")],
			backend.deps,
			true,
		);
		await settled();
		expect(
			getAgentUpdateRun().rows.map((row) => [
				row.agentId,
				row.scheduledWorkHolds,
			]),
		).toEqual([
			["a", false],
			["c", true],
		]);
	});

	it("may ask again for a newer release, and names that one after the restart", async () => {
		const backend = busy({ kind: "updated" });
		backend.asks.a = { ...ask, version: "0.2.149" };
		askAgentsToFinish([candidate("a")], backend.deps);
		await settled();
		expect(backend.messages).toHaveLength(1);
		expect(backend.asks).toEqual({ a: ask });
	});

	it("forgets an agent that was removed or is a Chat by now", async () => {
		const backend = fakeBackend({});
		backend.asks.a = ask;
		backend.hosts.a = { session: undefined, resting: READY };
		startAutomaticAgentUpdate([], backend.deps, false);
		await settled();
		expect(backend.asks).toEqual({});
		expect(backend.messages).toEqual([]);
		expect(backend.watching()).toBe(false);
	});

	it("restarts an agent over background work as a one-shot override and tells the restarted session to resume it", async () => {
		const backend = fakeBackend({
			a: [
				{ kind: "waiting", reason: "agent_background_work", message: "" },
				{ kind: "updated" },
			],
		});
		startAgentUpdate([candidate("a")], backend.deps);
		await settled();
		expect(getAgentUpdateRun().rows[0]?.state).toEqual({
			kind: "waiting",
			reason: "agent_background_work",
			message: "",
		});

		restartAgentOverBackgroundWork(candidate("a"), backend.deps);
		await settled();
		expect(backend.deps.update).toHaveBeenLastCalledWith(
			expect.objectContaining({ agentId: "a", stopBackgroundWork: true }),
		);
		expect(getAgentUpdateRun().rows[0]?.stopBackgroundWork).toBe(false);
		expect(getAgentUpdateRun().rows[0]?.state).toEqual({
			kind: "updated",
			untold: true,
		});
		expect(backend.asks.a).toEqual({
			sessionId: "session-a",
			version: "0.2.150",
		});

		// Once the restarted session reports ready, Dure tells it to start its
		// background work again.
		backend.hosts.a = { session: "session-a2", revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.messages).toEqual([
			["a", "session-a2", startAgainText("0.2.150")],
		]);
		expect(backend.asks).toEqual({});
		expect(getAgentUpdateRun().rows[0]?.state).toEqual({ kind: "updated" });
	});

	it("carries the processes the person agreed to lose once, and tells the restarted session what became of them (#4681)", async () => {
		const notice = " Dure stopped these: node (4242).";
		const agreed = {
			stopped: [{ processId: 4242, program: "node" }],
			stillRunning: [],
			notice,
		};
		const backend = fakeBackend({
			a: [WORKING, { kind: "updated", agreed }],
		});
		const list = [{ processId: 4242, startTime: "17", program: "node" }];
		restartAgentOverBackgroundWork(candidate("a"), backend.deps, list);
		await settled();
		expect(backend.deps.update).toHaveBeenLastCalledWith(
			expect.objectContaining({
				stopBackgroundWork: true,
				stopProcesses: list,
			}),
		);
		// Refused for a turn that started: no later try carries the list.
		expect(getAgentUpdateRun().rows[0]?.stopProcesses).toBeUndefined();

		restartAgentOverBackgroundWork(candidate("a"), backend.deps, list);
		await settled();
		backend.hosts.a = { session: "session-a2", revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.messages).toEqual([
			["a", "session-a2", startAgainText("0.2.150", notice)],
		]);
		expect(startAgainText("0.2.150", notice)).toMatch(
			/still need it\. Dure stopped these/,
		);
		expect(getAgentUpdateRun().rows[0]?.state).toEqual({
			kind: "updated",
			agreed,
		});
	});

	it("clears the one-shot stopBackgroundWork flag if the backend refuses for a foreground turn", async () => {
		const backend = fakeBackend({
			a: [WORKING, { kind: "updated" }],
		});
		restartAgentOverBackgroundWork(candidate("a"), backend.deps);
		await settled();
		expect(backend.deps.update).toHaveBeenNthCalledWith(
			1,
			expect.objectContaining({ agentId: "a", stopBackgroundWork: true }),
		);
		expect(getAgentUpdateRun().rows[0]?.stopBackgroundWork).toBe(false);
		expect(getAgentUpdateRun().rows[0]?.state).toEqual(WORKING);

		// A later automatic retry does not pass stopBackgroundWork: true again.
		backend.hosts.a = { session: "session-a", revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.deps.update).toHaveBeenNthCalledWith(
			2,
			expect.objectContaining({ agentId: "a", stopBackgroundWork: false }),
		);
	});

	it("hides and restores the background progress indicator state without stopping the run", async () => {
		const backend = fakeBackend({ a: [WORKING] });
		startAgentUpdate([candidate("a")], backend.deps);
		await settled();
		expect(getAgentUpdateRun().progressHidden).toBe(false);

		hideAgentUpdateProgress();
		expect(getAgentUpdateRun().progressHidden).toBe(true);
		expect(isAgentUpdateRunning()).toBe(true);

		openAgentUpdate();
		expect(getAgentUpdateRun().progressHidden).toBe(false);
		expect(getAgentUpdateRun().dialogOpen).toBe(true);
	});
});

describe("a restart the person asks of one agent", () => {
	const restart = (agentId: string) => ({
		...candidate(agentId),
		restart: true as const,
	});

	it("waits until the agent rests, then leaves the run and says how it ended", async () => {
		const backend = fakeBackend({ a: [WORKING, { kind: "updated" }] });
		backend.hosts.a = { revision: "1", resting: WORKING };
		addAgentUpdate(restart("a"), backend.deps);
		await settled();
		expect(states()).toEqual({ a: "waiting" });
		expect(backend.deps.restartAnswered).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({ agentId: "a" }),
			WORKING,
		);

		backend.hosts.a = { revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(states()).toEqual({});
		expect(backend.deps.restartAnswered).toHaveBeenCalledTimes(2);
		expect(backend.deps.restartAnswered).toHaveBeenLastCalledWith(
			expect.objectContaining({ agentId: "a" }),
			{ kind: "updated" },
		);
		expect(backend.watching()).toBe(false);
		expect(backend.ticking()).toBe(false);
	});

	it("is taken back while the agent waits, and nothing is asked of it again", async () => {
		const backend = fakeBackend({ a: [WORKING] });
		addAgentUpdate(restart("a"), backend.deps);
		await settled();
		cancelAgentRestart("a");
		await settled();
		expect(states()).toEqual({});
		expect(backend.ticking()).toBe(false);
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.tick();
		await settled();
		expect(backend.calls).toEqual(["a"]);
	});

	it("can't be taken back once it is under way, and never takes an update back", async () => {
		const backend = fakeBackend({ b: [WORKING] });
		let answer!: (state: AgentUpdateRowState) => void;
		vi.mocked(backend.deps.update).mockImplementationOnce(
			() => new Promise((resolve) => (answer = resolve)),
		);
		addAgentUpdate(restart("a"), backend.deps);
		await settled();
		expect(states()).toEqual({ a: "updating" });
		cancelAgentRestart("a");
		expect(states()).toEqual({ a: "updating" });
		answer({ kind: "updated" });
		await settled();
		expect(states()).toEqual({});

		addAgentUpdate(candidate("b"), backend.deps);
		await settled();
		cancelAgentRestart("b");
		expect(states()).toEqual({ b: "waiting" });
	});

	it("never stops the run, whether it failed or isn't known yet", async () => {
		const backend = fakeBackend(
			{
				a: [NOT_STARTED],
				b: [{ kind: "checking", sourceRevision: 4, message: "" }],
			},
			{ b: [{ kind: "updated" }] },
		);
		addAgentUpdate(restart("a"), backend.deps);
		addAgentUpdate(restart("b"), backend.deps);
		addAgentUpdate(candidate("c"), backend.deps);
		await settled();
		expect(getAgentUpdateRun().stoppedAt).toBeNull();
		expect(states()).toEqual({ b: "checking", c: "updated" });
		expect(backend.deps.restartAnswered).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({ agentId: "a" }),
			NOT_STARTED,
		);

		backend.advance(AGENT_UPDATE_CHECK_MS);
		backend.tick();
		await settled();
		expect(states()).toEqual({ c: "updated" });
	});

	it("says once what the backend first holds it back for", async () => {
		const unsent: AgentUpdateRowState = {
			kind: "waiting",
			reason: "controller_input_pending",
			message: "",
		};
		const backend = fakeBackend({ a: [unsent] });
		addAgentUpdate(restart("a"), backend.deps);
		await settled();
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.tick();
		await settled();
		expect(backend.calls).toEqual(["a", "a"]);
		expect(backend.deps.restartAnswered).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({ agentId: "a" }),
			unsent,
		);
	});

	it("puts the agent's finished update back once it is taken back or answered", async () => {
		const away: AgentUpdateRowState = { kind: "refused", message: "Away" };
		const backend = fakeBackend({
			a: [away, WORKING, away, { kind: "updated" }],
		});
		startAgentUpdate([candidate("a")], backend.deps);
		await settled();
		const finished = { ...candidate("a"), state: away };
		expect(getAgentUpdateRun().rows).toEqual([finished]);

		addAgentUpdate(restart("a"), backend.deps);
		await settled();
		expect(getAgentUpdateRun().rows).toEqual([
			{ ...restart("a"), state: WORKING, finished },
		]);
		cancelAgentRestart("a");
		expect(getAgentUpdateRun().rows).toEqual([finished]);

		addAgentUpdate(restart("a"), backend.deps);
		await settled();
		expect(getAgentUpdateRun().rows).toEqual([finished]);

		// Restarted, it runs the installed Dure too.
		addAgentUpdate(restart("a"), backend.deps);
		await settled();
		expect(getAgentUpdateRun().rows).toEqual([
			{ ...finished, state: { kind: "updated" } },
		]);
	});

	it("becomes the update when the person restarts the agent over its background work", async () => {
		const backend = fakeBackend({ a: [WORKING] });
		addAgentUpdate(restart("a"), backend.deps);
		await settled();
		restartAgentOverBackgroundWork(candidate("a"), backend.deps);
		await settled();
		expect(getAgentUpdateRun().rows).toHaveLength(1);
		expect(getAgentUpdateRun().rows[0]).not.toHaveProperty("restart");
	});

	it("becomes the update when Update agents asks for the same agent", async () => {
		const backend = fakeBackend({ a: [WORKING] });
		addAgentUpdate(restart("a"), backend.deps);
		await settled();
		startAgentUpdate([candidate("a")], backend.deps);
		expect(getAgentUpdateRun().rows).toEqual([
			{ ...candidate("a"), state: WORKING },
		]);
	});
});
