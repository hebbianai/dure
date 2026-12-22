// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import { RESTING_SHOWN } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { changeRow, noChoices, organizeWorkRows } from "@/lib/work/workSections";
import { agentFixture } from "@/test/agentFixtures";

const listed = vi.hoisted(() => ({
	rows: [] as WorkRow[],
	hints: {} as Record<string, string>,
}));
vi.mock("@/components/work/useWorkConversations", () => ({
	useWorkConversations: () => {
		const choices = useWorkListChoices();
		const list = { rows: listed.rows, every: listed.rows };
		const projectOf = (row: WorkRow) => {
			const id = row.agent?.app.projectId;
			if (!id) return undefined;
			const hint = listed.hints[id];
			const name = id.split(":")[0];
			return { id, name, ...(hint ? { hint } : {}) };
		};
		return { ...list, ...organizeWorkRows(list, choices, projectOf), choices, projectOf, selected: undefined };
	},
	useRowName: (row: WorkRow | undefined) => row?.agent?.id ?? "",
	workRowKeyOf: (agent: { id: string }) => `local\n${agent.id}`,
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";

afterEach(() => {
	cleanup();
	listed.hints = {};
	useWorkListChoices.setState(noChoices);
	useWorkConversationStore.setState({ all: false, dragged: null });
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
