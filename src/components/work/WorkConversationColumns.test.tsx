// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useWorkColumnClose } from "@/components/work/workColumnClose";
import { t } from "@/lib/i18n";
import { NONE_OPEN, roomFor } from "@/lib/work/openConversations";
import { carryWorkConversation } from "@/lib/work/workConversationDrag";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

const listed = vi.hoisted(() => ({ every: [] as WorkRow[], waiting: false, asked: null as string | null }));
vi.mock("@/components/work/useWorkConversations", async () => {
	const { useWorkConversationStore: store } = await import("@/lib/work/workConversationStore");
	return {
		// The row that shows is the chosen one, else the first of the list.
		useWorkConversations: () => {
			const chosen = store((state) => state.selected);
			return {
				rows: listed.every,
				every: listed.every,
				shown: listed.every.length,
				// A conversation an alert asked for, and none while it is still
				// read; else the chosen one.
				selected: listed.waiting
					? undefined
					: (listed.every.find((row) => row.key === (listed.asked ?? chosen)) ?? listed.every[0]),
				waiting: listed.waiting,
			};
		},
	};
});
// A conversation is its name and the way it closes; what it shows is its own.
vi.mock("@/components/work/WorkDirectConversation", () => ({
	WorkConversationSource: ({ children }: { children: ReactNode }) => children,
	WorkDirectConversation: ({ row, reading }: { row: WorkRow | undefined; reading?: boolean }) => {
		const close = useWorkColumnClose();
		return (
			<section aria-label={row?.key ?? (reading ? "reading" : "none")}>
				{close && (
					<button type="button" onClick={close}>
						{`close ${row?.key}`}
					</button>
				)}
			</section>
		);
	},
}));

import { WorkConversationColumns } from "@/components/work/WorkConversationColumns";

const row = (key: string): WorkRow => ({ key, waits: false });
const store = () => useWorkConversationStore.getState();

beforeEach(() => {
	listed.every = ["a", "b", "c", "d"].map(row);
	listed.waiting = false;
	listed.asked = null;
});
afterEach(() => {
	cleanup();
	useWorkConversationStore.setState({ ...NONE_OPEN, opening: null, dragged: null, room: Number.POSITIVE_INFINITY });
});

/** The open conversations' keys, as they stand from left to right. */
function standing(): string[] {
	return [...document.querySelectorAll<HTMLElement>('[data-slot="work-column"]')]
		.sort((a, b) => Number(a.style.order) - Number(b.style.order))
		.map((each) => each.dataset.workColumn ?? "");
}

/** Where the place marked stands among the conversations; null without one. */
function marked(): number | null {
	const mark = document.querySelector<HTMLElement>('[data-slot="work-open-beside"]');
	if (!mark) return null;
	// A row that opens has a place that says so; an open one that moves, a line.
	expect(mark.textContent).toBe(standing().includes(store().dragged ?? "") ? "" : t("work.conversations.openBeside"));
	const order = Number(mark.style.order);
	return standing().filter((_, at) => at * 2 < order).length;
}

const area = () => document.querySelector<HTMLElement>('[data-slot="work-columns"]') as HTMLElement;

/** Lays the area out 800 wide with its conversations sharing the width. */
function layOut() {
	const box = (left: number, width: number) => ({ left, right: left + width, top: 0, bottom: 600, width, height: 600 }) as DOMRect;
	area().getBoundingClientRect = () => box(0, 800);
	const columns = [...document.querySelectorAll<HTMLElement>('[data-slot="work-column"]')];
	const width = 800 / columns.length;
	for (const each of columns) {
		const at = standing().indexOf(each.dataset.workColumn ?? "");
		each.getBoundingClientRect = () => box(at * width, width);
	}
}

/** What a drag holds: a row of the list with `key`, or files. */
function carrying(key: string | null) {
	const data = new Map<string, string>();
	const dataTransfer = {
		effectAllowed: "uninitialized",
		dropEffect: "none",
		get types() {
			return [...data.keys()];
		},
		setData: (type: string, value: string) => void data.set(type, value),
		getData: (type: string) => data.get(type) ?? "",
	};
	if (key === null) data.set("Files", "");
	else carryWorkConversation(dataTransfer as unknown as DataTransfer, key);
	return dataTransfer;
}

/** A drag event over the area at `x`; says whether the area took it. */
function dragAt(type: "dragover" | "dragleave" | "drop", x: number, dataTransfer: unknown, y = 300): boolean {
	const event = new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y });
	Object.defineProperty(event, "dataTransfer", { value: dataTransfer });
	fireEvent(area(), event);
	return event.defaultPrevented;
}

/** Starts the drag of a row of this window's list, as the list does. */
function dragFromList(key: string) {
	act(() => store().drag(key));
	return carrying(key);
}

describe("the conversations of the new Work screen side by side (#2651)", () => {
	it("shows the first row alone, with nothing to close", () => {
		render(<WorkConversationColumns />);
		expect(standing()).toEqual(["a"]);
		expect(screen.queryByRole("button")).toBeNull();
		expect(store().columns).toEqual(["a"]);
	});

	it("shows a clicked row in the selected one's place, and one opened beside at the right end", () => {
		render(<WorkConversationColumns />);
		act(() => store().select("b"));
		expect(standing()).toEqual(["b"]);
		act(() => store().openBeside("c"));
		expect(standing()).toEqual(["b", "c"]);
		// The one opened last is the one a click on a row replaces.
		act(() => store().select("d"));
		expect(standing()).toEqual(["b", "d"]);
	});

	it("makes the one the person clicks in the one a row replaces", () => {
		render(<WorkConversationColumns />);
		act(() => store().openBeside("b"));
		fireEvent.click(screen.getByRole("region", { name: "a" }));
		expect(store().selected).toBe("a");
		act(() => store().select("c"));
		expect(standing()).toEqual(["c", "b"]);
		// A key in one does the same.
		fireEvent.keyDown(screen.getByRole("region", { name: "b" }), { key: "x" });
		expect(store().selected).toBe("b");
	});

	it("closes one of several, and leaves the last with nothing to close", () => {
		render(<WorkConversationColumns />);
		act(() => store().openBeside("b"));
		act(() => store().openBeside("c"));
		// One that isn't the selected one closes on its own click.
		fireEvent.click(screen.getByRole("button", { name: "close b" }));
		expect(standing()).toEqual(["a", "c"]);
		expect(store().selected).toBe("c");
		fireEvent.click(screen.getByRole("button", { name: "close c" }));
		expect(standing()).toEqual(["a"]);
		expect(screen.queryByRole("button")).toBeNull();
	});

	it("keeps what is open while a conversation an alert asked for is still read, then shows it in the selected place", () => {
		const { rerender } = render(<WorkConversationColumns />);
		act(() => store().openBeside("b"));
		listed.waiting = true;
		act(() => store().open({ organization: "org", conversation: "dm-d" }));
		expect(standing()).toEqual(["a", "b"]);
		// The list has it now: it is the row that shows.
		listed.waiting = false;
		listed.asked = "d";
		rerender(<WorkConversationColumns />);
		expect(standing()).toEqual(["a", "d"]);
		expect(store()).toMatchObject({ selected: "d", opening: null });
	});

	it("says that it reads while nothing is open and a conversation asked for is still read", () => {
		listed.waiting = true;
		render(<WorkConversationColumns />);
		expect(screen.getByRole("region", { name: "reading" })).toBeTruthy();
		expect(standing()).toEqual([]);
	});

	it("leaves out an open one whose row is gone, and keeps the rest in order", () => {
		const { rerender } = render(<WorkConversationColumns />);
		act(() => store().openBeside("b"));
		act(() => store().openBeside("c"));
		listed.every = ["a", "c", "d"].map(row);
		rerender(<WorkConversationColumns />);
		expect(standing()).toEqual(["a", "c"]);
		// A row dropped at the right end still opens after the last one.
		layOut();
		const drag = dragFromList("d");
		dragAt("dragover", 790, drag);
		dragAt("drop", 790, drag);
		expect(standing()).toEqual(["a", "c", "d"]);
	});
});

describe("a row of the list dragged into the main area (#2651)", () => {
	it("marks the right end while it hovers there, and opens there on the drop", () => {
		render(<WorkConversationColumns />);
		layOut();
		const drag = dragFromList("b");
		expect(marked()).toBeNull();
		expect(dragAt("dragover", 700, drag)).toBe(true);
		expect(drag.dropEffect).toBe("move");
		expect(marked()).toBe(1);
		expect(dragAt("drop", 700, drag)).toBe(true);
		expect(marked()).toBeNull();
		expect(standing()).toEqual(["a", "b"]);
		expect(store().selected).toBe("b");
	});

	it("marks the place between two open ones, and before the first", () => {
		render(<WorkConversationColumns />);
		act(() => store().openBeside("b"));
		layOut();
		const drag = dragFromList("c");
		dragAt("dragover", 350, drag);
		expect(marked()).toBe(1);
		dragAt("dragover", 100, drag);
		expect(marked()).toBe(0);
		dragAt("dragover", 350, drag);
		dragAt("drop", 350, drag);
		expect(standing()).toEqual(["a", "c", "b"]);
	});

	it("moves one that is open already, and marks nothing beside where it stands", () => {
		render(<WorkConversationColumns />);
		act(() => store().openBeside("b"));
		act(() => store().openBeside("c"));
		layOut();
		const drag = dragFromList("c");
		// On either side of itself the drop would change nothing.
		expect(dragAt("dragover", 780, drag)).toBe(false);
		expect(marked()).toBeNull();
		expect(dragAt("dragover", 500, drag)).toBe(false);
		expect(marked()).toBeNull();
		dragAt("dragover", 10, drag);
		expect(marked()).toBe(0);
		dragAt("drop", 10, drag);
		expect(standing()).toEqual(["c", "a", "b"]);
	});

	it("opens no more than keep their least width: no mark, no drop, and an open one still moves", () => {
		render(<WorkConversationColumns />);
		act(() => store().openBeside("b"));
		layOut();
		// 800 wide holds two at 360 each.
		act(() => store().fits(roomFor(800)));
		const drag = dragFromList("c");
		expect(dragAt("dragover", 700, drag)).toBe(false);
		expect(marked()).toBeNull();
		dragAt("drop", 700, drag);
		act(() => store().openBeside("c"));
		expect(standing()).toEqual(["a", "b"]);
		// One of the two changes its place, which takes no room.
		const move = dragFromList("b");
		dragAt("dragover", 10, move);
		expect(marked()).toBe(0);
		dragAt("drop", 10, move);
		expect(standing()).toEqual(["b", "a"]);
	});

	it("says how many fit once the area is laid out, and nothing before", () => {
		render(<WorkConversationColumns />);
		// Not laid out, as here, it has no width to say anything with.
		expect(store().room).toBe(Number.POSITIVE_INFINITY);
		expect(roomFor(1128)).toBe(3);
		expect(roomFor(700)).toBe(1);
		expect(roomFor(200)).toBe(1);
	});

	it("takes the mark away when the drag leaves the area or ends", () => {
		render(<WorkConversationColumns />);
		layOut();
		const drag = dragFromList("b");
		dragAt("dragover", 700, drag);
		// Crossing from one conversation to the next leaves the first, inside.
		dragAt("dragleave", 400, drag);
		expect(marked()).toBe(1);
		dragAt("dragleave", 900, drag);
		expect(marked()).toBeNull();
		dragAt("dragover", 700, drag);
		expect(marked()).toBe(1);
		act(() => store().drag(null));
		expect(marked()).toBeNull();
		expect(standing()).toEqual(["a"]);
	});

	it("takes a row dragged from another window's list by its drop", () => {
		render(<WorkConversationColumns />);
		layOut();
		const drag = carrying("d");
		expect(dragAt("dragover", 100, drag)).toBe(true);
		expect(marked()).toBe(0);
		dragAt("drop", 100, drag);
		expect(standing()).toEqual(["d", "a"]);
	});

	it("opens nothing for a row this window doesn't list, or for anything else dragged", () => {
		render(<WorkConversationColumns />);
		layOut();
		const unknown = carrying("gone");
		dragAt("dragover", 700, unknown);
		dragAt("drop", 700, unknown);
		expect(marked()).toBeNull();
		const files = carrying(null);
		expect(dragAt("dragover", 700, files)).toBe(false);
		expect(marked()).toBeNull();
		expect(dragAt("drop", 700, files)).toBe(false);
		expect(standing()).toEqual(["a"]);
		expect(store().columns).toEqual(["a"]);
	});
});
