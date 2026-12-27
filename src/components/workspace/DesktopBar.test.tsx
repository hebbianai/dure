// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/components/usage/ResourceMonitor", () => ({
	ResourceMonitor: () => null,
}));
vi.mock("@/components/usage/UsageBadge", () => ({
	UsageBadge: () => null,
}));
vi.mock("@/lib/ipc/process", () => ({
	runShell: vi.fn(async () => ({ stdout: "", stderr: "", code: 0 })),
}));
vi.mock("@/lib/workspace/dock/terminalOpen", async (importOriginal) => {
	const original = await importOriginal<typeof import("@/lib/workspace/dock/terminalOpen")>();
	return { ...original, markDesktopStartsEmpty: vi.fn() };
});

import { NativeSearchDialog } from "@/components/search/NativeSearchDialog";
import { DesktopBar } from "@/components/workspace/DesktopBar";
import { markDesktopStartsEmpty } from "@/lib/workspace/dock/terminalOpen";
import { requestNewDesktop } from "@/lib/workspace/desktop/newDesktopActivation";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { setLang } from "@/lib/i18n";
import { beginSpacesRowDrag, endSpacesRowDrag, spacesDragPayload } from "@/lib/spaces/spacesDrag";
import {
	DEFAULT_TERMINAL_FONT_SIZE,
} from "@/lib/terminal/renderer/terminalFont";
import { DEFAULT_UI_PREFS, useStore } from "@/store";
import {
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { createDockviewGridRow } from "@/test/dockviewGridRow";

// A fresh window opens on Work; the tab strip shows only with the Spaces deck
// in front, so every test starts there unless it says otherwise.
const initialSidebar = useWindowSidebarStore.getState();

beforeEach(() => {
	setLang("en");
	useWindowSidebarStore.getState().setTab("spaces");
	useStore.setState({
		terminalFontSize: 12.5,
		uiPrefs: {
			...DEFAULT_UI_PREFS,
			terminalLineHeight: 1.25,
			interfaceMode: "pro",
		},
	});
});

afterEach(() => {
	cleanup();
	useWindowSidebarStore.setState(initialSidebar, true);
	vi.mocked(markDesktopStartsEmpty).mockClear();
	useStore.setState({
		terminalFontSize: 12.5,
		uiPrefs: { ...DEFAULT_UI_PREFS },
	});
});

describe("DesktopBar keyboard navigation", () => {
	let previous: ReturnType<typeof useStore.getState>;
	beforeEach(() => {
		previous = useStore.getState();
		useStore.setState({
			spaces: [
				{ id: "keys-first", name: "First" },
				{ id: "keys-second", name: "Second" },
			],
			activeSpaceId: "keys-first",
			shortcutOverrides: {},
		});
	});
	afterEach(() => useStore.setState(previous));

	it.each([
		{ metaKey: true, altKey: true },
		{ ctrlKey: true, altKey: true },
		{ metaKey: true },
		{ altKey: true },
		{ shiftKey: true },
	])("does not treat modified arrows as Space tab navigation: %o", (modifiers) => {
		render(<DesktopBar />);
		const first = screen.getAllByRole("tab")[0];
		first.focus();
		for (const key of ["ArrowLeft", "ArrowRight"]) {
			fireEvent.keyDown(first, { key, ...modifiers });
			expect(useStore.getState().activeSpaceId).toBe("keys-first");
			expect(document.activeElement).toBe(first);
		}
	});

	it("keeps unmodified tab navigation and Command-number Space selection", () => {
		render(<DesktopBar />);
		const [first, second] = screen.getAllByRole("tab");
		fireEvent.keyDown(first, { key: "ArrowRight" });
		expect(useStore.getState().activeSpaceId).toBe("keys-second");
		fireEvent.keyDown(second, { key: "ArrowLeft" });
		expect(useStore.getState().activeSpaceId).toBe("keys-first");
		fireEvent.keyDown(window, { key: "2", metaKey: true });
		expect(useStore.getState().activeSpaceId).toBe("keys-second");
	});
});

describe("DesktopBar outside the Spaces deck", () => {
	let previous: ReturnType<typeof useStore.getState>;
	beforeEach(() => {
		previous = useStore.getState();
		useStore.setState({
			spaces: [
				{ id: "away-first", name: "First" },
				{ id: "away-second", name: "Second" },
			],
			activeSpaceId: "away-first",
			shortcutOverrides: {},
		});
		useWindowSidebarStore.getState().setTab("files");
		useWindowSidebarStore.getState().setTab("work");
	});
	afterEach(() => useStore.setState(previous));

	it("shows no Space tabs while Work is in front, and keeps the app-wide meters", () => {
		render(<DesktopBar />);
		expect(screen.queryByRole("tablist")).toBeNull();
		expect(screen.queryByRole("button", { name: "New Space" })).toBeNull();
		expect(screen.getByRole("button", { name: "Increase text size" })).toBeTruthy();

		// No team space under this render: the Channels tab leaves the deck in
		// front, and the deck's tabs show with it.
		act(() => useWindowSidebarStore.getState().setTab("channels"));
		expect(screen.getByRole("tablist")).toBeTruthy();

		act(() => useWindowSidebarStore.getState().setTab("work"));
		expect(screen.queryByRole("tablist")).toBeNull();
		act(() => useWindowSidebarStore.getState().setTab("recovery"));
		expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual([
			"1First1First",
			"2Second2Second",
		]);
	});

	it("brings the deck and its tabs forward on Command-number, as the Spaces rail item does", () => {
		render(<DesktopBar />);
		fireEvent.keyDown(window, { key: "2", metaKey: true });

		expect(useWindowSidebarStore.getState().tab).toBe("files");
		expect(useStore.getState().activeSpaceId).toBe("away-second");
		const shown = screen.getByRole("tab", { selected: true });
		expect(shown.id).toBe("desktop-tab-away-second");
	});

	it("brings the deck forward to name a new desktop from Work", () => {
		const before = useStore.getState().spaces.length;
		render(<DesktopBar />);

		act(() => requestNewDesktop());

		expect(useWindowSidebarStore.getState().tab).toBe("files");
		expect(document.activeElement).toBe(screen.getByLabelText("Space name"));
		expect(useStore.getState().spaces.length).toBe(before);
	});
});

describe("DesktopBar tab strip scrolling", () => {
	let previous: ReturnType<typeof useStore.getState>;
	beforeEach(() => {
		previous = useStore.getState();
		useStore.setState({
			spaces: [
				{ id: "strip-first", name: "First" },
				{ id: "strip-second", name: "Second" },
			],
			activeSpaceId: "strip-first",
			shortcutOverrides: {},
		});
	});
	afterEach(() => useStore.setState(previous));

	it("turns a wheel's vertical delta into sideways scroll once the tabs overflow", () => {
		render(<DesktopBar />);
		const strip = screen.getByRole("tablist");
		// jsdom lays nothing out: stand in for an overflowing strip.
		let scrollLeft = 0;
		Object.defineProperty(strip, "scrollLeft", {
			configurable: true,
			get: () => scrollLeft,
			set: (value: number) => {
				scrollLeft = value;
			},
		});
		Object.defineProperty(strip, "clientWidth", { configurable: true, value: 300 });
		Object.defineProperty(strip, "scrollWidth", { configurable: true, value: 300 });
		// A strip that fits ignores the wheel.
		fireEvent.wheel(strip, { deltaY: 40 });
		expect(scrollLeft).toBe(0);
		Object.defineProperty(strip, "scrollWidth", { configurable: true, value: 600 });
		fireEvent.wheel(strip, { deltaY: 40 });
		expect(scrollLeft).toBe(40);
		// A sideways swipe already scrolls natively; nothing is added to it.
		fireEvent.wheel(strip, { deltaX: 10, deltaY: 40 });
		expect(scrollLeft).toBe(40);
	});

	it("reveals the tab of the Space that became active, clear of the edge", () => {
		const revealed: HTMLElement[] = [];
		const original = HTMLElement.prototype.scrollIntoView;
		HTMLElement.prototype.scrollIntoView = vi.fn(function (this: HTMLElement) {
			revealed.push(this);
		});
		try {
			render(<DesktopBar />);
			revealed.length = 0;
			fireEvent.keyDown(window, { key: "2", metaKey: true });
			expect(useStore.getState().activeSpaceId).toBe("strip-second");
			expect(revealed).toEqual([screen.getAllByRole("tab")[1]]);
			expect(HTMLElement.prototype.scrollIntoView).toHaveBeenLastCalledWith({
				inline: "nearest",
				block: "nearest",
			});
			// The tab keeps the fade's width between itself and the edge.
			expect(screen.getAllByRole("tab")[1].className).toContain("scroll-mx-16");
		} finally {
			HTMLElement.prototype.scrollIntoView = original;
		}
	});
});

describe("DesktopBar tab reordering", () => {
	function dragAt(target: HTMLElement, type: string, clientX: number, dataTransfer: unknown) {
		const event = new MouseEvent(type, { bubbles: true, cancelable: true, clientX });
		Object.defineProperty(event, "dataTransfer", { value: dataTransfer });
		fireEvent(target, event);
	}
	let previous: ReturnType<typeof useStore.getState>;
	beforeEach(() => {
		previous = useStore.getState();
		useStore.setState({
			spaces: ["first", "second", "third"].map((id) => ({ id, name: id })),
			activeSpaceId: "first",
			uiPrefs: { ...DEFAULT_UI_PREFS, tabOrder: "manual" },
		});
	});
	afterEach(() => useStore.setState(previous));

	function setupDrag() {
		render(<DesktopBar />);
		const strip = screen.getByRole("tablist");
		const tabs = within(strip).getAllByRole("tab");
		tabs.forEach((tab, index) => {
			vi.spyOn(tab, "getBoundingClientRect").mockReturnValue({
				left: index * 110, right: index * 110 + 100, width: 100,
				top: 0, bottom: 24, height: 24, x: index * 110, y: 0, toJSON: () => ({}),
			});
		});
		const dataTransfer = { setData: vi.fn(), effectAllowed: "none", dropEffect: "none" };
		fireEvent.dragStart(tabs[0], { dataTransfer });
		return { strip, tabs, dataTransfer };
	}

	it("uses the release position even when it crosses the last hover midpoint", () => {
		const { tabs, dataTransfer } = setupDrag();
		dragAt(tabs[2], "dragover", 225, dataTransfer);
		dragAt(tabs[2], "drop", 315, dataTransfer);
		expect(useStore.getState().spaces.map(({ id }) => id)).toEqual(["second", "third", "first"]);
		expect(useStore.getState().activeSpaceId).toBe("first");
	});

	it("accepts dropping in the gap between tabs", () => {
		const { strip, dataTransfer } = setupDrag();
		dragAt(strip, "dragover", 215, dataTransfer);
		dragAt(strip, "drop", 215, dataTransfer);
		expect(useStore.getState().spaces.map(({ id }) => id)).toEqual(["second", "first", "third"]);
	});

	it("takes the drop as soon as the pointer enters another tab, without leaving the strip first", () => {
		// WebKit routes dragover only to an element whose dragenter was cancelled.
		const { tabs, dataTransfer } = setupDrag();
		const enter = new MouseEvent("dragenter", { bubbles: true, cancelable: true, clientX: 225 });
		Object.defineProperty(enter, "dataTransfer", { value: dataTransfer });
		fireEvent(tabs[2], enter);
		expect(enter.defaultPrevented).toBe(true);
		expect(tabs[2].className).toMatch(/shadow-\[-?2px_0_0_0_var\(--link\)\]/);
		dragAt(tabs[2], "drop", 225, dataTransfer);
		expect(useStore.getState().spaces.map(({ id }) => id)).toEqual(["second", "first", "third"]);
	});

	it("keeps the drop indicator when WebKit reports a dragleave between two tabs", () => {
		const { strip, tabs, dataTransfer } = setupDrag();
		dragAt(tabs[2], "dragover", 225, dataTransfer);
		expect(tabs[2].className).toMatch(/shadow-\[-?2px_0_0_0_var\(--link\)\]/);
		vi.spyOn(strip, "getBoundingClientRect").mockReturnValue({
			left: 0, right: 330, width: 330, top: 0, bottom: 24, height: 24, x: 0, y: 0, toJSON: () => ({}),
		});
		// relatedTarget is null in WebKit; the pointer is still inside the strip.
		const leave = new MouseEvent("dragleave", { bubbles: true, cancelable: true, clientX: 225, clientY: 12 });
		Object.defineProperty(leave, "dataTransfer", { value: dataTransfer });
		fireEvent(strip, leave);
		expect(tabs[2].className).toMatch(/shadow-\[-?2px_0_0_0_var\(--link\)\]/);
		// Leaving the strip for real clears it.
		const gone = new MouseEvent("dragleave", { bubbles: true, cancelable: true, clientX: 225, clientY: 80 });
		Object.defineProperty(gone, "dataTransfer", { value: dataTransfer });
		fireEvent(strip, gone);
		expect(tabs[2].className).not.toMatch(/shadow-\[-?2px_0_0_0_var\(--link\)\]/);
	});

	it("accepts the empty end of the strip and does not change the active Space", () => {
		const { strip, dataTransfer } = setupDrag();
		dragAt(strip, "dragover", 400, dataTransfer);
		dragAt(strip, "drop", 400, dataTransfer);
		expect(useStore.getState().spaces.map(({ id }) => id)).toEqual(["second", "third", "first"]);
		expect(useStore.getState().activeSpaceId).toBe("first");
	});
});

describe("DesktopBar tab menu", () => {
	const disposers: (() => void)[] = [];
	let previous: ReturnType<typeof useStore.getState>;
	beforeEach(() => {
		previous = useStore.getState();
		useStore.setState({ shortcutOverrides: {} });
	});
	afterEach(() => {
		endSpacesRowDrag();
		for (const dispose of disposers.splice(0)) dispose();
		useStore.setState(previous);
	});

	// Dockview's own panel tabs carry role="tab" too; read the strip's only.
	const stripTabs = () =>
		within(screen.getByRole("tablist", { name: "Spaces" })).getAllByRole("tab");

	function space(id: string) {
		const row = createDockviewGridRow([`${id}-a`, `${id}-b`], { width: 1200 });
		row.panels[0].group.api.setSize({ width: 900 });
		registerDockview(id, row.api);
		disposers.push(() => {
			unregisterDockview(id, row.api);
			row.dispose();
		});
		return row;
	}

	it("moves all selected sidebar panes on a Space tab using the surviving drop payload", async () => {
		const source = space("drag-source");
		const target = space("drag-target");
		useStore.setState({
			spaces: [{ id: "drag-source", name: "Source" }, { id: "drag-target", name: "Target" }],
			activeSpaceId: "drag-source",
			layouts: {},
		});
		render(<DesktopBar />);
		const items = source.api.panels.map((pane) => ({ panelId: pane.id, fromDesktopId: "drag-source" }));
		beginSpacesRowDrag(items);
		const payload = spacesDragPayload(items);
		// Native capture cleanup may already have spent the module hint.
		endSpacesRowDrag();
		fireEvent.drop(stripTabs()[1], { dataTransfer: { getData: () => payload } });
		await waitFor(() => expect(source.api.panels).toHaveLength(0));
		expect(target.api.panels.map((pane) => pane.id).sort()).toEqual([
			"drag-source-a", "drag-source-b", "drag-target-a", "drag-target-b",
		]);
		expect(useStore.getState().activeSpaceId).toBe("drag-target");
	});

	it("ignores unrelated text dropped on a Space tab without switching Spaces", () => {
		useStore.setState({
			spaces: [{ id: "drop-first", name: "First" }, { id: "drop-second", name: "Second" }],
			activeSpaceId: "drop-first",
		});
		render(<DesktopBar />);
		fireEvent.drop(stripTabs()[1], { dataTransfer: { getData: () => "unrelated text" } });
		expect(useStore.getState().activeSpaceId).toBe("drop-first");
	});

	it("balances the active Space's panes on ⌘⇧B", () => {
		const first = space("chord-first");
		const second = space("chord-second");
		useStore.setState({
			spaces: [
				{ id: "chord-first", name: "First" },
				{ id: "chord-second", name: "Second" },
			],
			activeSpaceId: "chord-second",
			layouts: {
				"chord-first": first.api.toJSON(),
				"chord-second": second.api.toJSON(),
			},
		});
		render(<DesktopBar />);
		fireEvent.keyDown(window, { key: "B", metaKey: true, shiftKey: true });
		expect(first.widths()).toEqual([900, 300]);
		expect(second.widths()).toEqual([600, 600]);
	});

	it("balances the active Space's panes from its tab menu and persists only that layout", () => {
		const first = space("balance-first");
		const second = space("balance-second");
		useStore.setState({
			spaces: [
				{ id: "balance-first", name: "First" },
				{ id: "balance-second", name: "Second" },
			],
			activeSpaceId: "balance-second",
			layouts: {
				"balance-first": first.api.toJSON(),
				"balance-second": second.api.toJSON(),
			},
		});
		const firstSaved = useStore.getState().layouts["balance-first"];
		render(<DesktopBar />);
		const active = second.api.activePanel;
		fireEvent.contextMenu(stripTabs()[1]);
		fireEvent.click(
			screen.getByRole("menuitem", { name: "Balance panes in current Space" }),
		);
		expect(first.widths()).toEqual([900, 300]);
		expect(second.widths()).toEqual([600, 600]);
		expect(second.api.activePanel).toBe(active);
		expect(useStore.getState().layouts["balance-first"]).toBe(firstSaved);
		expect(useStore.getState().layouts["balance-second"]).toEqual(
			second.api.toJSON(),
		);
	});

	it("does not touch another mounted Space when the active Space is unmounted", () => {
		const other = space("balance-other");
		useStore.setState({
			spaces: [
				{ id: "balance-missing", name: "Missing" },
				{ id: "balance-other", name: "Other" },
			],
			activeSpaceId: "balance-missing",
		});
		render(<DesktopBar />);
		fireEvent.contextMenu(stripTabs()[0]);
		fireEvent.click(
			screen.getByRole("menuitem", { name: "Balance panes in current Space" }),
		);
		expect(other.widths()).toEqual([900, 300]);
	});

	it("offers balancing only on the active tab, with rename and close beside it", async () => {
		useStore.setState({
			spaces: [
				{ id: "menu-first", name: "First" },
				{ id: "menu-second", name: "Second" },
			],
			activeSpaceId: "menu-first",
		});
		render(<DesktopBar />);
		fireEvent.contextMenu(stripTabs()[1]);
		expect(
			screen
				.getByRole("menuitem", { name: "Balance panes in current Space" })
				.getAttribute("aria-disabled"),
		).toBe("true");
		expect(screen.getByRole("menuitem", { name: "Close Space" })).toBeTruthy();
		fireEvent.click(screen.getByRole("menuitem", { name: "Rename" }));
		// The name input opens once the menu has finished closing (its focus
		// return runs a tick later), so wait for it.
		const input = (await screen.findByRole("textbox", {
			name: "Name",
		})) as HTMLInputElement;
		expect(input.value).toBe("Second");
		fireEvent.change(input, { target: { value: "Renamed" } });
		fireEvent.keyDown(input, { key: "Enter" });
		expect(useStore.getState().spaces[1]?.name).toBe("Renamed");
	});

	// A popout Space is in its own window and has no tab here.
	it("does not offer to close the only tab while a pane is in its own window", () => {
		useStore.setState({
			spaces: [
				{ id: "menu-only", name: "Only" },
				{ id: "menu-held", name: "chat-a", kind: "popout", originSpaceId: "menu-only" },
			],
			activeSpaceId: "menu-only",
		});
		render(<DesktopBar />);
		expect(stripTabs()).toHaveLength(1);
		expect(screen.queryByRole("button", { name: "Close Space" })).toBeNull();
		fireEvent.contextMenu(stripTabs()[0]);
		expect(screen.getByRole("menuitem", { name: "Rename" })).toBeTruthy();
		expect(screen.queryByRole("menuitem", { name: "Close Space" })).toBeNull();
	});
});

describe("DesktopBar new-desktop affordance", () => {
	afterEach(() => {
		const kept = useStore.getState().spaces.slice(0, 1);
		useStore.setState({
			spaces: kept,
			activeSpaceId: kept[0]?.id ?? "",
			sshHosts: [],
		});
	});

	it("names the desktop first — '+' alone creates nothing", () => {
		const before = useStore.getState().spaces.length;
		render(<DesktopBar />);

		fireEvent.click(
			screen.getByRole("button", { name: "New Space" }),
		);

		// Opens the inline Space name input rather than a launch menu.
		expect(screen.queryByRole("menu")).toBeNull();
		expect(screen.getByLabelText("Space name")).toBeTruthy();
		expect(useStore.getState().spaces.length).toBe(before);
	});

	it("creates one empty desktop under the typed name on Enter", () => {
		const before = useStore.getState().spaces.length;
		render(<DesktopBar />);

		fireEvent.click(
			screen.getByRole("button", { name: "New Space" }),
		);
		const input = screen.getByLabelText("Space name");
		fireEvent.change(input, { target: { value: "  planner  " } });
		fireEvent.keyDown(input, { key: "Enter" });

		const spaces = useStore.getState().spaces;
		expect(spaces.length).toBe(before + 1);
		expect(spaces[spaces.length - 1]?.name).toBe("planner");
		// 빈 채로 열린다 — Workspace onReady가 첫 터미널을 열지 않도록 표시된다.
		expect(markDesktopStartsEmpty).toHaveBeenCalledWith(
			spaces[spaces.length - 1]?.id,
		);
	});

	it("creates nothing when the naming is escaped", () => {
		const before = useStore.getState().spaces.length;
		render(<DesktopBar />);

		fireEvent.click(
			screen.getByRole("button", { name: "New Space" }),
		);
		fireEvent.keyDown(screen.getByLabelText("Space name"), {
			key: "Escape",
		});

		expect(useStore.getState().spaces.length).toBe(before);
		expect(markDesktopStartsEmpty).not.toHaveBeenCalled();
	});

	it("opens the same naming step when the palette asks for a new desktop", () => {
		const before = useStore.getState().spaces.length;
		render(<DesktopBar />);

		act(() => requestNewDesktop());
		const input = screen.getByLabelText("Space name");
		expect(document.activeElement).toBe(input);
		expect(useStore.getState().spaces.length).toBe(before);

		fireEvent.change(input, { target: { value: "review" } });
		fireEvent.keyDown(input, { key: "Enter" });
		const spaces = useStore.getState().spaces;
		expect(spaces.length).toBe(before + 1);
		expect(spaces[spaces.length - 1]?.name).toBe("review");
		expect(markDesktopStartsEmpty).toHaveBeenCalledWith(
			spaces[spaces.length - 1]?.id,
		);
	});

	it("keeps the name input focused once the palette has closed onto it", async () => {
		const before = useStore.getState().spaces.length;
		const { rerender } = render(
			<>
				<DesktopBar />
				<NativeSearchDialog />
			</>,
		);
		// The request runs from the palette's close-focus step. Anything that
		// took focus after the name input mounted would blur the still-empty
		// input and drop the naming step, so focus starts somewhere else.
		screen.getAllByRole("tab")[0]?.focus();
		rerender(
			<>
				<DesktopBar />
				<NativeSearchDialog request={{ revision: 1, initialQuery: "> new desktop" }} />
			</>,
		);
		const search = await screen.findByRole("combobox");
		await screen.findByRole("option", { selected: true, name: /New Space/ });
		fireEvent.keyDown(search, { key: "Enter" });

		const input = await screen.findByLabelText("Space name");
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
		expect(document.activeElement).toBe(input);
		expect(screen.getByLabelText("Space name")).toBe(input);
		expect(useStore.getState().spaces.length).toBe(before);
	});

	/** 셸을 고르는 메뉴는 사라졌다 — SSH 호스트가 있어도 이름 입력 하나다. */
	it("keeps the naming flow when ssh hosts exist", () => {
		useStore.setState({
			sshHosts: [
				{
					id: "host-1",
					name: "rts",
					host: "rts.example",
					port: 22,
					user: "dev",
					auth: "auto" as const,
				},
			],
		});
		render(<DesktopBar />);

		fireEvent.click(
			screen.getByRole("button", { name: "New Space" }),
		);

		expect(screen.queryByRole("menu")).toBeNull();
		expect(screen.getByLabelText("Space name")).toBeTruthy();
	});
});

describe("DesktopBar Space tab tooltips", () => {
	let previous: ReturnType<typeof useStore.getState>;
	beforeEach(() => {
		previous = useStore.getState();
		useStore.setState({
			spaces: [
				{ id: "tip-first", name: "First" },
				{ id: "tip-second", name: "Second" },
			],
			activeSpaceId: "tip-first",
		});
	});
	afterEach(() => {
		vi.clearAllTimers();
		vi.useRealTimers();
		useStore.setState(previous);
	});

	it("omits phantom button hints in manual order mode", async () => {
		useStore.setState({
			uiPrefs: { ...DEFAULT_UI_PREFS, tabOrder: "manual" },
		});
		vi.useFakeTimers();
		render(<DesktopBar />);

		const firstTab = screen.getAllByRole("tab")[0];
		expect(firstTab.getAttribute("draggable")).toBe("true");
		fireEvent.pointerMove(firstTab, { pointerType: "mouse" });
		await act(() => vi.advanceTimersByTimeAsync(100));
		const tip = screen.getByRole("tooltip").textContent ?? "";
		expect(tip).toContain("Drag to reorder");
		expect(tip).toContain("Double-click to rename");
		expect(tip).not.toContain("⧉");
	});

	it("omits drag and phantom button hints in recent order mode", async () => {
		useStore.setState({
			uiPrefs: { ...DEFAULT_UI_PREFS, tabOrder: "recent" },
		});
		vi.useFakeTimers();
		render(<DesktopBar />);

		const firstTab = screen.getAllByRole("tab")[0];
		expect(firstTab.getAttribute("draggable")).toBe("false");
		fireEvent.pointerMove(firstTab, { pointerType: "mouse" });
		await act(() => vi.advanceTimersByTimeAsync(100));
		const tip = screen.getByRole("tooltip").textContent ?? "";
		expect(tip).toContain("Sorted by most recently used");
		expect(tip).toContain("Double-click to rename");
		expect(tip).not.toContain("⧉");
		expect(tip.toLowerCase()).not.toContain("drag");
	});
});

describe("DesktopBar terminal typography controls", () => {
	it.each(["basic", "pro"] as const)("adjusts font size in %s mode", (interfaceMode) => {
		useStore.setState({ uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode } });
		render(<DesktopBar />);

		expect(
			screen.getByRole("group", { name: "Workspace and terminal text size" }),
		).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: "Increase text size" }));
		expect(useStore.getState().terminalFontSize).toBe(13.5);
		fireEvent.click(screen.getByRole("button", { name: "Decrease text size" }));
		expect(useStore.getState().terminalFontSize).toBe(12.5);
		fireEvent.click(screen.getByRole("button", { name: "Reset text size (12.5)" }));
		expect(useStore.getState().terminalFontSize).toBe(DEFAULT_TERMINAL_FONT_SIZE);
	});

	// The line-height stepper left the strip (owner call 2026-09-10): line height
	// is set once, in Settings, while the font size is nudged in the moment.
	it("keeps line height out of the strip", () => {
		render(<DesktopBar />);
		expect(screen.queryByRole("button", { name: "Increase terminal line height" })).toBeNull();
	});

	it("uses the shared tooltip for each text-size control button with workspace and terminal scope", async () => {
		vi.useFakeTimers();
		try {
			render(<DesktopBar />);

			const resetTrigger = screen
				.getByRole("button", { name: "Reset text size (12.5)" })
				.closest("[data-slot='tooltip-trigger']");
			expect(resetTrigger).not.toBeNull();
			expect(resetTrigger?.hasAttribute("title")).toBe(false);

			fireEvent.pointerMove(resetTrigger as Element, {
				pointerType: "mouse",
			});
			await act(() => vi.advanceTimersByTimeAsync(100));
			const tooltip = screen.getByRole("tooltip").textContent ?? "";
			expect(tooltip).toContain("Reset text size");
			expect(tooltip).toContain("Workspace and terminal text size");
			expect(tooltip).not.toContain("Terminal font size");
		} finally {
			vi.clearAllTimers();
			vi.useRealTimers();
		}
	});
});
