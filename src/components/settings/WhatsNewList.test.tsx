// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { WhatsNewList } from "@/components/settings/WhatsNewList";
import { setLang } from "@/lib/i18n";
import * as links from "@/lib/platform/externalOpen";
import type { WhatsNewEntry } from "@/lib/updates/whatsNew";
import { DEFAULT_UI_PREFS, useStore } from "@/store";

const built = vi.hoisted(() => ({ whatsNewEntries: [] as WhatsNewEntry[] }));
vi.mock("@/lib/updates/whatsNewEntries", () => built);

const entry = (pr: number, area: WhatsNewEntry["area"], more: Partial<WhatsNewEntry> = {}): WhatsNewEntry => ({
	version: "0.3.179", pr, area, text: `Change ${pr}`, ...more,
});
async function open(entries: WhatsNewEntry[]) {
	built.whatsNewEntries = entries;
	render(<WhatsNewList version="0.3.179" />);
	await act(() => vi.dynamicImportSettled());
}
const shown = () => screen.getAllByRole("region").map((region) => [
	within(region).getByRole("heading").textContent,
	...within(region).getAllByRole("link").map((link) => link.textContent),
]);

beforeEach(() => {
	setLang("en");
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
	it("groups by place in one order, newest first, and leaves empty places out", async () => {
		await open([
			entry(9, "commandLine"), entry(8, "work"), entry(7, "work", { version: "0.3.178" }), entry(6, "elsewhere"), entry(5, "phone"),
			entry(4, "work", { version: "0.3.170" }),
		]);
		expect(screen.getByText("Since 0.3.170")).toBeTruthy();
		expect(shown()).toEqual([
			["Work", "Change 8", "Change 7"], ["Phone", "Change 5"], ["Command line", "Change 9"], ["Elsewhere", "Change 6"],
		]);
		expect(screen.queryByRole("button", { name: /more/ })).toBeNull();
	});

	it("unfolds each place on its own after five, where the keyboard goes on", async () => {
		const phone = [1, 2, 3, 4, 5, 6, 7].map((pr) => entry(pr, "phone"));
		const settings = [11, 12, 13, 14, 15, 16].map((pr) => entry(pr, "settings"));
		await open([...phone, ...settings]);
		expect(shown().map((group) => group.length - 1)).toEqual([5, 5]);
		expect(screen.getAllByRole("button", { name: /more/ }).map((button) => button.textContent)).toEqual(["2 more", "1 more"]);
		fireEvent.click(screen.getByRole("button", { name: "2 more" }));
		expect(shown().map((group) => group.length - 1)).toEqual([7, 5]);
		expect(screen.queryByRole("button", { name: "2 more" })).toBeNull();
		expect(screen.getByRole("button", { name: "1 more" })).toBeTruthy();
		expect(document.activeElement?.textContent).toBe("Change 6");
	});

	it("unfolds a month of changes in steps", async () => {
		await open(Array.from({ length: 120 }, (_, at) => entry(at + 1, "work")));
		fireEvent.click(screen.getByRole("button", { name: "115 more" }));
		expect(screen.getAllByRole("link")).toHaveLength(55);
		expect(document.activeElement?.textContent).toBe("Change 6");
		fireEvent.click(screen.getByRole("button", { name: "65 more" }));
		expect(document.activeElement?.textContent).toBe("Change 56");
	});

	it("opens an entry's pull request like other links and shows its words as they are", async () => {
		const opened = vi.spyOn(links, "openExternalUrl").mockResolvedValue();
		await open([entry(5673, "work", { text: "`dure` <b>x</b> @name" })]);
		fireEvent.click(screen.getByRole("link", { name: "`dure` <b>x</b> @name" }));
		expect(opened).toHaveBeenCalledExactlyOnceWith("https://github.com/hebbianai/dure/pull/5673");
	});

	it("says so when nothing in the range is for the person", async () => {
		await open([entry(1, "work", { version: "0.3.170" })]);
		expect(screen.getByText("Only internal changes since 0.3.170.")).toBeTruthy();
		expect(screen.queryByRole("link")).toBeNull();
	});

	it("shows nothing in a build without a list", async () => {
		await open([]);
		expect(screen.queryByText(/internal|Since/)).toBeNull();
	});
});
