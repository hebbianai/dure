// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ExternalTextLink } from "@/components/common/ExternalTextLink";
import { SafeMarkdown } from "@/components/common/SafeMarkdown";
import { t } from "@/lib/i18n";
import { openExternalUrl } from "@/lib/platform/externalOpen";

const clipboard = vi.hoisted(() => ({ writeText: vi.fn(async (_text: string) => {}) }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => clipboard);
vi.mock("@/lib/platform/externalOpen", () => ({ openExternalUrl: vi.fn() }));
vi.mock("@/lib/toast", () => ({ showToast: vi.fn(), showErrorToast: vi.fn() }));

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

const FIRST = "https://example.com/first";
const SECOND = "https://example.com/second";
const choose = (name: string) => fireEvent.click(screen.getByRole("menuitem", { name }));

const surfaces = {
	ExternalTextLink: () =>
		render(
			<p>
				<ExternalTextLink href={FIRST}>first</ExternalTextLink>
				<ExternalTextLink href={SECOND}>second</ExternalTextLink>
			</p>,
		),
	SafeMarkdown: () =>
		render(
			<SafeMarkdown
				markdown={`[first](${FIRST}) and [second](${SECOND})`}
				onOpenExternal={(url) => void openExternalUrl(url)}
			/>,
		),
};

describe.each(Object.entries(surfaces))("a right-click on a link of %s", (_name, show) => {
	it("opens and copies the link that was clicked", async () => {
		show();
		fireEvent.contextMenu(screen.getByText("second"));
		choose(t("common.copyLink"));
		await waitFor(() => expect(clipboard.writeText).toHaveBeenCalledExactlyOnceWith(SECOND));
		expect(openExternalUrl).not.toHaveBeenCalled();

		fireEvent.contextMenu(screen.getByText("first"));
		choose(t("common.openLink"));
		expect(openExternalUrl).toHaveBeenCalledExactlyOnceWith(FIRST);
	});

	it.each([
		{ key: "ContextMenu" },
		{ key: "F10", shiftKey: true },
	])("opens from the keyboard on the focused link: $key", (key) => {
		show();
		fireEvent.keyDown(screen.getByRole("button", { name: "second" }), key);
		choose(t("common.openLink"));
		expect(openExternalUrl).toHaveBeenCalledExactlyOnceWith(SECOND);
	});
});

it.each([
	["words", `[the notes](${FIRST})`, FIRST],
	["another address", `[${SECOND}](${FIRST})`, FIRST],
	["its own address", FIRST, null],
	["its own address, not in Latin letters", "https://example.com/한국", null],
])("says where a link goes unless its text does: %s", (_text, markdown, shown) => {
	render(<SafeMarkdown markdown={markdown} onOpenExternal={() => {}} />);
	fireEvent.keyDown(screen.getByRole("button"), { key: "F10", shiftKey: true });
	const label = screen.getByRole("menu").querySelector('[data-slot="context-menu-label"]');
	expect(label?.textContent ?? null).toBe(shown);
});

it("leaves a link to a file to the menu around it", () => {
	render(<SafeMarkdown markdown="[notes](notes.md)" fileLinks={() => () => {}} />);
	fireEvent.contextMenu(screen.getByText("notes"));
	expect(screen.queryByRole("menu")).toBeNull();
});
