import { describe, expect, it } from "vitest";
import {
	type AgentRelationEdge,
	buildAgentRelations,
} from "@/lib/agents/relations/agentRelations";
import {
	RESULTS_TODAY_FOLD_KEY,
	type WorkListBranch,
	type WorkListFold,
	type WorkListFoldKind,
	type WorkListOpen,
	type WorkListRow,
	type WorkViewList,
	type WorkViewListFacts,
	workBranchLines,
	workFoldKey,
	workFoldRowCount,
	workGroupKey,
	workListDrawnRows,
	workListFoldKeys,
	workListManagers,
	workListOrder,
	workManagedKey,
	workViewList,
} from "@/lib/work/workViewList";

const projects = [
	{ id: "p-app", name: "app" },
	{ id: "p-api", name: "api" },
];

function edge(child: string, manager: string): AgentRelationEdge {
	return { child, manager, source: "run_parent_session" };
}

function facts(
	agents: readonly { key: string; projectId?: string }[],
	edges: readonly AgentRelationEdge[] = [],
	overrides: Partial<WorkViewListFacts> = {},
): WorkViewListFacts {
	return {
		agents,
		shells: [],
		relations: buildAgentRelations(
			agents.map((agent) => agent.key),
			edges,
		),
		needsYou: [],
		resultsToday: [],
		ended: [],
		idle: [],
		projects,
		depth: "top",
		grouping: "project",
		...overrides,
	};
}

const keys = (rows: readonly { key: string }[]) => rows.map((row) => row.key);
const foldOf = (
	group: WorkViewList["groups"][number],
	kind: WorkListFoldKind,
) => group.folds.find((fold) => fold.kind === kind) as WorkListFold;
const emptyFolds = (groupKey: string) => [
	{ key: `idle:${groupKey}`, kind: "idle", level: 0, rows: [] },
	{ key: `ended:${groupKey}`, kind: "ended", level: 0, rows: [] },
];
const open = (
	folds: readonly string[] = [],
	managers: Record<string, boolean> = {},
): WorkListOpen => ({ folds, managers });
/** Where each row stands: its key, the manager it stands under and its
 * level. */
const placed = (rows: readonly WorkListRow[]) =>
	rows.map(({ key, under, level }) => ({
		key,
		...(under === undefined ? {} : { under }),
		level,
	}));
/** What a branch draws, a line each: a row's key, two spaces in per level,
 * with ▾ or ▸ on a managing row as it is open or closed; a fold as its kind
 * and how many rows it holds. */
const drawn = (
	branch: WorkListBranch,
	managers: Record<string, boolean> = {},
): string[] =>
	workBranchLines(branch, managers).map((line) =>
		line.kind === "row"
			? `${"  ".repeat(line.row.level)}${line.row.key}${
					line.row.managed ? (line.open ? " ▾" : " ▸") : ""
				}`
			: `${"  ".repeat(line.fold.level)}[${line.fold.kind} · ${line.fold.rows.length}]`,
	);
const idle = (...entries: [string, number][]) =>
	entries.map(([key, restingSince]) => ({ key, restingSince }));

describe("workViewList", () => {
	it("lists every agent, whatever its backend, pane or project, in project groups", () => {
		const list = workViewList(
			facts([
				{ key: "local", projectId: "p-app" },
				{ key: "ssh", projectId: "p-api" },
				{ key: "paneless", projectId: "p-app" },
				{ key: "unregistered-project", projectId: "p-gone" },
				{ key: "no-project" },
			]),
		);
		expect(
			list.groups.map((group) => [group.projectName, keys(group.rows)]),
		).toEqual([
			["app", ["local", "paneless"]],
			["api", ["ssh"]],
			[undefined, ["unregistered-project", "no-project"]],
		]);
	});

	it("puts each project's top-level agents first, each holding the agents it manages", () => {
		const list = workViewList(
			facts(
				[
					{ key: "lead", projectId: "p-app" },
					{ key: "worker", projectId: "p-app" },
					// A worker elsewhere still sits under its manager.
					{ key: "api-worker", projectId: "p-api" },
				],
				[edge("worker", "lead"), edge("api-worker", "lead")],
			),
		);
		expect(
			list.groups.map((group) => [group.key, group.projectName, keys(group.rows)]),
		).toEqual([["project:p-app", "app", ["lead"]]]);
		expect(list.groups[0].folds).toEqual(emptyFolds("project:p-app"));
		expect(drawn(list.groups[0])).toEqual(["lead ▾", "  worker", "  api-worker"]);
	});

	it("expands every subtree depth first, in start order", () => {
		const list = workViewList(
			facts(
				[
					{ key: "a", projectId: "p-app" },
					{ key: "b", projectId: "p-app" },
					{ key: "c", projectId: "p-app" },
					{ key: "d", projectId: "p-app" },
					{ key: "e", projectId: "p-app" },
				],
				[edge("b", "a"), edge("c", "b"), edge("d", "a"), edge("e", "c")],
				{ depth: "all" },
			),
		);
		expect(drawn(list.groups[0])).toEqual([
			"a ▾",
			"  b ▾",
			"    c ▾",
			"    e",
			"  d",
		]);
	});

	it("indents a row at most two levels, a deeper one standing under the manager a level to its left", () => {
		const list = workViewList(
			facts(
				["a", "b", "c", "d", "e"].map((key) => ({ key, projectId: "p-app" })),
				[edge("b", "a"), edge("c", "b"), edge("d", "c"), edge("e", "d")],
				{ depth: "all" },
			),
		);
		// d and e stand at c's level, under b, so their paths name c and c › d.
		expect(placed(workListDrawnRows(list, open()))).toEqual([
			{ key: "a", level: 0 },
			{ key: "b", under: "a", level: 1 },
			{ key: "c", under: "b", level: 2 },
			{ key: "d", under: "b", level: 2 },
			{ key: "e", under: "b", level: 2 },
		]);
	});

	it("is one list without grouping", () => {
		const list = workViewList(
			facts(
				[
					{ key: "a", projectId: "p-api" },
					{ key: "b", projectId: "p-app" },
					{ key: "c" },
				],
				[],
				{ grouping: "none" },
			),
		);
		expect(list.groups).toEqual([
			{
				key: "all",
				rows: [
					{ key: "a", level: 0 },
					{ key: "b", level: 0 },
					{ key: "c", level: 0 },
				],
				folds: emptyFolds("all"),
			},
		]);
	});

	it("lists what needs a person at any depth in the needs-you order, a paneless chat grandchild included", () => {
		// The chat grandchild is flagged by its backend's runtime tier through
		// the needs-person map; the list only follows the order it is given.
		const list = workViewList(
			facts(
				[
					{ key: "coordinator", projectId: "p-app" },
					{ key: "worker", projectId: "p-app" },
					{ key: "chat-grandchild", projectId: "p-app" },
				],
				[edge("worker", "coordinator"), edge("chat-grandchild", "worker")],
				{ needsYou: ["chat-grandchild", "gone"] },
			),
		);
		expect(list.needsYou).toEqual([{ key: "chat-grandchild", level: 0 }]);
		// The folded top level still holds it, under its root.
		expect(keys(list.groups[0].rows)).toEqual(["coordinator"]);
	});

	it("folds today's results apart from what needs a person", () => {
		const list = workViewList(
			facts(
				[
					{ key: "a", projectId: "p-app" },
					{ key: "b", projectId: "p-app" },
				],
				[],
				{ needsYou: ["a"], resultsToday: ["a", "b"] },
			),
		);
		expect(list.resultsToday.key).toBe(RESULTS_TODAY_FOLD_KEY);
		expect(keys(list.resultsToday.rows)).toEqual(["b"]);
		expect(workListOrder(list, open())).toEqual(["a", "b"]);
		expect(workListOrder(list, open([RESULTS_TODAY_FOLD_KEY]))).toEqual([
			"a",
			"b",
		]);
	});

	it("folds each group's ended trees at its bottom, and keeps the rest open", () => {
		const list = workViewList(
			facts(
				[
					{ key: "live", projectId: "p-app" },
					{ key: "done", projectId: "p-app" },
					{ key: "unknown", projectId: "p-app" },
					{ key: "api-done", projectId: "p-api" },
					{ key: "loose-done" },
				],
				[],
				{ ended: ["done", "api-done", "loose-done"] },
			),
		);
		expect(
			list.groups.map((group) => [
				foldOf(group, "ended").key,
				keys(group.rows),
				keys(foldOf(group, "ended").rows),
			]),
		).toEqual([
			// An entry whose state is unknown is not ended: it stays open.
			["ended:project:p-app", ["live", "unknown"], ["done"]],
			// A group of ended agents alone still shows, its rows folded.
			["ended:project:p-api", [], ["api-done"]],
			["ended:no-project", [], ["loose-done"]],
		]);
	});

	it("keeps an ended root open while anything it manages is live, needs a person or has a result today", () => {
		const tree = (overrides: Partial<WorkViewListFacts>) =>
			workViewList(
				facts(
					[
						{ key: "lead", projectId: "p-app" },
						{ key: "worker", projectId: "p-app" },
						{ key: "helper", projectId: "p-app" },
					],
					[edge("worker", "lead"), edge("helper", "worker")],
					overrides,
				),
			).groups[0];
		// The grandchild is still working.
		expect(keys(foldOf(tree({ ended: ["lead", "worker"] }), "ended").rows)).toEqual(
			[],
		);
		// The grandchild ended too: the whole tree folds, its subtree with it.
		const ended = foldOf(
			tree({ ended: ["lead", "worker", "helper"], depth: "all" }),
			"ended",
		);
		expect(drawn({ rows: ended.rows, folds: [] })).toEqual([
			"lead ▾",
			"  worker ▾",
			"    helper",
		]);
		const allEnded = { ended: ["lead", "worker", "helper"] };
		expect(keys(tree({ ...allEnded, needsYou: ["helper"] }).rows)).toEqual([
			"lead",
		]);
		expect(keys(tree({ ...allEnded, resultsToday: ["lead"] }).rows)).toEqual([
			"lead",
		]);
	});

	it("moves through an ended fold only while it is open", () => {
		const list = workViewList(
			facts(
				[
					{ key: "app-live", projectId: "p-app" },
					{ key: "app-done", projectId: "p-app" },
					{ key: "api-live", projectId: "p-api" },
					{ key: "api-done", projectId: "p-api" },
				],
				[],
				{ ended: ["app-done", "api-done"] },
			),
		);
		const appFold = workFoldKey("ended", workGroupKey("project", "p-app"));
		expect(workListFoldKeys(list)).toEqual([
			workFoldKey("idle", workGroupKey("project", "p-app")),
			appFold,
			workFoldKey("idle", workGroupKey("project", "p-api")),
			workFoldKey("ended", workGroupKey("project", "p-api")),
			RESULTS_TODAY_FOLD_KEY,
		]);
		expect(workListOrder(list, open())).toEqual(["app-live", "api-live"]);
		expect(workListOrder(list, open([appFold]))).toEqual([
			"app-live",
			"app-done",
			"api-live",
		]);
	});

	it("lists a cycle once", () => {
		const list = workViewList(
			facts(
				[
					{ key: "x", projectId: "p-app" },
					{ key: "y", projectId: "p-app" },
					{ key: "z", projectId: "p-app" },
				],
				[edge("x", "z"), edge("y", "x"), edge("z", "y")],
				{ depth: "all" },
			),
		);
		expect([...workListOrder(list, open())].sort()).toEqual(["x", "y", "z"]);
	});

	it("lists providers found in plain shell panes as top-level rows in their project", () => {
		const list = workViewList(
			facts([{ key: "agent", projectId: "p-app" }], [], {
				shells: [
					{ key: "pane:space-1:shell", projectId: "p-app", runsProvider: true },
					{ key: "pane:space-2:shell", runsProvider: true },
				],
			}),
		);
		expect(
			list.groups.map((group) => [group.projectId, keys(group.rows)]),
		).toEqual([
			["p-app", ["agent", "pane:space-1:shell"]],
			[undefined, ["pane:space-2:shell"]],
		]);
	});

	it("lists the agents started from a plain shell under its row", () => {
		const shell = { key: "pane:space-1:shell", projectId: "p-app", runsProvider: false };
		const agents = [
			{ key: "lead", projectId: "p-app" },
			{ key: "worker", projectId: "p-api" },
		];
		const relations = buildAgentRelations(
			[...agents.map((agent) => agent.key), shell.key],
			[edge("lead", shell.key), edge("worker", "lead")],
		);
		const top = workViewList(facts(agents, [], { shells: [shell], relations }));
		expect(top.groups.map((group) => [group.projectId, keys(group.rows)])).toEqual([
			["p-app", [shell.key]],
		]);
		expect(drawn(top.groups[0])).toEqual([
			`${shell.key} ▾`,
			"  lead ▾",
			"    worker",
		]);
		const all = workViewList(
			facts(agents, [], { shells: [shell], relations, depth: "all" }),
		);
		expect(placed(workListDrawnRows(all, open()))).toEqual([
			{ key: shell.key, level: 0 },
			{ key: "lead", under: shell.key, level: 1 },
			{ key: "worker", under: "lead", level: 2 },
		]);
	});

	it("folds a shell with no provider as ended once everything it started has", () => {
		const shell = { key: "shell:a", projectId: "p-app", runsProvider: false };
		const agents = [
			{ key: "lead", projectId: "p-app" },
			{ key: "worker", projectId: "p-app" },
		];
		const relations = buildAgentRelations(
			[...agents.map((agent) => agent.key), shell.key],
			[edge("lead", shell.key), edge("worker", "lead")],
		);
		const list = (ended: string[], runsProvider = false) =>
			workViewList(
				facts(agents, [], {
					shells: [{ ...shell, runsProvider }],
					relations,
					ended,
				}),
			).groups[0];
		expect(keys(list(["worker"]).rows)).toEqual([shell.key]);
		expect(keys(list(["lead", "worker"]).rows)).toEqual([]);
		expect(keys(foldOf(list(["lead", "worker"]), "ended").rows)).toEqual([
			shell.key,
		]);
		// A provider running in it is the shell's own state, which has not ended.
		expect(keys(list(["lead", "worker"], true).rows)).toEqual([shell.key]);
	});

	it("lists an agent at the top level when this list does not show its manager", () => {
		const relations = buildAgentRelations(
			["worker", "pane:space-1:closed"],
			[edge("worker", "pane:space-1:closed")],
		);
		const list = workViewList(
			facts([{ key: "worker", projectId: "p-app" }], [], { relations }),
		);
		expect(list.groups.map((group) => keys(group.rows))).toEqual([["worker"]]);
	});
	it("folds each group's idle trees above its ended ones, the most recently come to rest first", () => {
		const list = workViewList(
			facts(
				[
					{ key: "working", projectId: "p-app" },
					{ key: "idle-old", projectId: "p-app" },
					{ key: "idle-recent", projectId: "p-app" },
					{ key: "done", projectId: "p-app" },
					{ key: "api-idle", projectId: "p-api" },
				],
				[],
				{
					idle: [
						{ key: "idle-old", restingSince: 1_000 },
						{ key: "idle-recent", restingSince: 3_000 },
						{ key: "api-idle", restingSince: 2_000 },
					],
					ended: ["done"],
				},
			),
		);
		expect(
			list.groups.map((group) => [
				group.projectName,
				keys(group.rows),
				group.folds.map((fold) => [fold.key, keys(fold.rows)]),
			]),
		).toEqual([
			[
				"app",
				["working"],
				[
					["idle:project:p-app", ["idle-recent", "idle-old"]],
					["ended:project:p-app", ["done"]],
				],
			],
			[
				"api",
				[],
				[
					["idle:project:p-api", ["api-idle"]],
					["ended:project:p-api", []],
				],
			],
		]);
	});

	it("folds a tree as idle only when all of it is idle, dated by its latest rest", () => {
		const tree = (overrides: Partial<WorkViewListFacts>) =>
			workViewList(
				facts(
					[
						{ key: "lead", projectId: "p-app" },
						{ key: "worker", projectId: "p-app" },
						{ key: "solo", projectId: "p-app" },
					],
					[edge("worker", "lead")],
					overrides,
				),
			).groups[0];
		// The worker is still busy: its lead stays open.
		expect(keys(tree({ idle: idle(["lead", 1], ["solo", 2]) }).rows)).toEqual([
			"lead",
		]);
		// The lead's tree came to rest later than the solo agent.
		const quiet = idle(["lead", 1], ["worker", 5], ["solo", 2]);
		expect(keys(foldOf(tree({ idle: quiet }), "idle").rows)).toEqual([
			"lead",
			"solo",
		]);
		const idleTrees = foldOf(tree({ idle: quiet, depth: "all" }), "idle");
		expect(drawn({ rows: idleTrees.rows, folds: [] })).toEqual([
			"lead ▾",
			"  worker",
			"solo",
		]);
		// A worker that needs a person, or has a result today, keeps it open.
		expect(keys(tree({ idle: quiet, needsYou: ["worker"] }).rows)).toEqual([
			"lead",
		]);
		expect(keys(tree({ idle: quiet, resultsToday: ["worker"] }).rows)).toEqual([
			"lead",
		]);
	});

	it("folds a tree that ended as ended even though it is idle too", () => {
		const group = workViewList(
			facts([{ key: "done", projectId: "p-app" }], [], {
				ended: ["done"],
				idle: [{ key: "done", restingSince: 1 }],
			}),
		).groups[0];
		expect(keys(foldOf(group, "ended").rows)).toEqual(["done"]);
		expect(keys(foldOf(group, "idle").rows)).toEqual([]);
	});

	it("folds a shell with no provider as idle with everything it started", () => {
		const shell = { key: "shell:a", projectId: "p-app", runsProvider: false };
		const agents = [{ key: "lead", projectId: "p-app" }];
		const relations = buildAgentRelations(
			["lead", shell.key],
			[edge("lead", shell.key)],
		);
		const group = (idle: WorkViewListFacts["idle"], runsProvider = false) =>
			workViewList(
				facts(agents, [], {
					shells: [{ ...shell, runsProvider }],
					relations,
					idle,
				}),
			).groups[0];
		expect(keys(group([]).rows)).toEqual([shell.key]);
		expect(keys(foldOf(group([{ key: "lead", restingSince: 1 }]), "idle").rows)).toEqual([
			shell.key,
		]);
		// A provider running in it has a state of its own, which is not idle.
		expect(keys(group([{ key: "lead", restingSince: 1 }], true).rows)).toEqual([
			shell.key,
		]);
	});

	it("moves through an idle fold only while it is open", () => {
		const list = workViewList(
			facts(
				[
					{ key: "live", projectId: "p-app" },
					{ key: "quiet", projectId: "p-app" },
					{ key: "done", projectId: "p-app" },
				],
				[],
				{ idle: [{ key: "quiet", restingSince: 1 }], ended: ["done"] },
			),
		);
		const idleFold = workFoldKey("idle", workGroupKey("project", "p-app"));
		const endedFold = workFoldKey("ended", workGroupKey("project", "p-app"));
		expect(workListOrder(list, open())).toEqual(["live"]);
		expect(workListOrder(list, open([endedFold, idleFold]))).toEqual([
			"live",
			"quiet",
			"done",
		]);
	});
});

describe("a managing row", () => {
	// lead manages three workers; which of them works, rests or ended varies.
	const team = (overrides: Partial<WorkViewListFacts> = {}) =>
		workViewList(
			facts(
				["lead", "w1", "w2", "w3"].map((key) => ({ key, projectId: "p-app" })),
				[edge("w1", "lead"), edge("w2", "lead"), edge("w3", "lead")],
				overrides,
			),
		);
	// Every worker rested for over an hour or ended; the lead itself works.
	const allRested = { idle: idle(["w1", 1], ["w2", 2]), ended: ["w3"] };

	it("opens by default while anything it manages works, waits, needs a person or has a result today", () => {
		// w1 works (it has not rested for an hour): the lead opens, its rested
		// and ended workers folded under it by the shared rule.
		expect(drawn(team({ idle: idle(["w2", 2]), ended: ["w3"] }).groups[0])).toEqual([
			"lead ▾",
			"  w1",
			"  [idle · 1]",
			"  [ended · 1]",
		]);
		// Once every one rested or ended, it stays closed.
		expect(drawn(team(allRested).groups[0])).toEqual(["lead ▸"]);
		// A worker a person is needed for, or with a result today, is news.
		expect(drawn(team({ ...allRested, needsYou: ["w1"] }).groups[0])).toEqual([
			"lead ▾",
			"  w1",
			"  [idle · 1]",
			"  [ended · 1]",
		]);
		expect(
			drawn(team({ ...allRested, resultsToday: ["w3"] }).groups[0]),
		).toEqual(["lead ▾", "  w3", "  [idle · 2]"]);
	});

	it("opens or closes as the person left it, whatever its default", () => {
		const working = team({ idle: idle(["w2", 2]), ended: ["w3"] }).groups[0];
		expect(drawn(working, { lead: false })).toEqual(["lead ▸"]);
		expect(drawn(team(allRested).groups[0], { lead: true })).toEqual([
			"lead ▾",
			"  [idle · 2]",
			"  [ended · 1]",
		]);
	});

	it("keeps a disclosure of its own on a manager it manages, opening by its own team", () => {
		const group = workViewList(
			facts(
				["lead", "sub", "leaf", "sub2", "leaf2"].map((key) => ({
					key,
					projectId: "p-app",
				})),
				[
					edge("sub", "lead"),
					edge("leaf", "sub"),
					edge("sub2", "lead"),
					edge("leaf2", "sub2"),
				],
				{ ended: ["leaf2"] },
			),
		).groups[0];
		expect(drawn(group)).toEqual(["lead ▾", "  sub ▾", "    leaf", "  sub2 ▸"]);
		expect(drawn(group, { sub: false, sub2: true })).toEqual([
			"lead ▾",
			"  sub ▸",
			"  sub2 ▾",
			"    [ended · 1]",
		]);
		// Closing the lead hides every row below it, open or not.
		expect(drawn(group, { lead: false, sub2: true })).toEqual(["lead ▸"]);
	});

	it("opens every one under Expand all, with nothing folded under it, until the person closes it", () => {
		const group = team({ ...allRested, depth: "all" }).groups[0];
		expect(drawn(group)).toEqual(["lead ▾", "  w1", "  w2", "  w3"]);
		expect(drawn(group, { lead: false })).toEqual(["lead ▸"]);
	});

	it("draws and moves through what it manages only while it is open, and its folds only while they are open", () => {
		const list = team(allRested);
		const idleFold = workFoldKey("idle", workManagedKey("lead"));
		expect(workListOrder(list, open())).toEqual(["lead"]);
		expect(workListOrder(list, open([], { lead: true }))).toEqual(["lead"]);
		expect(workListOrder(list, open([idleFold], { lead: true }))).toEqual([
			"lead",
			"w2",
			"w1",
		]);
		// An open fold under a closed row stays out of view.
		expect(workListOrder(list, open([idleFold]))).toEqual(["lead"]);
	});

	it("anchors a fold beyond the indent cap to its manager, as a capped row's path is", () => {
		// a › b › c › d: c stands at the last indented level, so what it manages
		// (d, e) stands at c's level, under b.
		const group = workViewList(
			facts(
				["a", "b", "c", "d", "e", "f"].map((key) => ({ key, projectId: "p-app" })),
				[
					edge("b", "a"),
					edge("c", "b"),
					edge("f", "b"),
					edge("d", "c"),
					edge("e", "c"),
				],
				{ idle: idle(["d", 1], ["f", 2]) },
			),
		).groups[0];
		expect(drawn(group)).toEqual([
			"a ▾",
			"  b ▾",
			"    c ▾",
			"    e",
			"    [idle · 1]",
			"    [idle · 1]",
		]);
		const b = group.rows[0].managed?.rows[0];
		const c = b?.managed?.rows[0];
		// c's fold stands at c's level: it names c below b.
		expect(c?.managed?.folds.map((fold) => [fold.key, fold.anchor])).toEqual([
			[workFoldKey("idle", workManagedKey("c")), { manager: "c", under: "b" }],
			[workFoldKey("ended", workManagedKey("c")), { manager: "c", under: "b" }],
		]);
		// b's fold stands a level in from b, as its rows do: no anchor.
		expect(b?.managed?.folds.map((fold) => fold.anchor)).toEqual([
			undefined,
			undefined,
		]);
	});

	it("counts the rows a fold shows: its trees, and what an open lead among them shows", () => {
		// One tree of three ended agents.
		const tree = (depth: "top" | "all") =>
			foldOf(
				workViewList(
					facts(
						["lead", "worker", "helper"].map((key) => ({ key, projectId: "p-app" })),
						[edge("worker", "lead"), edge("helper", "worker")],
						{ ended: ["lead", "worker", "helper"], depth },
					),
				).groups[0],
				"ended",
			);
		expect(workFoldRowCount(tree("top"), {})).toBe(1);
		// The lead's own Ended fold holds the worker's tree, folded.
		expect(workFoldRowCount(tree("top"), { lead: true })).toBe(1);
		expect(workFoldRowCount(tree("all"), {})).toBe(3);
		expect(workFoldRowCount(tree("all"), { worker: false })).toBe(2);
	});

	it("lists every fold and managing row, wherever it stands", () => {
		const list = workViewList(
			facts(
				["lead", "worker", "done-lead", "done-worker"].map((key) => ({
					key,
					projectId: "p-app",
				})),
				[edge("worker", "lead"), edge("done-worker", "done-lead")],
				{ ended: ["done-lead", "done-worker"] },
			),
		);
		const group = workGroupKey("project", "p-app");
		expect(workListFoldKeys(list)).toEqual([
			workFoldKey("idle", group),
			workFoldKey("ended", group),
			workFoldKey("idle", workManagedKey("lead")),
			workFoldKey("ended", workManagedKey("lead")),
			workFoldKey("idle", workManagedKey("done-lead")),
			workFoldKey("ended", workManagedKey("done-lead")),
			RESULTS_TODAY_FOLD_KEY,
		]);
		// done-lead stands in its group's Ended fold, closed by default.
		expect([...workListManagers(list).keys()]).toEqual(["lead", "done-lead"]);
		expect(
			drawn({ rows: foldOf(list.groups[0], "ended").rows, folds: [] }),
		).toEqual(["done-lead ▸"]);
	});

	it("hides ended trees nobody can resume from Ended folds while keeping trees with any resumable agent", () => {
		const list = workViewList(
			facts(
				[
					{ key: "live", projectId: "p-app" },
					{ key: "resumable", projectId: "p-app" },
					{ key: "dead-leaf", projectId: "p-app" },
					{ key: "dead-lead", projectId: "p-app" },
					{ key: "resumable-child", projectId: "p-app" },
					{ key: "only-dead", projectId: "p-api" },
				],
				[
					edge("dead-leaf", "live"),
					edge("resumable-child", "dead-lead"),
				],
				{
					ended: [
						"resumable",
						"dead-leaf",
						"dead-lead",
						"resumable-child",
						"only-dead",
					],
					unresumable: ["dead-leaf", "dead-lead", "only-dead"],
				},
			),
		);
		// The project group whose only tree is unresumable ended is omitted.
		expect(list.groups.map((group) => group.projectName)).toEqual(["app"]);
		const app = list.groups[0];
		// Live manager whose only child was an unresumable ended leaf drops its empty disclosure.
		expect(app.rows).toEqual([{ key: "live", level: 0 }]);
		// Resumable ended root and dead-lead with a resumable descendant both remain under Ended.
		expect(keys(foldOf(app, "ended").rows)).toEqual(["resumable", "dead-lead"]);
	});
});
