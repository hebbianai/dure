import { describe, expect, it, vi } from "vitest";
import {
	parseWorkViewState,
	serializeWorkViewState,
	WORK_VIEW_DEFAULT,
	withFoldOpen,
	withManagerRowOpen,
	withoutColumn,
	withPinMoved,
	workColumnActions,
	workDetailColumns,
} from "@/lib/work/workViewState";
import { RESULTS_TODAY_FOLD_KEY } from "@/lib/work/workViewList";
import { createWorkViewStore } from "@/lib/work/workViewStore";

describe("workViewState", () => {
	it("round-trips what the main window keeps", () => {
		const state = {
			selected: "agent-1",
			depth: "all" as const,
			grouping: "none" as const,
			openFolds: ["results-today", "ended:project:p-app"],
			managerRowsOpen: { "lead-app": false, "shell:space-1:pane": true },
			managedOpen: false,
			pinned: ["lead-app", "lead-api"],
		};
		expect(parseWorkViewState(serializeWorkViewState(state))).toEqual(state);
	});

	it("reads absent, corrupt or foreign state as the defaults", () => {
		expect(parseWorkViewState(null)).toEqual(WORK_VIEW_DEFAULT);
		expect(parseWorkViewState("{not json")).toEqual(WORK_VIEW_DEFAULT);
		expect(
			parseWorkViewState(JSON.stringify({ state: { depth: "all" }, version: 99 })),
		).toEqual(WORK_VIEW_DEFAULT);
		expect(WORK_VIEW_DEFAULT).toEqual({
			selected: null,
			depth: "top",
			grouping: "project",
			openFolds: [],
			managerRowsOpen: {},
			managedOpen: true,
			pinned: [],
		});
	});

	it("reads the open results of a state saved before folds were keyed", () => {
		const saved = (resultsOpen: boolean) =>
			parseWorkViewState(
				JSON.stringify({
					state: { selected: null, depth: "top", grouping: "project", resultsOpen },
					version: 1,
				}),
			).openFolds;
		expect(saved(true)).toEqual([RESULTS_TODAY_FOLD_KEY]);
		expect(saved(false)).toEqual([]);
	});

	it("reads a state saved before pins and the managed fold existed with none pinned and the fold open", () => {
		expect(
			parseWorkViewState(
				JSON.stringify({
					state: { selected: "agent-1", depth: "all", grouping: "project", resultsOpen: false },
					version: 1,
				}),
			),
		).toEqual({ ...WORK_VIEW_DEFAULT, selected: "agent-1", depth: "all" });
	});

	it("normalizes each field on its own", () => {
		expect(
			parseWorkViewState(
				JSON.stringify({
					state: {
						selected: "",
						depth: "deep",
						grouping: "none",
						openFolds: "results-today",
						managerRowsOpen: { lead: true, "": true, worker: "yes", other: false },
						managedOpen: "no",
						pinned: ["a", "", 7, "a", "b"],
					},
					version: 1,
				}),
			),
		).toEqual({
			...WORK_VIEW_DEFAULT,
			grouping: "none",
			managerRowsOpen: { lead: true, other: false },
			pinned: ["a", "b"],
		});
		expect(
			parseWorkViewState(
				JSON.stringify({ state: { managerRowsOpen: ["lead"] }, version: 1 }),
			).managerRowsOpen,
		).toEqual({});
	});

	it("saves only when something it keeps changed", () => {
		const save = vi.fn();
		const store = createWorkViewStore(WORK_VIEW_DEFAULT, save);
		store.getState().select("agent-1");
		store.getState().select("agent-1");
		store.getState().setDepth("all");
		store.getState().setManagedOpen(false);
		store.getState().setManagedOpen(false);
		expect(save).toHaveBeenCalledTimes(3);
		expect(save).toHaveBeenLastCalledWith({
			...WORK_VIEW_DEFAULT,
			selected: "agent-1",
			depth: "all",
			managedOpen: false,
		});
	});

	it("pins, moves and closes pinned columns and saves each change", () => {
		const save = vi.fn();
		const store = createWorkViewStore(WORK_VIEW_DEFAULT, save);
		const { pin, closeColumn, movePin } = store.getState();
		pin("lead-app");
		pin("lead-api");
		pin("lead-app");
		expect(store.getState().pinned).toEqual(["lead-app", "lead-api"]);
		movePin("lead-api", -1);
		expect(store.getState().pinned).toEqual(["lead-api", "lead-app"]);
		// Either end, or an agent that is not pinned, leaves the order alone.
		movePin("lead-api", -1);
		movePin("lead-app", 1);
		movePin("other", 1);
		closeColumn("other");
		expect(store.getState().pinned).toEqual(["lead-api", "lead-app"]);
		closeColumn("lead-api");
		expect(store.getState().pinned).toEqual(["lead-app"]);
		expect(save).toHaveBeenCalledTimes(4);
		expect(save).toHaveBeenLastCalledWith({
			...WORK_VIEW_DEFAULT,
			pinned: ["lead-app"],
		});
	});

	it("keeps a pinned agent that was removed until its column is closed", () => {
		const store = createWorkViewStore(
			parseWorkViewState(
				serializeWorkViewState({ ...WORK_VIEW_DEFAULT, pinned: ["gone"] }),
			),
		);
		expect(workDetailColumns(store.getState())).toEqual([
			{ key: "gone", kind: "agent", pinned: true, selected: false },
		]);
	});
});

describe("withFoldOpen", () => {
	const listFolds = ["ended:project:a", "ended:project:b", RESULTS_TODAY_FOLD_KEY];
	it("opens and closes a fold", () => {
		const opened = withFoldOpen([], "ended:project:a", true, listFolds);
		expect(opened).toEqual(["ended:project:a"]);
		expect(withFoldOpen(opened, "ended:project:a", false, listFolds)).toEqual([]);
		// Unchanged state keeps its identity, so nothing is saved.
		expect(withFoldOpen(opened, "ended:project:a", true, listFolds)).toBe(opened);
	});

	it("forgets a saved fold that matches none the list has now", () => {
		expect(
			withFoldOpen(
				["ended:project:gone", RESULTS_TODAY_FOLD_KEY],
				"ended:project:b",
				true,
				listFolds,
			),
		).toEqual([RESULTS_TODAY_FOLD_KEY, "ended:project:b"]);
	});

	it("saves a fold toggled through the store", () => {
		const save = vi.fn();
		const store = createWorkViewStore(WORK_VIEW_DEFAULT, save);
		store.getState().setFoldOpen(RESULTS_TODAY_FOLD_KEY, true, listFolds);
		expect(save).toHaveBeenLastCalledWith({
			...WORK_VIEW_DEFAULT,
			openFolds: [RESULTS_TODAY_FOLD_KEY],
		});
	});
});

describe("withManagerRowOpen", () => {
	const listManagers = new Set(["lead", "sub-lead"]);
	it("keeps the person's choice for each manager's row, open or closed", () => {
		const closed = withManagerRowOpen({}, "lead", false, listManagers);
		expect(closed).toEqual({ lead: false });
		expect(withManagerRowOpen(closed, "sub-lead", true, listManagers)).toEqual({
			lead: false,
			"sub-lead": true,
		});
	});

	it("forgets a choice for a row that no longer manages agents", () => {
		expect(
			withManagerRowOpen({ gone: true, lead: false }, "sub-lead", true, listManagers),
		).toEqual({ lead: false, "sub-lead": true });
	});

	it("saves a choice made through the store, and a chosen depth clears them all", () => {
		const save = vi.fn();
		const store = createWorkViewStore(WORK_VIEW_DEFAULT, save);
		store.getState().setManagerRowOpen("lead", false, listManagers);
		expect(save).toHaveBeenLastCalledWith({
			...WORK_VIEW_DEFAULT,
			managerRowsOpen: { lead: false },
		});
		store.getState().setDepth("all");
		expect(store.getState().managerRowsOpen).toEqual({});
		store.getState().setManagerRowOpen("lead", false, listManagers);
		// Choosing the depth already chosen changes nothing.
		save.mockClear();
		store.getState().setDepth("all");
		expect(store.getState().managerRowsOpen).toEqual({ lead: false });
		expect(save).not.toHaveBeenCalled();
	});
});

describe("workDetailColumns", () => {
	it("puts the pinned agents first in their order, then the selection", () => {
		expect(
			workDetailColumns({ pinned: ["lead-app", "lead-api"], selected: "worker" }),
		).toEqual([
			{ key: "lead-app", kind: "agent", pinned: true, selected: false },
			{ key: "lead-api", kind: "agent", pinned: true, selected: false },
			{ key: "worker", kind: "agent", pinned: false, selected: true },
		]);
	});

	it("marks a pinned selection instead of adding a second column", () => {
		expect(
			workDetailColumns({ pinned: ["lead-app", "lead-api"], selected: "lead-api" }),
		).toEqual([
			{ key: "lead-app", kind: "agent", pinned: true, selected: false },
			{ key: "lead-api", kind: "agent", pinned: true, selected: true },
		]);
		expect(workDetailColumns({ pinned: [], selected: null })).toEqual([]);
	});

	it("keeps a selection's column in place when it is pinned", () => {
		const before = workDetailColumns({ pinned: ["lead-app"], selected: "worker" });
		const after = workDetailColumns({
			pinned: ["lead-app", "worker"],
			selected: "worker",
		});
		expect(after.map((column) => column.key)).toEqual(
			before.map((column) => column.key),
		);
		expect(withPinMoved(["a", "b", "c"], "c", -1)).toEqual(["a", "c", "b"]);
	});

	it("tells a plain shell's column from an Agent's", () => {
		expect(
			workDetailColumns({ pinned: [], selected: "shell:ws-1:session-1" }),
		).toEqual([
			{ key: "shell:ws-1:session-1", kind: "shell", pinned: false, selected: true },
		]);
	});
});

describe("withoutColumn", () => {
	it("clears the selection when its column closes", () => {
		const pinned = ["lead-app"];
		const closed = withoutColumn({ selected: "worker", pinned }, "worker");
		expect(closed).toEqual({ selected: null, pinned: ["lead-app"] });
		// The pins did not change, so they keep their identity.
		expect(closed.pinned).toBe(pinned);
	});

	it("unpins a pinned column and keeps the selection", () => {
		expect(
			withoutColumn(
				{ selected: "worker", pinned: ["lead-app", "lead-api"] },
				"lead-app",
			),
		).toEqual({ selected: "worker", pinned: ["lead-api"] });
	});

	it("unpins and deselects a pinned column that is also selected, so it is gone", () => {
		const state = withoutColumn(
			{ selected: "lead-api", pinned: ["lead-app", "lead-api"] },
			"lead-api",
		);
		expect(state).toEqual({ selected: null, pinned: ["lead-app"] });
		expect(workDetailColumns(state).map((column) => column.key)).toEqual([
			"lead-app",
		]);
	});

	it("closes the last column down to none", () => {
		const state = withoutColumn({ selected: "worker", pinned: [] }, "worker");
		expect(workDetailColumns(state)).toEqual([]);
	});

	it("closes through the store and saves the change", () => {
		const save = vi.fn();
		const store = createWorkViewStore(
			{ ...WORK_VIEW_DEFAULT, selected: "lead-api", pinned: ["lead-app", "lead-api"] },
			save,
		);
		store.getState().closeColumn("lead-api");
		expect(save).toHaveBeenLastCalledWith({
			...WORK_VIEW_DEFAULT,
			selected: null,
			pinned: ["lead-app"],
		});
		// A column that is not there changes nothing, so nothing is saved.
		store.getState().closeColumn("other");
		expect(save).toHaveBeenCalledTimes(1);
	});
});

describe("workColumnActions", () => {
	const kinds = (actions: ReturnType<typeof workColumnActions>) =>
		actions.map(({ kind, disabled }) => (disabled ? `${kind} (off)` : kind));

	it("lets the selection's column be pinned or closed", () => {
		expect(
			kinds(workColumnActions({ key: "worker", kind: "agent", pinned: false }, [])),
		).toEqual(["pin", "close"]);
	});

	it("only closes a plain shell's column, which cannot be pinned", () => {
		expect(
			kinds(
				workColumnActions({ key: "shell:ws:s", kind: "shell", pinned: false }, []),
			),
		).toEqual(["close"]);
	});

	it("moves a pinned column among the others and closes it by unpinning", () => {
		const pinned = ["a", "b", "c"];
		const of = (key: string) =>
			kinds(workColumnActions({ key, kind: "agent", pinned: true }, pinned));
		expect(of("a")).toEqual(["moveLeft (off)", "moveRight", "unpin"]);
		expect(of("b")).toEqual(["moveLeft", "moveRight", "unpin"]);
		expect(of("c")).toEqual(["moveLeft", "moveRight (off)", "unpin"]);
	});

	it("offers no moves to the only pinned column", () => {
		expect(
			kinds(workColumnActions({ key: "a", kind: "agent", pinned: true }, ["a"])),
		).toEqual(["unpin"]);
	});
});
