// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { agentPinOrder } from "@/lib/agents/agentPin";
import { t } from "@/lib/i18n";
import { RESTING_SHOWN } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { changeRow, noChoices, organizeWorkRows } from "@/lib/work/workSections";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const listed = vi.hoisted(() => ({
	rows: [] as WorkRow[],
	hints: {} as Record<string, string>,
	useStorePins: false,
}));
vi.mock("@/components/work/useWorkConversations", () => ({
	useWorkConversations: () => {
		const choices = useWorkListChoices();
		const pins = useStore((state) => state.pinnedPanes);
		const rows = listed.useStorePins
			? (() => {
					const order = agentPinOrder(pins);
					return listed.rows.map((row) => {
						if (!row.agent) return row;
						const pinned = order(row.agent.app);
						const { pinned: _old, ...restAgent } = row.agent;
						return {
							...row,
							agent: pinned === undefined ? restAgent : { ...restAgent, pinned },
						};
					});
				})()
			: listed.rows;
		const list = { rows, every: rows };
		const projectOf = (row: WorkRow) => {
			const id = row.agent?.app.projectId;
			if (!id) return undefined;
			const hint = listed.hints[id];
			const name = id.split(":")[0];
			return { id, name, ...(hint ? { hint } : {}) };
		};
		return { ...list, ...organizeWorkRows(list, choices, projectOf), choices, projectOf, selected: undefined };
	},
	useRowName: (row: WorkRow | undefined) => row?.agent?.id ?? row?.key ?? "",
	workRowKeyOf: (agent: { id: string }) => `local\n${agent.id}`,
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";

afterEach(() => {
	cleanup();
	listed.hints = {};
	listed.useStorePins = false;
	useStore.setState({ pinnedPanes: {}, shortcutOverrides: {} });
	useWorkListChoices.setState(noChoices);
	useWorkConversationStore.setState({ all: false, dragged: null });
	vi.useRealTimers();
});

/** One of the app's agents in `project`, under `manager`. */
function agent(id: string, project: string, manager?: string): WorkRow {
	return {
		key: `local\n${id}`,
		waits: false,
		agent: {
			id,
			profile: "local",
			managed: manager !== undefined,
			...(manager ? { lead: `local\n${manager}` } : {}),
			leads: false,
			needsPerson: false,
			session: "live",
			app: agentFixture({ id, projectId: project }),
		},
	};
}

/** Each group as it shows: its heading, then its rows, one under its lead marked ">". */
function groups() {
	return [...document.querySelectorAll<HTMLElement>('[data-slot="work-group"]')].map((group) => [
		group.querySelector("h3")?.textContent ?? null,
		...within(group)
			.queryAllByRole("listitem")
			.map((item) => `${item.querySelector("[data-under]") ? ">" : ""}${item.textContent}`),
	]);
}

const heading = (name: string) => screen.getByRole("button", { name: new RegExp(`^${name}`) });

describe("the Work list in groups (#2651)", () => {
	it("stands under a heading for each project, each lead with its workers under it", () => {
		listed.rows = [agent("fix", "web", "lead"), agent("crawler", "data"), agent("lead", "web")];
		render(<WorkConversationList />);
		expect(groups()).toEqual([
			["data", "crawler"],
			["web", "lead", ">fix"],
		]);
	});

	it("is a plain list with one project and no section of the person's", () => {
		listed.rows = [agent("fix", "web"), agent("lead", "web")];
		render(<WorkConversationList />);
		expect(groups()).toEqual([[null, "fix", "lead"]]);
	});

	it("folds a group on a click on its heading, says how many it holds, and keeps it folded", () => {
		listed.rows = [agent("a", "web"), agent("b", "web"), agent("c", "data")];
		render(<WorkConversationList />);
		expect(heading("web").getAttribute("aria-expanded")).toBe("true");
		fireEvent.click(heading("web"));
		expect(groups()).toEqual([["data", "c"], ["web2"]]);
		expect(heading("web").getAttribute("aria-expanded")).toBe("false");
		expect(useWorkListChoices.getState().folded).toEqual({ "project:web": "1" });
		fireEvent.click(heading("web"));
		expect(groups()).toEqual([
			["data", "c"],
			["web", "a", "b"],
		]);
	});

	it("gives a section of the person's the same heading, before the projects", () => {
		listed.rows = [agent("a", "web"), agent("b", "web")];
		useWorkListChoices.setState(changeRow(noChoices, listed.rows[1], { operation: "move", section: "Release" }));
		render(<WorkConversationList />);
		expect(groups()).toEqual([
			["Release", "b"],
			["web", "a"],
		]);
		expect(heading("Release").className).toBe(heading("web").className);
	});

	it("puts the pinned rows first under their own heading, where the heading is their pin (#2651)", () => {
		/** The row with its agent pinned at that place among the pinned ones. */
		const pinnedAt = (row: WorkRow, at: number): WorkRow => (row.agent ? { ...row, agent: { ...row.agent, pinned: at } } : row);
		const pinMarks = () =>
			[...document.querySelectorAll(`[aria-label="${t("spaces.pane.pinned")}"]`)].map(
				(mark) => mark.closest("li")?.textContent,
			);
		const waits = { ...pinnedAt(agent("waits", "web"), 2), waits: true };
		// In the order they were pinned, whatever their projects.
		listed.rows = [agent("a", "web"), pinnedAt(agent("b", "data"), 1), pinnedAt(agent("c", "web"), 0), waits];
		const list = render(<WorkConversationList />);
		expect(groups()).toEqual([
			[t("spaces.pane.pinned"), "c", "b"],
			["web", "a"],
		]);
		// One that waits stays on top, and says by its mark that it is pinned.
		expect(pinMarks()).toEqual(["waits"]);
		list.unmount();
		// No pin, no such group.
		listed.rows = [agent("a", "web"), agent("b", "data")];
		render(<WorkConversationList />);
		expect(groups()).toEqual([
			["data", "b"],
			["web", "a"],
		]);
		expect(pinMarks()).toEqual([]);
	});

	it("shows a long group's first rows until Show all", () => {
		listed.rows = [
			...Array.from({ length: RESTING_SHOWN + 2 }, (_, at) => agent(`w${at}`, "web")),
			agent("d", "data"),
		];
		render(<WorkConversationList />);
		const more = screen.getByRole("button", { name: t("work.conversations.showAll", { count: RESTING_SHOWN + 2 }) });
		expect(groups()[1]).toHaveLength(1 + RESTING_SHOWN);
		fireEvent.click(more);
		expect(groups()[1]).toHaveLength(1 + RESTING_SHOWN + 2);
	});

	it("names the conversations of no known project Other", () => {
		listed.rows = [agent("a", "web"), { key: "far", waits: false }];
		render(<WorkConversationList />);
		expect(groups().map(([name]) => name)).toEqual(["web", t("work.row.other")]);
	});

	it("renders a project hint beside its heading when two projects share a name (#2174)", () => {
		listed.hints = { "dure:local": "dev/dure", "dure:ssh": "build-box" };
		listed.rows = [agent("a", "dure:local"), agent("b", "dure:ssh"), agent("c", "solo")];
		render(<WorkConversationList />);
		expect(groups()).toEqual([
			["dure · build-box", "b"],
			["dure · dev/dure", "a"],
			["solo", "c"],
		]);
		expect(heading("dure · build-box").getAttribute("title")).toBe("dure · build-box");
		expect(heading("solo").getAttribute("title")).toBe("solo");
	});
});

describe("a row of the list dragged onto a group (#2651)", () => {
	const group = (name: string) => heading(name).closest<HTMLElement>('[data-slot="work-group"]') as HTMLElement;
	const rowButton = (id: string) =>
		screen
			.getAllByRole("listitem")
			.find((item) => item.textContent === id)
			?.querySelector("button") as HTMLButtonElement;

	/** What a drag holds: nothing yet, or files. */
	function holding(files = false) {
		const data = new Map<string, string>(files ? [["Files", ""]] : []);
		return {
			effectAllowed: "uninitialized",
			dropEffect: "none",
			get types() {
				return [...data.keys()];
			},
			setData: (type: string, value: string) => void data.set(type, value),
			getData: (type: string) => data.get(type) ?? "",
		};
	}

	/** A drag event on `target`; says whether it was taken. */
	async function drag(type: "dragstart" | "dragover" | "dragleave" | "drop", target: Element, dataTransfer: unknown) {
		const event = new MouseEvent(type, { bubbles: true, cancelable: true });
		Object.defineProperty(event, "dataTransfer", { value: dataTransfer });
		await act(async () => void fireEvent(target, event));
		return event.defaultPrevented;
	}

	/** Starts the drag of the row `id` on its own button, as the person does. */
	async function dragRow(id: string) {
		const held = holding();
		await drag("dragstart", rowButton(id), held);
		return held;
	}

	const marked = () =>
		[...document.querySelectorAll<HTMLElement>('[data-slot="work-group"][data-drop]')].map(
			(each) => each.querySelector("h3")?.textContent,
		);

	function withRelease() {
		listed.rows = [agent("a", "web"), agent("b", "web"), agent("c", "data")];
		useWorkListChoices.setState(changeRow(noChoices, listed.rows[1], { operation: "move", section: "Release" }));
		render(<WorkConversationList />);
	}

	it("joins a section on a drop on its group, whose heading is marked while it hovers", async () => {
		withRelease();
		const held = await dragRow("a");
		expect(marked()).toEqual([]);
		expect(await drag("dragover", group("Release"), held)).toBe(true);
		expect(held.dropEffect).toBe("move");
		expect(marked()).toEqual(["Release"]);
		expect(heading("Release").className).toContain("bg-glass-tint-hover");
		expect(await drag("drop", group("Release"), held)).toBe(true);
		expect(marked()).toEqual([]);
		expect(groups()).toEqual([
			["Release", "a", "b"],
			["data", "c"],
		]);
	});

	it("leaves its section on a drop on its own project's group, and nowhere else", async () => {
		withRelease();
		const held = await dragRow("b");
		// Another project's group takes nothing: a row's project is no choice.
		expect(await drag("dragover", group("data"), held)).toBe(false);
		expect(await drag("drop", group("data"), held)).toBe(false);
		expect(marked()).toEqual([]);
		expect(groups()[0]).toEqual(["Release", "b"]);
		expect(await drag("dragover", group("web"), held)).toBe(true);
		expect(marked()).toEqual(["web"]);
		await drag("drop", group("web"), held);
		expect(groups()).toEqual([
			["data", "c"],
			["web", "a", "b"],
		]);
	});

	it("takes nothing where a drop would change nothing, and nothing else that is dragged", async () => {
		withRelease();
		// In its section already; in its project's group with no section.
		expect(await drag("dragover", group("Release"), await dragRow("b"))).toBe(false);
		expect(await drag("dragover", group("web"), await dragRow("a"))).toBe(false);
		act(() => useWorkConversationStore.getState().drag(null));
		expect(await drag("dragover", group("Release"), holding(true))).toBe(false);
		expect(marked()).toEqual([]);
	});

	it("takes the mark away when the drag leaves the group or ends", async () => {
		withRelease();
		const held = await dragRow("a");
		await drag("dragover", group("Release"), held);
		await drag("dragleave", group("Release"), held);
		expect(marked()).toEqual([]);
		await drag("dragover", group("Release"), held);
		expect(marked()).toEqual(["Release"]);
		act(() => useWorkConversationStore.getState().drag(null));
		expect(marked()).toEqual([]);
		expect(groups()[0]).toEqual(["Release", "b"]);
	});
});

describe("reordering and pinning in the Pinned group (#5685)", () => {
	const group = (name: string) =>
		heading(name).closest<HTMLElement>('[data-slot="work-group"]') as HTMLElement;
	const rowItem = (id: string) =>
		screen.getAllByRole("listitem").find((item) => item.textContent === id) as HTMLElement;
	const rowButton = (id: string) => rowItem(id).querySelector("button") as HTMLButtonElement;

	function holding(files = false) {
		const data = new Map<string, string>(files ? [["Files", ""]] : []);
		return {
			effectAllowed: "uninitialized",
			dropEffect: "none",
			get types() {
				return [...data.keys()];
			},
			setData: (type: string, value: string) => void data.set(type, value),
			getData: (type: string) => data.get(type) ?? "",
		};
	}

	async function drag(
		type: "dragstart" | "dragenter" | "dragover" | "dragleave" | "drop" | "dragend",
		target: Element,
		dataTransfer: unknown,
		coords: { clientX?: number; clientY?: number; relatedTarget?: EventTarget | null } = {},
	) {
		const event = new MouseEvent(type, {
			bubbles: true,
			cancelable: true,
			clientX: coords.clientX ?? 50,
			clientY: coords.clientY ?? 0,
			relatedTarget: coords.relatedTarget ?? null,
		});
		Object.defineProperty(event, "dataTransfer", { value: dataTransfer });
		await act(async () => void fireEvent(target, event));
		return event.defaultPrevented;
	}

	function measurePinnedRows(top = 100, rowHeight = 40) {
		const pinnedEl = group(t("spaces.pane.pinned"));
		const items = [...pinnedEl.querySelectorAll<HTMLElement>("li[data-work-row-key]")];
		items.forEach((item, index) => {
			const rowTop = top + index * rowHeight;
			item.getBoundingClientRect = () =>
				({
					left: 0,
					right: 240,
					top: rowTop,
					bottom: rowTop + rowHeight,
					width: 240,
					height: rowHeight,
					x: 0,
					y: rowTop,
					toJSON: () => ({}),
				}) as DOMRect;
		});
		const totalBottom = top + items.length * rowHeight;
		pinnedEl.getBoundingClientRect = () =>
			({
				left: 0,
				right: 240,
				top: top - 28,
				bottom: totalBottom,
				width: 240,
				height: totalBottom - (top - 28),
				x: 0,
				y: top - 28,
				toJSON: () => ({}),
			}) as DOMRect;
		return pinnedEl;
	}

	function setupPinnedList() {
		listed.useStorePins = true;
		listed.rows = [
			agent("a", "web"),
			agent("b", "web"),
			agent("c", "data"),
			agent("plain", "web"),
			{ key: "unlisted", waits: false },
		];
		const { setAgentPinned } = useStore.getState();
		setAgentPinned("local", "a", true);
		setAgentPinned("local", "b", true);
		setAgentPinned("local", "c", true);
		render(<WorkConversationList />);
	}

	it("shows a drop line while dragging a pinned row and reorders it on drop", async () => {
		setupPinnedList();
		const pinnedEl = measurePinnedRows(100, 40);
		expect(groups()[0]).toEqual([t("spaces.pane.pinned"), "a", "b", "c"]);

		const held = holding();
		await drag("dragstart", rowButton("c"), held);
		expect(rowItem("c").getAttribute("data-dragging")).toBe("true");

		// Self-adjacent slot (just above C) is a no-op with no line.
		expect(await drag("dragover", pinnedEl, held, { clientY: 165 })).toBe(false);
		expect(document.querySelector('[data-slot="work-pin-drop-line"]')).toBeNull();

		// Drag over top half of A (clientY = 110): line appears before A.
		expect(await drag("dragenter", pinnedEl, held, { clientY: 110 })).toBe(true);
		expect(held.dropEffect).toBe("move");
		const line = document.querySelector<HTMLElement>('[data-slot="work-pin-drop-line"]');
		expect(line?.dataset.dropPosition).toBe("before");
		expect(line?.closest("li")?.dataset.workRowKey).toBe("local\na");
		// Reordering within Pinned does not highlight the Pinned heading.
		expect(pinnedEl.hasAttribute("data-drop")).toBe(false);

		// Drop at top -> C moves before A, line clears.
		expect(await drag("drop", pinnedEl, held, { clientY: 110 })).toBe(true);
		await drag("dragend", rowButton("c"), held);
		expect(document.querySelector('[data-slot="work-pin-drop-line"]')).toBeNull();
		expect(groups()[0]).toEqual([t("spaces.pane.pinned"), "c", "a", "b"]);
	});

	it("pins an unpinned app agent at the dropped slot and ignores rows without an agent", async () => {
		setupPinnedList();
		const pinnedEl = measurePinnedRows(100, 40);

		// Drag unpinned "plain" between A and B (top half of B = 150).
		const held = holding();
		await drag("dragstart", rowButton("plain"), held);
		expect(await drag("dragover", pinnedEl, held, { clientY: 150 })).toBe(true);
		expect(pinnedEl.getAttribute("data-drop")).toBe("true");
		const line = document.querySelector<HTMLElement>('[data-slot="work-pin-drop-line"]');
		expect(line?.dataset.dropPosition).toBe("before");
		expect(line?.closest("li")?.dataset.workRowKey).toBe("local\nb");

		expect(await drag("drop", pinnedEl, held, { clientY: 150 })).toBe(true);
		await drag("dragend", rowButton("plain"), held);
		expect(groups()[0]).toEqual([t("spaces.pane.pinned"), "a", "plain", "b", "c"]);

		// Unlisted row without an app agent cannot be pinned.
		const unlistedHeld = holding();
		await drag("dragstart", rowButton("unlisted"), unlistedHeld);
		expect(await drag("dragover", pinnedEl, unlistedHeld, { clientY: 110 })).toBe(false);
		expect(document.querySelector('[data-slot="work-pin-drop-line"]')).toBeNull();
		await drag("dragend", rowButton("unlisted"), unlistedHeld);
	});

	it("pins an unpinned row when dropped onto a folded Pinned group and keeps section drops for pinned rows", async () => {
		setupPinnedList();
		useWorkListChoices.setState(
			changeRow(noChoices, listed.rows[3], { operation: "move", section: "Release" }),
		);
		// Fold Pinned, then drop unpinned "plain" onto it -> pins at end.
		fireEvent.click(heading(t("spaces.pane.pinned")));
		const pinnedEl = group(t("spaces.pane.pinned"));
		const plainBtn = rowButton("plain");
		const heldPlain = holding();
		await drag("dragstart", plainBtn, heldPlain);
		expect(await drag("dragover", pinnedEl, heldPlain)).toBe(true);
		expect(pinnedEl.getAttribute("data-drop")).toBe("true");
		expect(await drag("drop", pinnedEl, heldPlain)).toBe(true);
		await drag("dragend", plainBtn, heldPlain);
		fireEvent.click(heading(t("spaces.pane.pinned")));
		expect(groups()[0]).toEqual([t("spaces.pane.pinned"), "a", "b", "c", "plain"]);

		// Dragging a pinned row into a section still sets its section without unpinning it.
		const heldPinned = holding();
		// Re-create a non-empty section to drop onto.
		useWorkListChoices.setState(
			changeRow(useWorkListChoices.getState(), listed.rows[4], {
				operation: "move",
				section: "Release",
			}),
		);
		await drag("dragstart", rowButton("a"), heldPinned);
		expect(await drag("dragover", group("Release"), heldPinned)).toBe(true);
		expect(await drag("drop", group("Release"), heldPinned)).toBe(true);
		await drag("dragend", rowButton("a"), heldPinned);
		expect(useWorkListChoices.getState().sections["local\na"]).toBe("Release");
		expect(groups()[0]).toEqual([t("spaces.pane.pinned"), "a", "b", "c", "plain"]);
	});

	it("moves the focused pinned row with the catalog shortcut, keeps focus across presses, and honors rebinding", async () => {
		setupPinnedList();
		const btnC = rowButton("c");
		btnC.focus();
		expect(document.activeElement).toBe(btnC);

		// Press Alt+ArrowUp twice to walk C from bottom to top.
		fireEvent.keyDown(btnC, { key: "ArrowUp", altKey: true });
		expect(groups()[0]).toEqual([t("spaces.pane.pinned"), "a", "c", "b"]);
		expect(document.activeElement).toBe(rowButton("c"));

		fireEvent.keyDown(rowButton("c"), { key: "ArrowUp", altKey: true });
		expect(groups()[0]).toEqual([t("spaces.pane.pinned"), "c", "a", "b"]);
		expect(document.activeElement).toBe(rowButton("c"));

		// Rebind move-pinned-down and verify the new chord takes effect while the old one stops acting.
		act(() => {
			useStore.setState({
				shortcutOverrides: {
					"move-pinned-down": { mod: true, shift: true, alt: false, key: "arrowdown" },
				},
			});
		});
		fireEvent.keyDown(rowButton("c"), { key: "ArrowDown", altKey: true });
		expect(groups()[0]).toEqual([t("spaces.pane.pinned"), "c", "a", "b"]);

		fireEvent.keyDown(rowButton("c"), { key: "ArrowDown", metaKey: true, shiftKey: true });
		expect(groups()[0]).toEqual([t("spaces.pane.pinned"), "a", "c", "b"]);
		expect(document.activeElement).toBe(rowButton("c"));

		// Focusing an unpinned row leaves Alt+ArrowUp untouched.
		const plainBtn = rowButton("plain");
		plainBtn.focus();
		const ignored = new KeyboardEvent("keydown", {
			key: "ArrowUp",
			altKey: true,
			bubbles: true,
			cancelable: true,
		});
		plainBtn.dispatchEvent(ignored);
		expect(ignored.defaultPrevented).toBe(false);
		expect(groups()[0]).toEqual([t("spaces.pane.pinned"), "a", "c", "b"]);
	});

	it("auto-scrolls the list viewport when dragging near its edges and stops on drag end", async () => {
		vi.useFakeTimers();
		setupPinnedList();
		const viewport = document.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]')!;
		Object.defineProperty(viewport, "scrollHeight", { configurable: true, value: 800 });
		Object.defineProperty(viewport, "clientHeight", { configurable: true, value: 200 });
		viewport.scrollTop = 100;
		viewport.getBoundingClientRect = () =>
			({
				left: 0,
				right: 240,
				top: 0,
				bottom: 200,
				width: 240,
				height: 200,
				x: 0,
				y: 0,
				toJSON: () => ({}),
			}) as DOMRect;

		const held = holding();
		await drag("dragstart", rowButton("c"), held);
		await drag("dragover", viewport, held, { clientY: 190 });
		await act(async () => {
			vi.advanceTimersByTime(100);
		});
		expect(viewport.scrollTop).toBeGreaterThan(100);
		const afterDown = viewport.scrollTop;

		// Drag end stops scrolling immediately.
		await drag("dragend", rowButton("c"), held);
		await act(async () => {
			vi.advanceTimersByTime(100);
		});
		expect(viewport.scrollTop).toBe(afterDown);

		// Upward scroll near top edge (including 120Hz sub-pixel accumulation) and dragleave cleanup.
		const heldUp = holding();
		await drag("dragstart", rowButton("c"), heldUp);
		// Hover barely inside the 40px edge (speed ~100 px/s; 8ms frames produce <1px per frame without carry).
		await drag("dragover", viewport, heldUp, { clientY: 36 });
		await act(async () => {
			vi.advanceTimersByTime(120);
		});
		expect(viewport.scrollTop).toBeLessThan(afterDown);
		const afterUp = viewport.scrollTop;

		// Leaving to an external node stops scrolling immediately even with inside coordinates.
		await drag("dragleave", viewport, heldUp, {
			clientX: 50,
			clientY: 36,
			relatedTarget: document.body,
		});
		await act(async () => {
			vi.advanceTimersByTime(100);
		});
		expect(viewport.scrollTop).toBe(afterUp);
		await drag("dragend", rowButton("c"), heldUp);
	});

	it("clears the drop line on external dragleave and when Pinned scrolls out from under the pointer", async () => {
		vi.useFakeTimers();
		setupPinnedList();
		const pinnedEl = measurePinnedRows(100, 40);
		const viewport = document.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]')!;
		Object.defineProperty(viewport, "scrollHeight", { configurable: true, value: 800 });
		Object.defineProperty(viewport, "clientHeight", { configurable: true, value: 200 });
		viewport.scrollTop = 0;
		viewport.getBoundingClientRect = () =>
			({
				left: 0,
				right: 240,
				top: 0,
				bottom: 200,
				width: 240,
				height: 200,
				x: 0,
				y: 0,
				toJSON: () => ({}),
			}) as DOMRect;

		const held = holding();
		await drag("dragstart", rowButton("c"), held);
		await drag("dragover", pinnedEl, held, { clientY: 110 });
		expect(document.querySelector('[data-slot="work-pin-drop-line"]')).not.toBeNull();

		// Moving to a child inside Pinned keeps the drop line.
		await drag("dragleave", pinnedEl, held, {
			clientY: 110,
			relatedTarget: rowButton("a"),
		});
		expect(document.querySelector('[data-slot="work-pin-drop-line"]')).not.toBeNull();

		// Moving to an external element clears immediately even if coordinates are still inside box.
		await drag("dragleave", pinnedEl, held, {
			clientY: 110,
			relatedTarget: document.body,
		});
		expect(document.querySelector('[data-slot="work-pin-drop-line"]')).toBeNull();

		// Scrolling Pinned up and out of clientY clears the drop line via scroll refresh.
		await drag("dragover", pinnedEl, held, { clientY: 190 });
		// Move pinned group rect above the pointer as if scrolled off-screen.
		pinnedEl.getBoundingClientRect = () =>
			({
				left: 0,
				right: 240,
				top: -150,
				bottom: -20,
				width: 240,
				height: 130,
				x: 0,
				y: -150,
				toJSON: () => ({}),
			}) as DOMRect;
		await drag("dragover", viewport, held, { clientY: 190 });
		await act(async () => {
			vi.advanceTimersByTime(60);
		});
		expect(document.querySelector('[data-slot="work-pin-drop-line"]')).toBeNull();
		await drag("dragend", rowButton("c"), held);
	});

	it("keeps offline and truncated pinned agents in place during drag and keyboard moves", async () => {
		listed.useStorePins = true;
		listed.rows = [agent("a", "web"), agent("b", "web"), agent("c", "data")];
		const { setAgentPinned } = useStore.getState();
		setAgentPinned("local", "a", true);
		setAgentPinned("offline-host", "ghost", true);
		setAgentPinned("local", "b", true);
		setAgentPinned("local", "c", true);
		render(<WorkConversationList />);

		// Move C up past B via keyboard shortcut: offline "ghost" stays between A and C/B.
		const btnC = rowButton("c");
		btnC.focus();
		fireEvent.keyDown(btnC, { key: "ArrowUp", altKey: true });
		expect(Object.keys(useStore.getState().pinnedPanes)).toEqual([
			"@agent:local\na",
			"@agent:offline-host\nghost",
			"@agent:local\nc",
			"@agent:local\nb",
		]);
		expect(groups()[0]).toEqual([t("spaces.pane.pinned"), "a", "c", "b"]);
	});
});
