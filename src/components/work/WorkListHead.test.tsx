// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { t } from "@/lib/i18n";
import { useShortcutKeys } from "@/lib/settings/catalogShortcuts";
import { formatShortcutLabels } from "@/lib/settings/shortcutBindings";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { DEFAULT_WORK_LIST_VIEW_OPTIONS } from "@/lib/work/workListViewOptions";
import { useWorkListViewStore } from "@/lib/work/workListViewStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";
import { focusByKeyboard } from "@/test/keyboardFocus";

const initialStore = useStore.getState();

function renderList() {
	return render(<WorkConversationList />);
}

function Probe({ report }: { report: (shortcut: string) => void }) {
	report(formatShortcutLabels(useShortcutKeys("quick-dispatch")));
	return <WorkConversationList />;
}

describe("WorkListHead (#2651)", () => {
	beforeEach(() => {
		useStore.setState(initialStore, true);
		useWorkConversationStore.setState({ query: null, all: false });
		useWorkListViewStore.setState(DEFAULT_WORK_LIST_VIEW_OPTIONS);
		useWorkNewStore.setState({ open: false, choices: null });
		useWindowSidebarStore.getState().setTab("work");
	});

	afterEach(() => {
		cleanup();
		useStore.setState(initialStore, true);
		useWorkConversationStore.setState({ query: null, all: false });
		useWorkListViewStore.setState(DEFAULT_WORK_LIST_VIEW_OPTIONS);
		useWorkNewStore.setState({ open: false, choices: null });
	});

	it("puts Search, Organize list, then New in the single Work header row, with no separate New row", () => {
		renderList();

		const heading = screen.getByRole("heading", {
			level: 2,
			name: t("work.title"),
		});
		const headerRow = heading.closest("div")?.parentElement as HTMLElement;
		const buttons = Array.from(headerRow.querySelectorAll("button"));
		const searchBtn = screen.getByRole("button", {
			name: t("work.conversations.search"),
		});
		const organizeBtn = screen.getByRole("button", {
			name: t("work.list.view.label"),
		});
		const newBtn = screen.getByRole("button", { name: t("work.new.title") });

		// All three actions live in the single header row in keyboard order.
		expect(buttons).toEqual([searchBtn, organizeBtn, newBtn]);
		// No separate visible "New" row below the header.
		expect(screen.queryByText(t("work.new.title"))).toBeNull();
	});

	it("opens New from the header icon button and reflects active state", () => {
		renderList();

		const newBtn = screen.getByRole("button", { name: t("work.new.title") });
		expect(newBtn.getAttribute("aria-current")).toBeNull();
		expect(useWorkNewStore.getState().open).toBe(false);

		fireEvent.click(newBtn);

		expect(useWorkNewStore.getState().open).toBe(true);
		expect(newBtn.getAttribute("aria-current")).toBe("page");
	});

	it("advertises New with its configured shortcut in the tooltip while keeping the accessible name 'New'", () => {
		let expectedShortcut = "";
		render(<Probe report={(shortcut) => { expectedShortcut = shortcut; }} />);

		const newBtn = screen.getByRole("button", { name: t("work.new.title") });
		expect(newBtn.getAttribute("aria-label")).toBe(t("work.new.title"));

		focusByKeyboard(newBtn);
		const expectedTooltip = `${t("work.new.title")} ${expectedShortcut}`;
		expect(screen.getByRole("tooltip").textContent).toBe(expectedTooltip);
	});
});
