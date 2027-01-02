// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { WhatsNewDialog } from "@/components/settings/WhatsNewDialog";
import { setLang } from "@/lib/i18n";
import * as links from "@/lib/platform/externalOpen";
import type { WhatsNewEntry } from "@/lib/updates/whatsNew";
import { DEFAULT_UI_PREFS, useStore } from "@/store";

const built = vi.hoisted(() => ({ whatsNewEntries: [] as WhatsNewEntry[] }));
vi.mock("@/lib/updates/whatsNewEntries", () => built);

const entry = (pr: number, area: WhatsNewEntry["area"], more: Partial<WhatsNewEntry> = {}): WhatsNewEntry => ({
	version: "0.3.179", pr, area, text: `Change ${pr}`, ...more,
});
const onOpenChange = vi.fn();
async function open(entries: WhatsNewEntry[]) {
	built.whatsNewEntries = entries;
	render(<WhatsNewDialog version="0.3.179" open onOpenChange={onOpenChange} />);
	await act(() => vi.dynamicImportSettled());
	return screen.getByRole("dialog", { name: "What's new" });
}
const shown = (dialog: HTMLElement) => within(dialog).getAllByRole("region").map((region) => [
	within(region).getByRole("heading").textContent,
	...within(region).getAllByRole("link").map((link) => link.textContent),
]);

beforeEach(() => {
	setLang("en");
	onOpenChange.mockReset();
	useStore.setState({
		uiPrefs: { ...DEFAULT_UI_PREFS, appUpdateReminder: { version: "0.3.179", firstSeenAt: 1, since: "0.3.170" } },
	});
});
afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
	useStore.setState({ uiPrefs: DEFAULT_UI_PREFS });
	setLang("ko");
});

describe("What's new", () => {
	it("groups by place in one order, new things before fixes, and leaves empty places out", async () => {
		const dialog = await open([
			entry(9, "commandLine"), entry(8, "work", { fix: true }), entry(7, "work"), entry(6, "elsewhere"), entry(5, "phone"),
			entry(4, "work", { version: "0.3.170" }),
		]);
		expect(shown(dialog)).toEqual([
			["Work", "Change 7", "Change 8"], ["Phone", "Change 5"], ["Command line", "Change 9"], ["Elsewhere", "Change 6"],
		]);
		expect(within(dialog).queryByRole("button", { name: /Show all/ })).toBeNull();
	});

	it("shows a few in each place and the rest behind one button, where the keyboard goes on", async () => {
		const dialog = await open([...[1, 2, 3, 4, 5].map((pr) => entry(pr, "phone")), entry(6, "settings")]);
		expect(shown(dialog)).toEqual([["Phone", "Change 1", "Change 2", "Change 3"], ["Settings", "Change 6"]]);
		fireEvent.click(within(dialog).getByRole("button", { name: "Show all 6" }));
		expect(within(dialog).getAllByRole("link")).toHaveLength(6);
		expect(within(dialog).queryByRole("button", { name: /Show all/ })).toBeNull();
		expect(document.activeElement?.textContent).toBe("Change 4");
	});

	it("opens an entry's pull request like other links and shows its words as they are", async () => {
		const opened = vi.spyOn(links, "openExternalUrl").mockResolvedValue();
		const dialog = await open([entry(5673, "work", { text: "`dure` <b>x</b> @name" })]);
		fireEvent.click(within(dialog).getByRole("link", { name: "`dure` <b>x</b> @name" }));
		expect(opened).toHaveBeenCalledExactlyOnceWith("https://github.com/hebbianai/dure/pull/5673");
	});

	it("says so when nothing in the range is for the person", async () => {
		const dialog = await open([entry(1, "work", { version: "0.3.170" })]);
		expect(within(dialog).getByText("Only internal changes since 0.3.170.")).toBeTruthy();
		expect(within(dialog).queryByRole("link")).toBeNull();
	});

	it("closes with Escape", async () => {
		fireEvent.keyDown(await open([entry(1, "work")]), { key: "Escape" });
		expect(onOpenChange).toHaveBeenCalledExactlyOnceWith(false);
	});
});
