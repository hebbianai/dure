import { describe, expect, it } from "vitest";
import { renderHomeScreen, type CensusModel } from "./censusView";
import type { RestSighting } from "@/lib/agents/agentIdle";
import { homeRows, needsYou, nextHomeRests, recentlyFinished } from "./homeProjection";
import { t } from "./i18n";
import type { HubProbeSession } from "./ipc";

const now = 1_700_000_000_000;

/** A row the computer names an Agent for, managed by `manager` when given. */
function session(
	id: string,
	displayState: string,
	manager?: string,
	patch: Partial<HubProbeSession> = {},
): HubProbeSession {
	return {
		session_id: `session-${id}`,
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
		...patch,
		presentation: {
			displayState: displayState as never,
			activityAt: now - 60_000,
			projectName: "Dure",
			kind: "agent",
			provider: "claude",
			agentId: `agent-${id}`,
			...(manager ? { managerAgentId: `agent-${manager}` } : {}),
			...patch.presentation,
		},
	};
}

function model(sessions: HubProbeSession[]): CensusModel {
	return {
		census: [],
		hubs: [{ hubId: "qa-hub", hubLabel: "QA Mac", reachable: true, sessions }],
		layout: {
			desktop_order: ["Work"],
			placements: Object.fromEntries(
				sessions.map((row, order) => [row.session_id, { desktop: "Work", project: "Dure", order }]),
			),
		},
		failures: [],
		busy: false,
		emptyMessage: "",
	};
}

const rowsOf = (sessions: HubProbeSession[]) => homeRows(model(sessions), now).rows;
const agentOf = (sessions: HubProbeSession[], id: string) =>
	rowsOf(sessions).find((view) => view.row.sessionId === `session-${id}`)?.agent;

/** coordinator › lead › worker › helper, plus a second lead with nothing below. */
const team = (): HubProbeSession[] => [
	session("coordinator", "waiting"),
	session("lead", "working", "coordinator"),
	session("worker", "working", "lead"),
	session("helper", "blocked", "worker"),
	session("reviewer", "input", "coordinator"),
];

describe("home relations", () => {
	it("gives a nested agent its path at any depth and a manager its subtree", () => {
		const sessions = team();
		expect(agentOf(sessions, "helper")?.path).toEqual(["Agent coordinator", "Agent lead", "Agent worker"]);
		expect(agentOf(sessions, "coordinator")?.path).toBeUndefined();
		// Everything below, a person needed for two, the two working ones not
		// counted again among them.
		expect(agentOf(sessions, "coordinator")?.managed).toEqual({ count: 4, needsPerson: 2, working: 2 });
		expect(agentOf(sessions, "worker")?.managed).toEqual({ count: 1, needsPerson: 1, working: 0 });
		expect(agentOf(sessions, "reviewer")?.managed).toBeUndefined();
	});

	it("puts the path on the Needs you card, whatever order the waits came in", () => {
		const cards = needsYou(rowsOf(team()));
		expect(cards.map((card) => [card.view.row.title, card.view.agent?.path])).toEqual([
			["Agent helper", ["Agent coordinator", "Agent lead", "Agent worker"]],
			["Agent reviewer", ["Agent coordinator"]],
		]);
	});

	it("counts a cycle once and lists each of its agents", () => {
		const sessions = [
			session("a", "working", "b"),
			session("b", "blocked", "a"),
			session("c", "working", "b"),
		];
		const rows = rowsOf(sessions);
		expect(rows).toHaveLength(3);
		// Broken where the listing starts it: "a" is the root.
		expect(agentOf(sessions, "a")?.path).toBeUndefined();
		expect(agentOf(sessions, "b")?.path).toEqual(["Agent a"]);
		expect(agentOf(sessions, "c")?.path).toEqual(["Agent a", "Agent b"]);
		expect(agentOf(sessions, "a")?.managed).toEqual({ count: 2, needsPerson: 1, working: 1 });
	});

	it("lists an agent whose manager this phone has no row for, or that an older computer did not name, at the top", () => {
		const sessions = [
			session("orphan", "blocked", "elsewhere"),
			session("older", "input", undefined, { presentation: { agentId: undefined } }),
			session("shell", "working", undefined, { presentation: { agentId: undefined, kind: "term" } }),
		];
		for (const id of ["orphan", "older", "shell"]) {
			expect(agentOf(sessions, id)?.path).toBeUndefined();
			expect(agentOf(sessions, id)?.managed).toBeUndefined();
		}
		expect(needsYou(rowsOf(sessions)).map((card) => card.view.row.title)).toEqual([
			"Agent older",
			"Agent orphan",
		]);
	});

	it("nests the agents a lead in a plain shell started under the shell's row", () => {
		const sessions = [
			session("shell", "working", undefined, {
				session_name: "Shell",
				presentation: { agentId: undefined, kind: "term" },
			}),
			session("worker", "blocked", undefined, {
				presentation: { managerSessionId: "session-shell" },
			}),
			session("helper", "working", "worker"),
		];
		expect(agentOf(sessions, "helper")?.path).toEqual(["Shell", "Agent worker"]);
		expect(agentOf(sessions, "shell")?.managed).toEqual({
			count: 2,
			needsPerson: 1,
			working: 1,
		});
		// A shell this phone has no row for is no manager here.
		const unlisted = sessions.slice(1);
		expect(agentOf(unlisted, "worker")?.path).toBeUndefined();
	});

	it("keeps a result another agent reads out of Has a result", () => {
		const titles = (sessions: HubProbeSession[]) =>
			recentlyFinished(rowsOf(sessions), now).map((card) => card.view.row.title);
		// The founder's case: a lead's worker finished a turn, and so did the
		// person's own agent. Only the person's keeps a card.
		expect(
			titles([
				session("lead", "working", undefined, { session_name: "dure lead" }),
				session("worker", "waiting", "lead", { session_name: "roadmap-1804" }),
				session("mine", "waiting", undefined, { session_name: "Fix the home cards" }),
			]),
		).toEqual(["Fix the home cards"]);
		// Deeper down too, and the lead's own result is the person's.
		expect(
			titles([
				session("coordinator", "working"),
				session("lead", "waiting", "coordinator", { presentation: { activityAt: now - 1_000 } }),
				session("worker", "waiting", "lead"),
			]),
		).toEqual([]);
		expect(titles([session("lead", "waiting"), session("worker", "waiting", "lead")])).toEqual([
			"Agent lead",
		]);
		// An agent a plain shell started reports to the person in that shell,
		// and one whose manager this phone does not list reports to no agent here.
		expect(
			titles([
				session("shell", "working", undefined, {
					session_name: "Shell",
					presentation: { agentId: undefined, kind: "term" },
				}),
				session("started", "waiting", undefined, {
					presentation: { managerSessionId: "session-shell" },
				}),
				session("orphan", "waiting", "elsewhere"),
			]),
		).toEqual(["Agent orphan", "Agent started"]);
	});

	it("keeps an agent a person is needed for out of Has a result", () => {
		const exited = session("crashed", "waiting", undefined, {
			failure: { code: "provider_exited", terminal_epoch: "epoch-crashed", occurred_unix_ms: String(now) },
		});
		const rows = rowsOf([exited, session("done", "waiting")]);
		expect(recentlyFinished(rows, now).map((card) => card.view.row.title)).toEqual(["Agent done"]);
		expect(needsYou(rows).map((card) => card.status.kind)).toEqual(["unexpected_exit"]);
	});

	/**
	 * The desktop's fold rule over this forest: a row folds only when its whole
	 * tree, from its outermost manager down, ended and none of it needs a
	 * person, so an ended agent under a working manager stays beside it.
	 */
	it("folds a row only when its whole tree ended and none of it needs a person", () => {
		const exited = (id: string, manager?: string, patch: Partial<HubProbeSession> = {}) =>
			session(id, "exited", manager, { ready: false, lifecycle: "exited", ...patch });
		const folded = (sessions: HubProbeSession[]) =>
			rowsOf(sessions).flatMap((view) => (view.fold?.kind === "ended" ? [view.row.sessionId] : []));

		expect(folded([session("lead", "working"), exited("worker", "lead"), exited("lone")]))
			.toEqual(["session-lone"]);
		expect(folded([exited("lead"), exited("worker", "lead"), exited("helper", "worker")]))
			.toEqual(["session-lead", "session-worker", "session-helper"]);
		// The Host's own record of an exit it did not expect needs a person.
		const crashed = exited("worker", "lead", {
			failure: { code: "provider_exited", terminal_epoch: "epoch-worker", occurred_unix_ms: String(now) },
		});
		expect(folded([exited("lead"), crashed])).toEqual([]);
		// Unknown never folds, even under an ended manager.
		expect(folded([exited("lead"), session("worker", "unknown", "lead")])).toEqual([]);
		// The Host's word that a session ended outranks an older word about it.
		expect(folded([session("stale", "waiting", undefined, { ready: false, lifecycle: "exited" })]))
			.toEqual(["session-stale"]);
	});

	/**
	 * Idle is the same whole-tree rule over the rows this phone saw resting
	 * for over an hour: a lead folds only with everything it manages, and
	 * the tree is dated by its latest rest.
	 */
	it("folds a row under Idle only when its whole tree rested for over an hour", () => {
		const HOUR = 60 * 60 * 1000;
		/** A row last active `hours` ago, which home has no result for. */
		const resting = (id: string, hours: number, manager?: string, patch: Partial<HubProbeSession> = {}) =>
			session(id, "unknown", manager, { ...patch, presentation: { activityAt: now - hours * HOUR, ...patch.presentation } });
		const folds = (sessions: HubProbeSession[]) => {
			const listing = model(sessions);
			const rests = nextHomeRests(new Map(), listing, now);
			return homeRows({ ...listing, rests }, now).rows.flatMap((view) =>
				view.fold ? [[view.row.sessionId, view.fold.kind, view.fold.restingSince]] : [],
			);
		};

		expect(folds([resting("lead", 5), resting("worker", 3, "lead"), resting("lone", 0.5)])).toEqual([
			["session-lead", "idle", now - 3 * HOUR],
			["session-worker", "idle", now - 3 * HOUR],
		]);
		// Anything in the tree still at work, or a person needed, keeps it open.
		expect(folds([resting("lead", 5), session("worker", "working", "lead")])).toEqual([]);
		expect(folds([resting("lead", 5), session("worker", "input", "lead")])).toEqual([]);
		// An agent the Host is still starting is not at rest, whatever its mark.
		expect(folds([resting("lead", 5, undefined, { lifecycle: "starting", ready: false })])).toEqual([]);
		// A worker that ended under a lead at rest rests with it, and Ended
		// still takes a tree only when all of it ended.
		const ended = resting("worker", 2, "lead", { lifecycle: "exited", ready: false });
		expect(folds([resting("lead", 5), ended]).map(([, kind]) => kind)).toEqual(["idle", "idle"]);
		expect(folds([ended]).map(([, kind]) => kind)).toEqual(["ended"]);

		// A plain shell reports no state: it is as idle as the agents it
		// started, and alone it stays in view (censusView.test.ts).
		const { presentation: _none, ...shellSession } = session("shell", "waiting");
		const shell: HubProbeSession = {
			...shellSession,
			provider_id: "local-shell",
			presentation: { kind: "term" },
		};
		const startedBy = (id: string, state: string, hours: number) =>
			session(id, state, undefined, {
				presentation: { managerSessionId: "session-shell", activityAt: now - hours * HOUR },
			});
		expect(folds([shell, startedBy("worker", "unknown", 5), startedBy("helper", "waiting", 30)]))
			.toEqual([
				["session-shell", "idle", now - 5 * HOUR],
				["session-worker", "idle", now - 5 * HOUR],
				["session-helper", "idle", now - 5 * HOUR],
			]);
		expect(folds([shell, startedBy("worker", "unknown", 5), startedBy("busy", "working", 0)])).toEqual([]);
	});

	/** What this phone remembers between catalog reads (`nextHomeRests`). */
	it("times a rest from the read that saw it begin, and dates one it found by the last activity", () => {
		const MINUTE = 60_000;
		const read = (previous: ReadonlyMap<string, RestSighting>, sessions: HubProbeSession[], at: number) =>
			nextHomeRests(previous, model(sessions), at);

		const working = read(new Map(), [session("worker", "working")], now);
		expect(working.get("agent:agent-worker")).toEqual({ kind: "busy" });
		const settled = read(working, [session("worker", "waiting")], now + 5 * MINUTE);
		expect(settled.get("agent:agent-worker")).toEqual({ kind: "settled", at: now + 5 * MINUTE });
		// Still resting: the first sighting stands.
		expect(read(settled, [session("worker", "waiting")], now + 50 * MINUTE).get("agent:agent-worker"))
			.toEqual({ kind: "settled", at: now + 5 * MINUTE });
		// A computer that went quiet no longer names its agents, so what this
		// phone saw of them goes; one found resting when it answers again is
		// dated by its last activity.
		const quiet = model([session("worker", "waiting")]);
		const unanswered = nextHomeRests(
			settled,
			{ ...quiet, hubs: quiet.hubs.map((hub) => ({ ...hub, reachable: false })) },
			now + 10 * MINUTE,
		);
		expect(unanswered.has("agent:agent-worker")).toBe(false);
		expect(read(unanswered, [session("worker", "waiting")], now + 20 * MINUTE).get("agent:agent-worker"))
			.toEqual({ kind: "found", at: now + 20 * MINUTE });
		// No longer listed: forgotten.
		expect(read(settled, [], now + 10 * MINUTE).size).toBe(0);
	});

	it("draws the path over the card and the list row, and what a manager manages under them", () => {
		document.body.replaceChildren(
			renderHomeScreen(model(team()), {
				open: () => {},
				selectDesktop: () => {},
				pair: () => {},
				settings: () => {},
				refresh: () => {},
				hold: () => {},
			}),
		);
		const helper = document.querySelector('[data-needs-you="session-helper"]')!;
		expect(helper.querySelector(".home-card__path")?.textContent).toBe(
			"Agent coordinator › Agent lead › Agent worker",
		);
		expect(helper.querySelector(".home-card__managed")).toBeNull();

		const row = (id: string) => document.querySelector(`[data-session-id="session-${id}"]`)!;
		expect(row("coordinator").querySelector(".session-row__path")).toBeNull();
		expect(row("coordinator").querySelector(".session-row__managed")?.textContent).toBe(
			[
				t("home.row.manages", { n: 4 }),
				t("home.row.managedNeedYou", { n: 2 }),
				t("home.row.managedWorking", { n: 2 }),
			].join(" · "),
		);
		expect(row("worker").querySelector(".session-row__path")?.textContent).toBe(
			"Agent coordinator › Agent lead",
		);
		expect(row("worker").querySelector(".session-row__managed")?.textContent).toBe(
			[t("home.row.manages", { n: 1 }), t("home.row.managedNeedYou", { n: 1 })].join(" · "),
		);
	});
});
